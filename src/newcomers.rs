//! Telegram has one until_date per member. Keep per-permission deadlines in
//! the mute receipt and let Telegram own the final expiration, even offline.
use crate::{
    api::Api,
    app::{Context, num, permissions, text},
    entry_policy,
    moderation::restriction_key,
    mute::matches_live,
    permissions::{FIELDS, normalized},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::storage::Store;

const REACT: &str = "can_react_to_messages";
const CHANGED: &str = "Права участника уже изменились. Проверьте их через /info.";
const ENDING: &str = "Ограничение скоро закончится. Дождитесь его снятия.";

fn deadline(now: i64, seconds: i64) -> i64 {
    if seconds == 0 {
        0
    } else {
        now + seconds.max(40)
    }
}

fn schedule(base: &Value, mut ticket: Value, now: i64) -> Option<Value> {
    let mut flags = normalized(base);
    let mut deadlines = json!({});
    let mut first = None;
    let mut last = 0;
    let mut forever = false;
    for &(key, _) in FIELDS {
        let Some(end) = ticket["newcomer"][key].as_i64() else {
            continue;
        };
        if flags[key] != true || (end != 0 && end <= now) {
            continue;
        }
        flags[key] = json!(false);
        deadlines[key] = json!(end);
        if end == 0 {
            forever = true;
        } else {
            first = Some(first.map_or(end, |v: i64| v.min(end)));
            last = last.max(end);
        }
    }
    if !forever && last == 0 {
        return None;
    }
    ticket["newcomer"] = deadlines;
    ticket["applied"] = flags;
    ticket["until"] = json!(if forever { 0 } else { last });
    ticket["next"] = json!(first.unwrap_or(0));
    ticket["stamp"] = json!(format!("{:032x}", rand::random::<u128>()));
    Some(ticket)
}

async fn defaults(api: &Api, group: i64) -> Result<Value> {
    let chat = api.call("getChat", json!({"chat_id":group})).await?;
    ensure!(
        chat["id"] == group && chat["type"] == "supergroup" && chat["permissions"].is_object(),
        "Для отдельных разрешений новичкам нужна супергруппа."
    );
    Ok(normalized(&chat["permissions"]))
}

async fn apply(api: &Api, group: i64, id: i64, plan: Option<&Value>, now: i64) -> Result<()> {
    let mut payload = json!({"chat_id":group,"user_id":id,"use_independent_chat_permissions":true});
    if let Some(ticket) = plan {
        let until = num(&ticket["until"]);
        // Never send a short remainder as Telegram would make it permanent.
        ensure!(until == 0 || until >= now + 35, "{ENDING}");
        payload["permissions"] = ticket["applied"].clone();
        payload["until_date"] = json!(until);
    } else {
        payload["permissions"] = permissions(true);
    }
    ensure!(
        api.call("restrictChatMember", payload).await? == true,
        "Telegram не подтвердил разрешения новичка."
    );
    Ok(())
}

/// Recompute the remaining deadlines from the original schedule. A member
/// change, a different receipt or an external edit always takes precedence.
pub(crate) async fn refresh(
    api: &Api,
    store: &Store,
    expected: &Value,
    desired: &Value,
    now: i64,
) -> Result<bool> {
    let group = num(&expected["group"]);
    let id = num(&expected["id"]);
    let key = restriction_key(group, id);
    ensure!(
        group < 0
            && id > 0
            && desired["group"] == group
            && desired["id"] == id
            && desired["newcomer"].is_object(),
        "{CHANGED}"
    );
    let base = defaults(api, group).await?;
    let live = api
        .call("getChatMember", json!({"chat_id":group,"user_id":id}))
        .await?;
    if live["user"]["id"] != id
        || !matches_live(&live, expected)
        || store.get(&key, 0)? != *expected
    {
        return Ok(false);
    }
    let next = schedule(&base, desired.clone(), now);
    if let Some(ticket) = &next
        && expected["applied"] == ticket["applied"]
        && expected["until"] == ticket["until"]
    {
        return store.replace_state(&key, expected, ticket, num(&ticket["next"]));
    }
    apply(api, group, id, next.as_ref(), now).await?;
    if let Some(ticket) = next {
        store.replace_state(&key, expected, &ticket, num(&ticket["next"]))?;
    } else {
        store.remove_state(&key, expected)?;
    }
    Ok(true)
}

impl Context<'_> {
    /// Called once, after admission checks. If there is a captcha, replace
    /// its temporary lock directly, without a gap of unrestricted access.
    pub(crate) async fn join_permissions(&self, challenge: Option<&Value>) -> Result<bool> {
        if self.role != "user" || self.user["is_bot"] == true {
            return Ok(false);
        }
        let regular = entry_policy::join(self.config) == "mute";
        let mass = self.pending_mass_mute()?;
        if !regular && mass.is_none() {
            return Ok(false);
        }
        let group = self.group();
        let id = self.actor();
        let member = self.store.member(group, id)?;
        if !matches!(text(&member["role"]), "" | "user")
            && !(member["role"] == "free"
                && !crate::member_cards::exemptions::skips_checks(self.store, group, id)?)
        {
            return Ok(false);
        }
        let base = defaults(self.api, group).await?;
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        ensure!(live["user"]["id"] == id, "{CHANGED}");
        if let Some(check) = challenge {
            ensure!(
                crate::admission::owns_challenge(&live, check, group, id)
                    && self.store.get(&format!("captcha:{group}:{id}"), 0)? == *check,
                "{CHANGED}"
            );
        } else if live["status"] != "member" {
            // Don't replace an unrelated restriction, even if it is shorter.
            return Ok(false);
        }
        let now = chrono::Utc::now().timestamp();
        let mut denied = json!({});
        let mut deny = |field: &str, seconds: i64| {
            let end = deadline(now, seconds);
            if denied[field]
                .as_i64()
                .is_none_or(|current| current != 0 && (end == 0 || end > current))
            {
                denied[field] = json!(end);
            }
        };
        if regular {
            for field in entry_policy::denied(self.config) {
                deny(field, entry_policy::join_time(self.config));
            }
        }
        if let Some(seconds) = mass {
            for (field, _) in FIELDS {
                deny(field, seconds);
            }
        }
        let seconds = num(&self.config["reactionDelay"]);
        if (30..=31536000).contains(&seconds) {
            deny(REACT, seconds);
        }
        let reason = if mass.is_some() {
            "Массовое вступление"
        } else {
            "Ограничения для новых участников"
        };
        let raw = json!({"group":group,"id":id,"action":"mute","newcomer":denied,"issued":now,
            "moderator":self.bot["id"],"reason":reason});
        let Some(ticket) = schedule(&base, raw, now) else {
            return Ok(false);
        };
        apply(self.api, group, id, Some(&ticket), now).await?;
        self.store
            .put(&restriction_key(group, id), &ticket, num(&ticket["next"]))?;
        self.store.remove(&format!("react:{group}:{id}"))?;
        if mass.is_some() {
            self.store.remove(&format!("mass-mute:{group}:{id}"))?;
        }
        let disabled = FIELDS
            .iter()
            .filter(|(k, _)| ticket["newcomer"][*k].is_number())
            .map(|(_, title)| *title)
            .collect::<Vec<_>>()
            .join(", ");
        self.event(
            crate::audit::Event::Automatic,
            &format!("Ограничения для нового участника [{id}]\nОтключено — {disabled}"),
        )
        .await;
        Ok(true)
    }

    pub(crate) async fn newcomer_reaction(
        &self,
        id: i64,
        period: Option<i64>,
    ) -> Result<Option<i64>> {
        let key = restriction_key(self.group(), id);
        let current = self.store.get(&key, 0)?;
        if !current["newcomer"].is_object() {
            return Ok(None);
        }
        let now = chrono::Utc::now().timestamp();
        let mut desired = current.clone();
        let ends = if let Some(seconds) = period {
            ensure!(
                seconds == 0 || (30..=31536000).contains(&seconds),
                "Укажите срок от 30 секунд до 365 дней."
            );
            ensure!(
                current["applied"][REACT] == true,
                "Участник уже не может оставлять реакции."
            );
            let ends = deadline(now, seconds);
            desired["newcomer"][REACT] = json!(ends);
            ends
        } else {
            ensure!(
                desired["newcomer"][REACT].is_i64(),
                "Участник уже может оставлять реакции."
            );
            desired["newcomer"][REACT] = Value::Null;
            0
        };
        ensure!(
            refresh(self.api, self.store, &current, &desired, now).await?,
            "{CHANGED}"
        );
        Ok(Some(ends))
    }
}
