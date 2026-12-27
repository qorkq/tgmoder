//! Exclude an added bot separately from any action against the inviter.
//! A service message is enough for removal but never for penalizing a person.
use crate::app::{Context, num, present, text};
use anyhow::Result;
use serde_json::{Value, json};
use tgmoderator::{commands, settings::human_duration};

fn action(cfg: &Value) -> &'static str {
    match text(&cfg["botPenalty"]) {
        "warn" => "warn",
        "mute" => "mute",
        "ban" => "ban",
        "kick" => "kick",
        _ => "off",
    }
}

fn duration_key(action: &str) -> Option<&'static str> {
    match action {
        "warn" => Some("botWarnTime"),
        "mute" => Some("botMuteTime"),
        "ban" => Some("botBanTime"),
        _ => None,
    }
}
pub(crate) fn duration(cfg: &Value, op: &str) -> i64 {
    let Some(key) = duration_key(op) else {
        return 0;
    };
    cfg[key]
        .as_i64()
        .filter(|n| *n == 0 || (30..=31_536_000).contains(n))
        .unwrap_or(if op == "warn" { 0 } else { 3600 })
}

impl Context<'_> {
    pub(crate) async fn remove_added_bot(
        &self,
        inviter: &Value,
        direct: Option<i64>,
    ) -> Result<()> {
        let group = self.group();
        let bot = self.actor();
        let from = num(&inviter["id"]);
        if from <= 0
            || from == bot
            || inviter["is_bot"] == true
            || self.message["sender_chat"].is_object()
        {
            return Ok(());
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":from}))
            .await?;
        if live["user"]["id"] != from
            || matches!(text(&live["status"]), "creator" | "administrator")
        {
            return Ok(());
        }
        self.punish(
            bot,
            "kick",
            0,
            "Добавлять ботов могут только администраторы",
        )
        .await?;
        let op = action(self.config);
        if direct == Some(from) && op != "off" && present(&live) && live["user"]["is_bot"] != true {
            let ticket = json!({"at":self.event_time(),"from":from,"action":op,"seconds":duration(self.config,op)});
            self.store
                .put(&format!("bot-added:{group}:{bot}"), &ticket, self.now + 300)?;
            self.confirm_bot_inviter(direct).await?;
        }
        Ok(())
    }

    pub(crate) async fn confirm_bot_inviter(&self, direct: Option<i64>) -> Result<()> {
        let Some(uid) = direct else {
            return Ok(());
        };
        let group = self.group();
        let bot = self.actor();
        let event = self.message;
        if self.config["blockBots"] != true
            || self.user["is_bot"] != true
            || event["new_chat_member"]["user"]["id"] != bot
            || event["new_chat_member"]["status"] != "member"
            || event["from"]["id"] != uid
            || event["from"]["is_bot"] == true
            || !self.direct_invitation()
        {
            return Ok(());
        }
        let key = format!("bot-added:{group}:{bot}");
        let ticket = self.store.get(&key, self.now)?;
        let op = action(self.config);
        let seconds = duration(self.config, op);
        if ticket["from"] != uid
            || num(&ticket["at"]).abs_diff(self.event_time()) > 2
            || ticket["action"] != op
            || op == "off"
            || ticket["seconds"] != seconds
            || !self.store.consume_preview(&key, &ticket, self.now)?
        {
            return Ok(());
        }
        // Never reinterpret a missing identity, a private role or a membership
        // change as proof that an ordinary person added the bot.
        if !self.store.roles(group, uid)?.is_empty()
            || self
                .store
                .named_grants(group, uid, self.now)?
                .as_object()
                .is_some_and(|grants| !grants.is_empty())
            || !self
                .store
                .get(&format!("captcha:{group}:{uid}"), self.now)?
                .is_null()
        {
            return Ok(());
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":uid}))
            .await?;
        if live["user"]["id"] != uid
            || live["user"]["is_bot"] == true
            || !present(&live)
            || !matches!(text(&live["status"]), "member" | "restricted")
        {
            return Ok(());
        }
        let person = Context {
            user: &live["user"],
            role: "user",
            ..*self
        };
        let notice = person
            .punish(uid, op, seconds, "Добавление бота без разрешения")
            .await?;
        if self.config["silent"] != true || notice.incomplete {
            person.send_notice(notice, true).await?;
        }
        Ok(())
    }
}

pub(crate) fn handles(key: &str) -> bool {
    matches!(
        key.split('.').next(),
        Some("botGate" | "botPenalty" | "botWarnTime" | "botMuteTime" | "botBanTime")
    )
}

pub(crate) fn change(
    cfg: &Value,
    key: &str,
    input: Option<&str>,
) -> Result<(Value, String), String> {
    let (field, op) = key.split_once('.').unwrap_or((key, ""));
    let mut next = cfg.clone();
    match (field, op, input) {
        ("botGate", "on" | "off", None) => next["blockBots"] = json!(op == "on"),
        ("botPenalty", "off" | "warn" | "kick" | "mute" | "ban", None) => {
            next["botPenalty"] = json!(op)
        }
        (_, "", Some(raw)) if duration_key(action(cfg)) == Some(field) => {
            next[field] = json!(
                commands::duration_seconds(raw)
                    .ok_or("Укажите 0 или срок от 30 секунд до года.")?
            );
        }
        _ => return Err("Откройте настройки добавления ботов заново.".into()),
    }
    Ok((next, "botGate".into()))
}

pub(crate) fn prompt(field: &str, cfg: &Value) -> Option<String> {
    let op = action(cfg);
    if duration_key(op) != Some(field) {
        return None;
    }
    let en = cfg["lang"] == "en";
    let current = human_duration(duration(cfg, op), en);
    Some(if en {
        format!(
            "Choose a duration from 30 seconds to one year, e.g. 2h 30m. Send 0 for no expiry.\n\nCurrent value · {current}\n/cancel to go back."
        )
    } else {
        format!(
            "Укажите срок от 30 секунд до года, например 2ч 30м. Для бессрочного действия отправьте 0.\n\nСейчас · {current}\nДля отмены — /cancel."
        )
    })
}

pub(crate) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    if page != "botGate" {
        return None;
    }
    let en = cfg["lang"] == "en";
    let tr = |ru: &'static str, eng: &'static str| if en { eng } else { ru };
    let button = |op: &str, field: &str, label: &str, on: bool| {
        let mut b = json!({"text":label,"callback_data":format!("{op}:{group}:{field}")});
        if on {
            b["style"] = json!("success");
        }
        b
    };
    let on = cfg["blockBots"] == true;
    let active = action(cfg);
    let mut rows = vec![vec![
        button("t", "botGate.off", tr("Выключить", "Off"), !on),
        button("t", "botGate.on", tr("Включить", "On"), on),
    ]];
    let choice =
        |op: &str, label: &str| button("t", &format!("botPenalty.{op}"), label, op == active);
    rows.push(vec![
        choice("off", tr("Без наказания", "No penalty")),
        choice("warn", tr("⚠️ Варн", "⚠️ Warn")),
    ]);
    rows.push(vec![
        choice("kick", tr("Исключить", "Kick")),
        choice("mute", tr("🔇 Мут", "🔇 Mute")),
        choice("ban", tr("🚫 Бан", "🚫 Ban")),
    ]);
    if let Some(key) = duration_key(active) {
        let s = human_duration(duration(cfg, active), en);
        let label = if active == "warn" {
            tr("Срок варна", "Warning expiry")
        } else {
            tr("Срок наказания", "Penalty duration")
        };
        rows.push(vec![button("e", key, &format!("{label} · {s}"), false)]);
    }
    rows.push(vec![button("s", "block", tr("‹ Назад", "‹ Back"), false)]);
    let intro = tr(
        "Оставляю ботов, которых добавили администраторы Telegram. Остальных исключаю из группы.",
        "I keep bots added by Telegram administrators and remove other bots.",
    );
    let status = if on {
        tr("Включено", "On")
    } else {
        tr("Выключено", "Off")
    };
    let title = tr("Добавление ботов", "Adding bots");
    let about = tr(
        "Ниже выберите действие для пригласившего. Оно сработает только при включённой защите, если Telegram подтвердит, кто добавил бота. На сотрудников группы и участников с исключениями оно не распространяется.",
        "Choose a penalty for the inviter below. It applies only when protection is on and Telegram confirms who added the bot. Group staff and exempt members are excluded.",
    );
    Some(
        json!({"text":format!("<b>🤖 {title}</b> · {status}\n\n{intro}\n\n{about}"),"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}}),
    )
}
