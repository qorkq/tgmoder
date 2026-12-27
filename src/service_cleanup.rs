//! Telegram service messages have no ordinary author. Distinguish the event
//! from the post that it refers to (the pinned message or the checklist).
use super::{App, TTL, Value, button, num, screen, tr};
use anyhow::Result;
use serde_json::json;
use tgmoderator::settings::{SERVICE_EVENTS, human_duration, service_field};

pub(super) fn kind(m: &Value) -> Option<&'static str> {
    let has = |keys: &[&str]| keys.iter().any(|k| !m[*k].is_null());
    if has(&[
        "supergroup_chat_created",
        "channel_chat_created",
        "forum_topic_created",
    ]) {
        return Some("protected");
    }
    SERVICE_EVENTS
        .iter()
        .find(|(_, _, _, fields)| has(fields))
        .map(|r| r.0)
        .or_else(|| {
            has(&[
                "group_chat_created",
                "migrate_from_chat_id",
                "migrate_to_chat_id",
                "chat_background_set",
                "proximity_alert_triggered",
                "giveaway_created",
                "giveaway_completed",
                "users_shared",
                "chat_shared",
                "write_access_allowed",
                "connected_website",
            ])
            .then_some("deleteService")
        })
}

fn immediate(cfg: &Value, field: &str) -> bool {
    field != "protected"
        && (cfg["deleteService"] == true
            || cfg[field] == true
            || (matches!(field, "deletePhotoEvents" | "deleteTitleEvents")
                && cfg[field].is_null()
                && cfg["deleteProfileEvents"] == true))
}

pub(crate) fn remove_service(m: &Value, cfg: &Value) -> bool {
    kind(m).is_some_and(|field| immediate(cfg, field))
}

fn status(cfg: &Value, field: &str, en: bool) -> String {
    if immediate(cfg, field) {
        return tr(en, "Сразу", "Now").into();
    }
    let seconds = num(&cfg[format!("{field}NoticeAfter")]);
    if seconds > 0 {
        human_duration(seconds, en)
    } else {
        tr(en, "Оставлять", "Keep").into()
    }
}

pub(super) fn panel(chat: i64, cfg: &Value, page: &str) -> Option<Value> {
    let en = cfg["lang"] == "en";
    let go = |caption: &str, target: &str| button(caption, format!("s:{chat}:{target}"));
    let back = |target: &str| vec![go(tr(en, "‹ Назад", "‹ Back"), target)];
    let mut rows = vec![];
    if page == "delete_service" {
        let all = cfg["deleteService"] == true;
        let intro = tr(
            en,
            "📋 <b>Служебные сообщения</b>\n\nВыберите событие, чтобы задать срок. Справа можно сразу включить или отменить удаление. Бот убирает только уведомление Telegram. Закреплённая запись, список задач и тема остаются на месте.",
            "📋 <b>Service messages</b>\n\nChoose an event to set a delay. The button on the right switches removal on or off. Only Telegram's notice is removed. Pinned posts, checklists and topics remain intact.",
        );
        let body = if all {
            format!(
                "{intro}\n\n{}",
                tr(
                    en,
                    "Сейчас я убираю все доступные уведомления сразу. Отключите общий режим, чтобы вернуться к отдельным правилам.",
                    "All removable notices are currently deleted immediately. Turn off this mode to use individual settings."
                )
            )
        } else {
            intro.to_owned()
        };
        let master = if all {
            tr(en, "✓ Все события · Сразу", "✓ All events · Now")
        } else {
            tr(en, "Удалять все сразу", "Remove all immediately")
        };
        rows.push(vec![button(
            master,
            format!("t:{chat}:deleteService.{}", if all { "off" } else { "on" }),
        )]);
        if !all {
            for &(field, ru, english, _) in SERVICE_EVENTS {
                let key = format!("{field}NoticeAfter");
                let title = tr(en, ru, english);
                let caption = status(cfg, field, en);
                let active = immediate(cfg, field) || num(&cfg[&key]) > 0;
                let mut toggle = button(
                    &format!("{} {caption}", if active { "✓" } else { "○" }),
                    format!("t:{chat}:{key}.{}", if active { "off" } else { "now" }),
                );
                if active {
                    toggle["style"] = json!("success");
                }
                rows.push(vec![go(title, &format!("service.{field}")), toggle]);
            }
        }
        rows.push(back("delete"));
        return Some(screen(&body, rows));
    }
    let field = page.strip_prefix("service.")?;
    let &(_, ru, english, _) = SERVICE_EVENTS.iter().find(|e| e.0 == field)?;
    if cfg["deleteService"] == true {
        return panel(chat, cfg, "delete_service");
    }
    let key = format!("{field}NoticeAfter");
    let title = tr(en, ru, english);
    let note = tr(
        en,
        "Отсчёт начинается с момента события. Новое время применяется к следующим уведомлениям. «Оставлять» отменяет и запущенные таймеры этого события.",
        "The timer starts when Telegram posts the event. Changing the delay affects future notices. Choose Keep to cancel pending timers for this event.",
    );
    let body = format!("📋 <b>{title}</b> · {}\n\n{note}", status(cfg, field, en));
    let choose = |label: &str, op: &str| button(label, format!("t:{chat}:{key}.{op}"));
    rows.push(vec![
        choose(tr(en, "Оставлять", "Keep"), "off"),
        choose(tr(en, "Удалять сразу", "Remove now"), "now"),
    ]);
    for times in [[10, 30, 60], [120, 300, 600]] {
        rows.push(
            times
                .map(|t| choose(&human_duration(t, en), &t.to_string()))
                .to_vec(),
        );
    }
    rows.push(vec![button(
        tr(en, "Указать время", "Custom delay"),
        format!("e:{chat}:{key}"),
    )]);
    rows.push(back("delete_service"));
    Some(screen(&body, rows))
}

impl App {
    pub(crate) async fn service_cleanup(&self, m: &Value, config: &Value, now: i64) -> Result<()> {
        let Some(field) = kind(m) else { return Ok(()) };
        let chat = num(&m["chat"]["id"]);
        let mid = num(&m["message_id"]);
        if field == "protected" || chat >= 0 || mid <= 0 {
            return Ok(());
        }
        if remove_service(m, config) || self.quick_service(m, config, now)? {
            if self
                .api
                .call("deleteMessage", json!({"chat_id":chat,"message_id":mid}))
                .await?
                == true
            {
                self.store.finish_deletions(chat, &[mid], None)?;
            }
            return Ok(());
        }
        let key = format!("{field}NoticeAfter");
        let delay = num(&config[&key]).clamp(0, TTL - 10);
        let sent = num(&m["date"]);
        if delay > 0
            && sent > 0
            && sent > now - TTL
            && sent <= now + 30
            && service_field(&key).is_some()
        {
            self.store.track_notice(chat, mid, sent, delay, &key)?;
        }
        Ok(())
    }
}
