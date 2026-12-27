//! Telegram has one expiration date for a member's complete permission set.
//! Preserve a prior, independent restriction when applying a full chat mute.
use crate::{
    api::Api,
    app::{App, num, permissions, present, text},
    moderation::restriction_key,
    permissions::normalized,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

pub(crate) fn telegram_until(ticket: &Value) -> i64 {
    ticket["telegramUntil"]
        .as_i64()
        .unwrap_or_else(|| num(&ticket["until"]))
}

pub(crate) fn matches_live(live: &Value, ticket: &Value) -> bool {
    live["until_date"] == telegram_until(ticket)
        && match text(&ticket["action"]) {
            "ban" => live["status"] == "kicked",
            "mute" if ticket["newcomer"].is_object() => {
                live["status"] == "restricted"
                    && present(live)
                    && normalized(live) == ticket["applied"]
            }
            "mute" => {
                live["status"] == "restricted"
                    && present(live)
                    && live["can_send_messages"] == false
                    && !live
                        .as_object()
                        .is_some_and(|o| o.iter().any(|(k, v)| k.starts_with("can_") && v == true))
            }
            _ => false,
        }
}

pub(crate) fn plan(live: &Value, current: &Value, ends: i64) -> Value {
    let original = if current["action"] == "mute" && matches_live(live, current) {
        if current["newcomer"].is_object() {
            json!({"permissions":normalized(live),"until":telegram_until(current),"resume":current})
        } else {
            current["previous"].clone()
        }
    } else if live["status"] == "restricted" && present(live) {
        json!({"permissions":normalized(live),"until":num(&live["until_date"])})
    } else {
        Value::Null
    };
    let prior = num(&original["until"]);
    let telegram_until = if original.is_object() && ends != 0 && (prior == 0 || prior > ends) {
        prior
    } else {
        ends
    };
    json!({"previous":original,"telegramUntil":telegram_until})
}

pub(crate) async fn release(
    api: &Api,
    store: &tgmoderator::storage::Store,
    group: i64,
    id: i64,
    live: &Value,
    current: &Value,
    now: i64,
) -> Result<()> {
    let mut body = json!({"chat_id":group,"user_id":id,"use_independent_chat_permissions":true});
    if current["action"] == "mute" {
        ensure!(
            matches_live(live, current),
            "Права участника уже изменились. Проверьте их через /info."
        );
        let previous = &current["previous"];
        let until = num(&previous["until"]);
        if previous["permissions"].is_object() && (until == 0 || until > now) {
            ensure!(
                until == 0 || until >= now + 35,
                "До окончания прежнего ограничения осталось меньше 35 секунд. Дождитесь его снятия."
            );
            if previous["resume"]["newcomer"].is_object() {
                ensure!(
                    crate::newcomers::refresh(api, store, current, &previous["resume"], now)
                        .await?,
                    "Права участника уже изменились. Проверьте их через /info."
                );
                return Ok(());
            }
            body["permissions"] = previous["permissions"].clone();
            body["until_date"] = json!(until);
        }
    } else if live["status"] == "restricted" {
        ensure!(
            live["can_send_messages"] == false,
            "Участник уже может писать. Измените остальные разрешения через /info."
        );
        let mut flags = normalized(live);
        if flags != permissions(false) {
            let until = num(&live["until_date"]);
            ensure!(
                until == 0 || until >= now + 35,
                "Дождитесь окончания действующего ограничения."
            );
            flags["can_send_messages"] = json!(true);
            body["permissions"] = flags;
            body["until_date"] = json!(until);
        }
    }
    if body["permissions"].is_null() {
        body["permissions"] = permissions(true);
    }
    api.call("restrictChatMember", body).await?;
    Ok(())
}

impl App {
    async fn restore_previous(&self, key: &str, ticket: &Value, now: i64) -> Result<()> {
        let group = num(&ticket["group"]);
        let id = num(&ticket["id"]);
        let until = telegram_until(ticket);
        if ticket["action"] != "mute"
            || id <= 0
            || group >= 0
            || key != restriction_key(group, id)
            || (until != 0 && until < now + 35)
        {
            return Ok(());
        }
        if ticket["newcomer"].is_object() {
            crate::newcomers::refresh(&self.api, &self.store, ticket, ticket, now).await?;
            return Ok(());
        }
        if !ticket["previous"].is_object() {
            return Ok(());
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        if live["user"]["id"] == id
            && matches_live(&live, ticket)
            && self.store.get(key, 0)? == *ticket
        {
            release(&self.api, &self.store, group, id, &live, ticket, now).await?;
        }
        Ok(())
    }

    pub(crate) async fn sweep_sanctions(&self, now: i64) -> Result<()> {
        for (key, ticket) in self.store.due("sanction:", now)?.into_iter().take(50) {
            let done = self.restore_previous(&key, &ticket, now).await;
            if self.store.get(&key, 0)? != ticket {
                continue;
            }
            if let Err(e) = done {
                eprintln!("Не удалось вернуть разрешения после мута: {e}");
                let retry = if now - num(&ticket["until"]) >= 3600 {
                    900
                } else {
                    30
                };
                self.store.put(&key, &ticket, now + retry)?;
            } else {
                self.store.remove(&key)?;
            }
        }
        Ok(())
    }
}
