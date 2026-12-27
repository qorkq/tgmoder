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
    if settings::REPLY_TIMERS.contains(&key)
        || settings::SERVICE_EVENTS.iter().any(|e| e.0 == key)
        || settings::service_field(key).is_some()
        || matches!(key, "deleteProfileEvents" | "deleteService")
        || matches!(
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
                | "manualSilent"
                | "deleteCommands"
                | "deleteAfter"
                | "timerIgnore"
                | "timerIgnoreChannels"
                | "timerProtectStaff"
        )
    {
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
                | "timezoneName"
                | "timezoneMinutes"
                | "forwardRules"
                | "quoteRules"
                | "nameRules"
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
                | "guardTime"
                | "guardWebRules"
                | "guardQuestion"
                | "guardAnswers"
                | "guardWelcomeLocation"
                | "approvalWelcome"
                | "joinBlock"
                | "joinAccess"
                | "joinBlockTime"
                | "leaveBlockTime"
                | "quickBlockTime"
                | "quickWindow"
                | "quickClean"
                | "massAction"
                | "massDuration"
                | "botPenalty"
                | "botWarnTime"
                | "botMuteTime"
                | "botBanTime"
                | "guardPenalty"
        )
}

fn portable(mut cfg: Value) -> Value {
    repeat::poll::strip(&mut cfg);
    // Member invite permissions must be checked in the destination group.
    if cfg["checkInvite"] == "gate" {
        cfg["checkInvite"] = json!("off");
    }
    let defaults = settings::defaults();
    if let Some(fields) = cfg.as_object_mut() {
        fields.retain(|k, _| transferable(k, &defaults));
    }
    cfg
}

// The immutable snapshot stays private. The owner chooses which sections
// can replace destination fields when the one-time preview is confirmed.
const PARTS: &[(&str, &str)] = &[
    ("settings", "Настройки"),
    ("commands", "Команды"),
    ("stickers", "Стикеры и GIF"),
    ("captcha", "Капча и страж"),
    ("welcome", "Приветствие"),
    ("rules", "Правила"),
];

fn section(key: &str) -> &'static str {
    match key {
        "welcome"
        | "welcomeOn"
        | "welcomeOnce"
        | "welcomeClean"
        | "approvalWelcome"
        | "guardWelcome"
        | "guardWelcomeLocation" => "welcome",
        "rules" | "accessRules" | "guardWebRules" => "rules",
        "custom" | "aliases" | "replies" | "responseOptions" => "commands",
        "magic" | "magicOn" | "blockedMedia" => "stickers",
        "botGuard" | "approval" => "captcha",
        k if k.starts_with("captcha") || k.starts_with("guard") => "captcha",
        _ => "settings",
    }
}

// Older snapshots do not have a selection. They transfer every section.
fn include(backup: &Value, part: &str) -> bool {
    backup["include"][part] != false
}

const MEDIA: &[&str] = &["formatting", "attachments", "buttons"];

fn transfer_plan(current: &Value, backup: &Value, same: bool) -> Result<Value> {
    let mut destination = current.clone();
    let snapshot = portable(backup["config"].clone());
    let defaults = settings::defaults();
    let obj = destination.as_object_mut().context(EXPIRED)?;
    let fields = snapshot.as_object().context(EXPIRED)?;
    let selected = |key: &str| include(backup, section(key));
    let full = |key: &str| !MEDIA.contains(&key) && selected(key);
    obj.retain(|key, _| !transferable(key, &defaults) || !full(key));
    for (key, value) in fields {
        if full(key) {
            obj.insert(key.clone(), value.clone());
        }
    }
    // A template owns its formatting, article, attachments and buttons.
    // Copy or remove each field in these shared maps independently.
    for &family in MEDIA {
        let mut map = current[family].as_object().cloned().unwrap_or_default();
        map.retain(|k, _| !selected(k));
        if let Some(incoming) = snapshot[family].as_object() {
            map.extend(
                incoming
                    .iter()
                    .filter(|(k, _)| selected(k))
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }
        if map.is_empty() {
            if current
                .get(family)
                .is_some_and(|v| v.as_object().is_some_and(|a| !a.is_empty()))
            {
                obj.remove(family);
            }
        } else {
            obj.insert(family.to_owned(), Value::Object(map));
        }
    }
    if !same && include(backup, "settings") {
        // Transferring a draft or an old announcement must never silently
        // start posting in a new chat. Its owner can review and re-enable it.
        if obj.contains_key("nightNotices") {
            obj.insert("nightNotices".into(), json!(false));
        }
        obj.retain(|key, _| !key.starts_with("repeatTopic") && !key.starts_with("repeatPin"));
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
    if include(backup, "settings") {
        repeat::poll::preserve(current, &mut destination);
    }
    for (enabled, kind) in [("captcha", "captchaMode"), ("guardCaptcha", "guardMode")] {
        if include(backup, "captcha")
            && destination[enabled] == true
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

fn included_text(backup: &Value) -> String {
    PARTS
        .iter()
        .map(|(part, label)| {
            let action = if include(backup, part) {
                "из копии"
            } else {
                "оставить как в группе"
            };
            format!("• {label} — {action}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn backup_message(token: &str, ticket: &Value) -> Value {
    let cfg = &ticket["config"];
    let expires = num(&ticket["created"]).saturating_add(LIFETIME);
    let revision = text(&ticket["revision"]);
    let body = format!(
        "💾 <b>Копия настроек</b>\n\nГруппа «{}»\n{}\nДействует до {}.\n\n<b>Что перенести</b>\n{}\n\nВ раздел «Команды» входят автоответы и псевдонимы, а в «Стикеры и GIF» — привязки и блокировки. Правила и приветствие переносятся вместе с оформлением. Изменение выбора отменит прошлый предпросмотр.\n\nПерешлите это сообщение в нужную группу или отправьте туда команду ниже. Перед изменениями я пришлю вам список отличий. Восстановить копию можете только вы.\n\n<code>/restore {token}</code>",
        escape(text(&ticket["name"])),
        summary(cfg),
        timestamp(expires, cfg),
        included_text(ticket)
    );
    let choices = PARTS
        .iter()
        .map(|(part, label)| {
            let icon = if include(ticket, part) { "✅" } else { "❌" };
            button(
                &format!("{icon} {label}"),
                &format!("{part}.{revision}"),
                token,
            )
        })
        .collect::<Vec<_>>();
    let mut rows: Vec<_> = choices.chunks(2).map(|row| row.to_vec()).collect();
    rows.push(vec![button("🗑 Удалить копию", "revoke", token)]);
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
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
        let data = json!({"user":ctx.actor(),"source":ctx.group(),"name":title,"config":snapshot,"created":ctx.now,
            "revision":&id()[..12],"include":{}});
        self.store.put(&key, &data, until)?;
        let message = self
            .api
            .send(ctx.actor(), backup_message(&token, &data))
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
        let next = transfer_plan(&current, &backup, source == group)?;
        let mut changed = Vec::new();
        for (label, fields) in [
            (
                "шаблоны и оформление",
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
                    "joinBlock",
                    "joinAccess",
                    "joinBlockTime",
                    "lockLeave",
                    "lockRejoin",
                    "leaveBlockTime",
                    "quickBlockTime",
                    "quickWindow",
                    "quickClean",
                    "lockMass",
                    "massAction",
                    "massDuration",
                    "massLimit",
                    "massWindow",
                    "blockBots",
                    "botPenalty",
                    "botWarnTime",
                    "botMuteTime",
                    "botBanTime",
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
        let note = if !include(&backup, "settings") {
            "Публикации по расписанию останутся без изменений.\n"
        } else if source != group {
            "Публикации по расписанию и уведомления о ночном режиме перенесу выключенными. Перед запуском проверьте время и тексты.\n"
        } else {
            ""
        };
        let list = if changed.is_empty() {
            String::new()
        } else {
            format!("В том числе {}.\n", changed.join(", "))
        };
        let body = format!(
            "💾 <b>Восстановление настроек</b>\n\nИз группы «{}»\nВ группу «{}» [<code>{group}</code>]\n\nЧисло изменений — {count}.\n{list}{}\n\n{}\n\n{note}Опросы этой группы останутся на своих местах в расписании. Сохраню роли, предупреждения, чёрный список, привязанные чаты, темы и доступ администраторов.\n\nПодтвердите в течение трёх минут. Отменить восстановление можно будет в течение десяти минут, пока настройки не менялись.",
            escape(text(&backup["name"])),
            escape(text(&target["title"])),
            summary(&next),
            included_text(&backup)
        );
        let token = id();
        let sent = self.api.send(ctx.actor(),json!({"text":body,"parse_mode":"HTML","reply_markup":{
           "inline_keyboard":[[button("Нет, отменить","cancel",&token),button("✅ Восстановить","yes",&token)]]}})).await?;
        let state = json!({"user":ctx.actor(),"message":sent["message_id"],"source":source,"code":code,"group":group,"revision":backup["revision"],"reschedule":include(&backup,"settings"),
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
        let choice = op
            .split_once('.')
            .filter(|(part, _)| PARTS.iter().any(|(name, _)| name == part));
        let key = if op == "revoke" || choice.is_some() {
            format!("backup:{token}")
        } else {
            format!("restore:{token}")
        };
        let ticket = self.store.get(&key, now)?;
        ensure!(
            ticket["message"] == msg["message_id"] && ticket["user"] == actor,
            "{STALE}"
        );
        if let Some((part, revision)) = choice {
            ensure!(
                revision.len() == 12
                    && ticket["revision"] == revision
                    && ticket["config"].is_object(),
                "{STALE}"
            );
            self.require_founder(num(&ticket["source"]), actor).await?;
            let until = num(&ticket["created"]).saturating_add(LIFETIME);
            let mut revised = ticket.clone();
            revised["include"][part] = json!(!include(&ticket, part));
            ensure!(
                PARTS.iter().any(|(section, _)| include(&revised, section)),
                "Выберите хотя бы один раздел для переноса."
            );
            revised["revision"] = json!(&id()[..12]);
            ensure!(
                until > now && self.store.replace_state(&key, &ticket, &revised, until)?,
                "{STALE}"
            );
            if let Err(e) = self.edit(msg, backup_message(token, &revised)).await {
                self.store.replace_state(&key, &revised, &ticket, until)?;
                return Err(e);
            }
            return Ok(String::new());
        }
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
        if ticket["reschedule"] != false {
            self.schedule_repeats(group, &cfg, now)?;
        }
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
            let restored = transfer_plan(&cfg, &json!({"config":other}), same)?;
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

#[cfg(test)]
mod section_tests {
    use super::*;
    #[test]
    fn all_nonempty_combinations_keep_unselected_sections_in_place() -> Result<()> {
        let source = json!({"rules":"A","welcome":"A","welcomeOn":true,"goodbye":"A","goodbyeOn":true,
            "custom":{"greet":"A"},"aliases":{"greet":"hello"},"replies":{"word":"A"},"responseOptions":{"custom":{"greet":{"staff":true}}},
            "magic":{"id":"A"},"blockedMedia":{"entry":{"token":"A"}},"magicOn":true,"approval":"manual",
            "botGuard":true,"guardRules":true,"guardMode":"quiz","guardQuestion":"A","captchaMode":"button",
            "formatting":{"welcome":{"tag":"A"},"rules":{"tag":"A"},"goodbye":{"tag":"A"}},
            "buttons":{"welcome":[["A"]],"rules":[["A"]],"goodbye":[["A"]]},
            "attachments":{"welcome":{"file_id":"A"},"rules":{"file_id":"A"},"goodbye":{"file_id":"A"}},
            "repeatEnabled1":true,"repeatText":"Other","nightNotices":true,"nightDays":31,"repeatTopic1":488,"logChat":-500,"namedRoles":{"foreign":{}}});
        let local = json!({"rules":"B","welcome":"B","welcomeOn":false,"goodbye":"B","goodbyeOn":false,
            "custom":{"greet":"B"},"aliases":{"test":"info"},"replies":{"word":"B"},"responseOptions":{"custom":{"greet":{"staff":false}}},
            "magic":{"id":"B"},"blockedMedia":{"entry":{"token":"B"}},"magicOn":false,"approval":"decline",
            "botGuard":false,"guardRules":false,"guardMode":"math","guardQuestion":"B","captchaMode":"presentation",
            "formatting":{"welcome":{"tag":"B"},"rules":{"tag":"B"},"goodbye":{"tag":"B"}},
            "buttons":{"welcome":[["B"]],"rules":[["B"]],"goodbye":[["B"]]},
            "attachments":{"welcome":{"file_id":"B"},"rules":{"file_id":"B"},"goodbye":{"file_id":"B"}},
            "repeatEnabled1":true,"repeatText":"Local","nightNotices":true,"nightDays":96,"repeatTopic1":888,"logChat":-900,"namedRoles":{"local":{}}});
        let fields = [
            (
                "settings",
                &["goodbye", "goodbyeOn", "repeatText", "nightDays"][..],
            ),
            (
                "commands",
                &["custom", "aliases", "replies", "responseOptions"][..],
            ),
            ("stickers", &["magic", "blockedMedia", "magicOn"][..]),
            (
                "captcha",
                &[
                    "approval",
                    "botGuard",
                    "guardRules",
                    "guardMode",
                    "guardQuestion",
                    "captchaMode",
                ][..],
            ),
            ("welcome", &["welcome", "welcomeOn"][..]),
            ("rules", &["rules"][..]),
        ];
        for bits in 1..(1 << PARTS.len()) {
            let mut backup = json!({"config":source});
            for (i, (part, _)) in PARTS.iter().enumerate() {
                backup["include"][*part] = json!(bits & (1 << i) != 0);
            }
            let result = transfer_plan(&local, &backup, false)?;
            for (part, keys) in fields {
                let expected = if include(&backup, part) {
                    &source
                } else {
                    &local
                };
                for &k in keys {
                    assert_eq!(result[k], expected[k], "Selection {bits}, {part} / {k}");
                    if matches!(k, "welcome" | "rules" | "goodbye") {
                        for &f in MEDIA {
                            assert_eq!(result[f][k], expected[f][k], "{bits}: {f} / {k}");
                        }
                    }
                }
            }
            assert_eq!(result["repeatEnabled1"], !include(&backup, "settings"));
            assert_eq!(result["nightNotices"], !include(&backup, "settings"));
            assert_eq!(transfer_plan(&local, &backup, true)?["nightNotices"], true);
            if !include(&backup, "settings") {
                assert_eq!(result["repeatTopic1"], 888)
            }
            assert_eq!(result["logChat"], -900);
            assert_eq!(result["namedRoles"], local["namedRoles"]);
        }
        Ok(())
    }
}
