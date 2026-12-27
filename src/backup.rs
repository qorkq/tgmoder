//! A forwarded backup only contains an opaque reference. Both the snapshot and
//! the proposed changes stay on the bot's host, never in user-provided JSON.
use crate::{
    app::{App, Context, num, text},
    moderation::{escape, timestamp},
    repeat, settings, web_config,
};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

const LIFETIME: i64 = 7 * 86400;
const EXPIRED: &str = "Копия недоступна или срок её действия истёк. Создайте новую через /backup.";
const STALE: &str = "Кнопка устарела. Запросите предпросмотр заново.";

fn id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn valid(code: &str) -> bool {
    code.len() == 32 && code.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn forwarded<'a>(message: &'a Value, bot: &Value) -> Option<&'a str> {
    let origin = &message["forward_origin"];
    if origin["type"] != "user" || origin["sender_user"]["id"] != bot["id"] || !bot["id"].is_i64() {
        return None;
    }
    message["text"]
        .as_str()?
        .lines()
        .find_map(|line| line.strip_prefix("/restore ").filter(|s| valid(s)))
}

fn transferable(key: &str, defaults: &Value) -> bool {
    // IDs, administrative powers, audit destinations and the current emergency
    // state belong to the receiving group. Unknown future fields default to local.
    if matches!(
        key,
        "requiredChannel"
            | "requiredChats"
            | "subscriptionTitles"
            | "subscriptionAny"
            | "subscriptionSelf"
            | "subscription"
            | "blacklist"
            | "exceptChannels"
            | "link"
            | "topicIds"
            | "logChat"
            | "staffChat"
            | "reportTo"
            | "reports"
            | "requireChangeInfo"
            | "anonBan"
            | "anonPin"
            | "anonDelete"
            | "anonPromote"
            | "adminOnly"
            | "scanMedia"
            | "deleteAfter"
            | "timerIgnore"
            | "timerIgnoreChannels"
            | "timerProtectStaff"
    ) {
        return false;
    }
    if key.starts_with("repeatTopic") {
        return false;
    }
    defaults.get(key).is_some()
        || repeat::handles(key)
        || matches!(
            key,
            "aliases"
                | "replies"
                | "responseOptions"
                | "attachments"
                | "buttons"
                | "formatting"
                | "mediaRules"
                | "alphabetRules"
                | "forwardRules"
                | "blockedMedia"
                | "penalties"
                | "captchaMode"
                | "captchaDuration"
                | "captchaDeleteService"
                | "captchaButton"
                | "captchaText"
                | "captchaQuestion"
                | "captchaAnswers"
                | "captchaPresentationText"
                | "captchaRulesText"
                | "captchaRulesButton"
                | "captchaWebText"
                | "captchaWebButton"
                | "guardMode"
                | "guardQuestion"
                | "guardAnswers"
                | "guardWelcomeLocation"
                | "guardPenalty"
        )
}

fn portable(mut cfg: Value) -> Value {
    repeat::poll::strip(&mut cfg);
    let defaults = settings::defaults();
    if let Some(fields) = cfg.as_object_mut() {
        fields.retain(|k, _| transferable(k, &defaults));
    }
    cfg
}

fn proposed(mut destination: Value, snapshot: &Value, same: bool) -> Result<Value> {
    let polls = destination.clone();
    let defaults = settings::defaults();
    let obj = destination.as_object_mut().context(EXPIRED)?;
    obj.retain(|k, _| !transferable(k, &defaults));
    obj.extend(
        portable(snapshot.clone())
            .as_object()
            .context(EXPIRED)?
            .clone(),
    );
    if !same {
        // Transferring a draft or an old announcement must never silently
        // start posting in a new chat. Its owner can review and re-enable it.
        obj.retain(|key, _| !key.starts_with("repeatTopic"));
        for n in repeat::SLOTS {
            let enabled = format!("repeatEnabled{n}");
            let field = if n == 1 {
                "repeatText".to_owned()
            } else {
                format!("repeatText{n}")
            };
            if obj.contains_key(&enabled)
                || obj.get(&field).is_some_and(|v| !text(v).is_empty())
                || obj.get("attachments").unwrap_or(&Value::Null)[&field].is_object()
                || obj.get("buttons").unwrap_or(&Value::Null)[&field].is_array()
            {
                obj.insert(enabled, json!(false));
            }
        }
    }
    repeat::poll::preserve(&polls, &mut destination);
    for (enabled, kind) in [("captcha", "captchaMode"), ("guardCaptcha", "guardMode")] {
        if destination[enabled] == true
            && let Some(error) = web_config::missing(text(&destination[kind]))
        {
            anyhow::bail!(error);
        }
    }
    Ok(destination)
}

fn count(value: &Value) -> usize {
    value
        .as_object()
        .map_or(0, |o| o.values().filter(|v| !v.is_null()).count())
}

fn summary(cfg: &Value) -> String {
    format!(
        "Команды — {} · псевдонимы — {}\nАвтоответы — {} · стикеры и GIF — {}",
        count(&cfg["custom"]),
        count(&cfg["aliases"]),
        count(&cfg["replies"]),
        count(&cfg["magic"])
    )
}

fn button(label: &str, op: &str, token: &str) -> Value {
    json!({"text":label,"callback_data":format!("savecfg:{op}:{token}")})
}

impl App {
    pub(crate) async fn create_backup(&self, ctx: &Context<'_>) -> Result<()> {
        self.require_founder(ctx.group(), ctx.actor()).await?;
        let token = id();
        let pointer = format!("last-backup:{}:{}", ctx.actor(), ctx.group());
        let previous = self.store.get(&pointer, ctx.now)?;
        let key = format!("backup:{token}");
        let snapshot = portable(self.config(ctx.group())?);
        let until = ctx.now + LIFETIME;
        let title = text(&ctx.chat["title"]);
        let body = format!(
            "💾 <b>Копия настроек</b>\n\nГруппа «{}»\n{}\nДействует до {}.\n\nПерешлите это сообщение в нужную группу или отправьте туда команду ниже. Перед изменениями я пришлю вам список отличий. Восстановить копию можете только вы.\n\n<code>/restore {token}</code>",
            escape(title),
            summary(&snapshot),
            timestamp(until, num(&ctx.config["timezone"]))
        );
        let data = json!({"user":ctx.actor(),"source":ctx.group(),"name":title,"config":snapshot,"created":ctx.now});
        self.store.put(&key, &data, until)?;
        let message = self
            .api
            .send(
                ctx.actor(),
                json!({"text":body,"parse_mode":"HTML","reply_markup":{
           "inline_keyboard":[[button("🗑 Удалить копию","revoke",&token)]]}}),
            )
            .await;
        let sent = match message {
            Ok(msg) => msg,
            Err(e) => {
                self.store.remove_state(&key, &data)?;
                return Err(e);
            }
        };
        let mut bound = data.clone();
        bound["message"] = sent["message_id"].clone();
        ensure!(
            self.store.replace_state(&key, &data, &bound, until)?,
            "{STALE}"
        );
        self.store.put(&pointer, &json!(token), until)?;
        if let Some(old) = previous.as_str().filter(|v| valid(v)) {
            self.store.remove(&format!("backup:{old}"))?;
        }
        ctx.send("💾 Копия настроек отправлена в личные сообщения. Она действует семь дней и заменяет предыдущую копию этой группы.",json!({})).await?;
        Ok(())
    }

    async fn restore_access(&self, user: i64, group: i64) -> Result<Value> {
        let chat = self.panel_chat(group, user).await?;
        let role = self.role(group, user).await?;
        ensure!(
            matches!(role.as_str(), "admin" | "owner" | "cofounder"),
            "Настройки группы недоступны."
        );
        Ok(chat)
    }

    pub(crate) async fn restore_preview(&self, ctx: &Context<'_>, code: &str) -> Result<()> {
        ensure!(
            valid(code),
            "Укажите код из личного сообщения с копией настроек."
        );
        let backup = self.store.get(&format!("backup:{code}"), ctx.now)?;
        ensure!(
            backup["user"] == ctx.actor() && backup["config"].is_object(),
            "{EXPIRED}"
        );
        let source = num(&backup["source"]);
        let group = ctx.group();
        self.require_founder(source, ctx.actor()).await?;
        let target = self.restore_access(ctx.actor(), group).await?;
        let current = self.config(group)?;
        let next = proposed(current.clone(), &backup["config"], source == group)?;
        let mut changed = Vec::new();
        for (label, fields) in [
            (
                "правила и приветствия",
                &[
                    "rules",
                    "welcome",
                    "goodbye",
                    "welcomeOn",
                    "goodbyeOn",
                    "formatting",
                    "attachments",
                    "buttons",
                ][..],
            ),
            (
                "доступ и проверка новичков",
                &[
                    "approval",
                    "lockJoin",
                    "lockMass",
                    "captcha",
                    "captchaMode",
                    "botGuard",
                    "guardMode",
                    "guardRules",
                    "guardCaptcha",
                ][..],
            ),
            (
                "команды и автоответы",
                &[
                    "custom",
                    "replies",
                    "aliases",
                    "responseOptions",
                    "magic",
                    "magicOn",
                ][..],
            ),
            (
                "предупреждения и наказания",
                &["warnLimit", "warnDuration", "warnAction", "penalties"][..],
            ),
        ] {
            if fields.iter().any(|k| current[*k] != next[*k]) {
                changed.push(label);
            }
        }
        let keys = current
            .as_object()
            .context(EXPIRED)?
            .keys()
            .chain(next.as_object().context(EXPIRED)?.keys())
            .filter(|k| current[*k] != next[*k])
            .collect::<std::collections::BTreeSet<_>>();
        let count = keys.len();
        if count == 0 {
            ctx.send("Настройки уже совпадают с копией.", json!({}))
                .await?;
            return Ok(());
        }
        let note = if source != group {
            "Публикации по расписанию перенесу выключенными. Проверьте тексты перед запуском.\n"
        } else {
            ""
        };
        let list = if changed.is_empty() {
            String::new()
        } else {
            format!("В том числе {}.\n", changed.join(", "))
        };
        let body = format!(
            "💾 <b>Восстановление настроек</b>\n\nИз группы «{}»\nВ группу «{}» [<code>{group}</code>]\n\nЧисло изменений — {count}.\n{list}{}\n\n{note}Опросы этой группы останутся на своих местах в расписании. Сохраню роли, предупреждения, чёрный список, привязанные чаты, темы и доступ администраторов.\n\nПодтвердите в течение трёх минут. Отменить восстановление можно будет в течение десяти минут, пока настройки не менялись.",
            escape(text(&backup["name"])),
            escape(text(&target["title"])),
            summary(&next)
        );
        let token = id();
        let sent = self.api.send(ctx.actor(),json!({"text":body,"parse_mode":"HTML","reply_markup":{
           "inline_keyboard":[[button("Нет, отменить","cancel",&token),button("✅ Восстановить","yes",&token)]]}})).await?;
        let state = json!({"user":ctx.actor(),"message":sent["message_id"],"source":source,"code":code,"group":group,
            "before":self.store.config(group)?,"after":next,"name":target["title"]});
        // Another settings update may have arrived while the preview was sent.
        ensure!(
            self.config(group)? == current,
            "Настройки уже изменились. Запросите новый предпросмотр."
        );
        self.store
            .put(&format!("restore:{token}"), &state, ctx.now + 180)?;
        ctx.send(
            "💾 Предпросмотр отправлен в личные сообщения. Настройки группы пока не изменены.",
            json!({}),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn backup_callback(&self, q: &Value, now: i64) -> Result<String> {
        let actor = num(&q["from"]["id"]);
        let msg = &q["message"];
        let (op, token) = text(&q["data"])
            .strip_prefix("savecfg:")
            .and_then(|s| s.split_once(':'))
            .context(STALE)?;
        ensure!(
            valid(token)
                && msg["chat"]["id"] == actor
                && msg["chat"]["type"] == "private"
                && num(&msg["message_id"]) > 0,
            "{STALE}"
        );
        let key = if op == "revoke" {
            format!("backup:{token}")
        } else {
            format!("restore:{token}")
        };
        let ticket = self.store.get(&key, now)?;
        ensure!(
            ticket["message"] == msg["message_id"] && ticket["user"] == actor,
            "{STALE}"
        );
        if op == "revoke" || (op == "cancel" && ticket["undo"] != true) {
            ensure!(self.store.consume_preview(&key, &ticket, now)?, "{STALE}");
            let line = if op == "revoke" {
                "Копия удалена. Восстановить её по старому коду больше нельзя."
            } else {
                "Отменено. Настройки группы не изменились."
            };
            self.edit(
                msg,
                json!({"text":line,"reply_markup":{"inline_keyboard":[]}}),
            )
            .await?;
            return Ok(String::new());
        }
        let undo = ticket["undo"] == true;
        ensure!(
            matches!((op, undo), ("yes", false) | ("undo", true)),
            "{STALE}"
        );
        let group = num(&ticket["group"]);
        let chat = self.restore_access(actor, group).await?;
        if !undo {
            self.require_founder(num(&ticket["source"]), actor).await?;
        }
        ensure!(
            self.store.commit_restore(&key, &ticket, now)?,
            "Настройки изменились или копия уже недоступна. Запросите новый предпросмотр."
        );
        let cfg = self.config(group)?;
        self.schedule_repeats(group, &cfg, now)?;
        let title = escape(text(&chat["title"]));
        let body = if undo {
            format!("↩️ В группе «{title}» возвращены прежние настройки.")
        } else {
            format!(
                "✅ В группе «{title}» восстановлены настройки из копии. Если понадобится, отмените восстановление в течение десяти минут."
            )
        };
        let mut rows = vec![vec![
            json!({"text":"⚙️ Настройки группы","callback_data":format!("s:{group}:main")}),
        ]];
        if !undo {
            rows.insert(
                0,
                vec![button("↩️ Вернуть прежние настройки", "undo", token)],
            );
        }
        let payload =
            json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}});
        if self.edit(msg, payload.clone()).await.is_err() {
            let new = self.api.send(actor, payload).await?;
            if !undo {
                let pending = self.store.get(&key, now)?;
                let mut bound = pending.clone();
                bound["message"] = new["message_id"].clone();
                self.store
                    .replace_state(&key, &pending, &bound, now + 600)?;
            }
        }
        self.context(&chat, &q["from"], msg, &cfg, "admin", now)
            .event(
                crate::audit::Event::Settings,
                &format!(
                    "Администратор {actor} {}.",
                    if undo {
                        "отменил восстановление настроек"
                    } else {
                        "восстановил настройки группы из копии"
                    }
                ),
            )
            .await;
        Ok(String::new())
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    #[test]
    fn a_private_poll_never_travels_in_a_backup_or_turns_into_a_text_post() -> Result<()> {
        let cfg = json!({"repeatText":"","repeatPoll1":{"owner":18,"message":99,"question":"priv"},
            "repeatEnabled1":true,"repeatTopic1":11,"repeatDays1":[1,3],"repeatMinutes":10,"repeatText2":"обычное","repeatEnabled2":true});
        let snapshot = portable(cfg.clone());
        assert!(!snapshot.to_string().contains("priv"));
        assert!(snapshot["repeatEnabled1"].is_null());
        assert_eq!(snapshot["repeatText2"], "обычное");
        let other = json!({"repeatText":"чужой текст","repeatEnabled1":true,"repeatMinutes":33,
            "attachments":{"repeatText":{"file_id":"xyz"}},"buttons":{"repeatText":[[{"text":"Чужая"}]]}});
        for same in [false, true] {
            let restored = proposed(cfg.clone(), &other, same)?;
            assert_eq!(restored["repeatPoll1"], cfg["repeatPoll1"]);
            assert_eq!(restored["repeatTopic1"], 11);
            assert_eq!(restored["repeatDays1"], json!([1, 3]));
            assert_eq!(restored["repeatMinutes"], 10);
            assert_eq!(restored["repeatEnabled1"], true);
            assert!(restored["attachments"]["repeatText"].is_null());
            assert!(restored["buttons"]["repeatText"].is_null());
            assert_eq!(restored["repeatText"], "");
        }
        Ok(())
    }
}
