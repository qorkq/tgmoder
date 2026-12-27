//! Group warning policy and a paginated, live list of active warnings.
use crate::{
    app::{App, num, text},
    moderation::{escape, mention, name, timestamp},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::fmt::Write;

fn btn(label: &str, data: String) -> Value {
    json!({"text":label,"callback_data":data})
}
fn panel(body: String, rows: Vec<Vec<Value>>) -> Value {
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows},"link_preview_options":{"is_disabled":true}})
}

pub fn render(group: i64, config: &Value, page: &str) -> Option<Value> {
    if config["lang"] == "en" || !matches!(page, "warnings" | "warnings_more") {
        return None;
    }
    let cb = |op: &str, key: &str, label: &str| btn(label, format!("{op}:{group}:{key}"));
    let go = |key: &str, label: &str| cb("s", key, label);
    let edit = |key: &str, label: &str| cb("e", key, label);
    if page == "warnings_more" {
        return Some(panel("<b>❗️ Дополнительные настройки предупреждений</b>\n\nСрок автоматического предупреждения отсчитывается с момента нарушения. Укажите 0, чтобы предупреждение оставалось до ручной отмены. Общий срок автоматических наказаний применяется к фильтрам группы.".into(),vec![
            vec![edit("autoWarnDuration","🕒 Срок автоматического предупреждения")],vec![edit("duration","⏱ Общий срок автоматических наказаний")],
            vec![edit("warnLimit","🔢 Другой лимит")],vec![go("warnings","🔙 Назад")]
        ]));
    }
    let limit = num(&config["warnLimit"]);
    let action = |key: &str, label: &str| {
        cb(
            "t",
            &format!("warnAction.{key}"),
            &format!(
                "{label}{}",
                if config["warnAction"] == key {
                    " ✅"
                } else {
                    ""
                }
            ),
        )
    };
    let title = match text(&config["warnAction"]) {
        "mute" => "🔇 Ограничить",
        "kick" => "❗️ Исключить",
        "ban" => "🚷 Заблокировать",
        _ => "Выкл ❌",
    };
    let mut body = format!(
        "<b>❗️ Предупреждение пользователей</b>\n\nВыдавайте предупреждения командой /warn в ответ на сообщение или укажите пользователя. Проверьте их количество командой /warns. Эти команды действуют и для сообщений от имени каналов.\n\n<b>Лимит предупреждений</b> — {limit}\n<b>Наказание</b> — {title}"
    );
    let mut rows = vec![
        vec![go("warning_list", "📃 Список предупреждений")],
        vec![action("off", "✖️ Выкл"), action("kick", "❗️ Исключить")],
        vec![
            action("mute", "🔇 Ограничить"),
            action("ban", "🚷 Заблокировать"),
        ],
    ];
    if matches!(text(&config["warnAction"]), "ban" | "mute") {
        let duration = num(&config["warnDuration"]);
        let display = if duration == 0 {
            "Без срока".to_owned()
        } else {
            format!("{duration} сек.")
        };
        let _ = write!(body, "\n<b>Длительность</b> — {display}");
        if config["warnAction"] == "ban" && duration == 0 {
            body.push_str("\n\n⚠️ При автоматическом бессрочном бане Telegram запрещает владельцу писать в группу от имени любого из его каналов.");
        }
        let label = if config["warnAction"] == "ban" {
            "🚷⏱ Длительность блокировки"
        } else {
            "🔇⏱ Длительность ограничения"
        };
        rows.push(vec![edit("warnDuration", label)]);
    }
    rows.push(
        (2..=6)
            .map(|n| {
                cb(
                    "t",
                    &format!("warnLimit.{n}"),
                    &format!("{n}{}", if n == limit { " ✅" } else { "" }),
                )
            })
            .collect(),
    );
    rows.push(vec![go("warnings_more", "⚙️ Дополнительно")]);
    rows.push(vec![go("main", "🔙 Назад")]);
    Some(panel(body, rows))
}

impl App {
    pub(crate) fn warning_page(
        &self,
        group: i64,
        config: &Value,
        page: &str,
        now: i64,
    ) -> Result<Value> {
        let go = |key: &str, label: &str| btn(label, format!("s:{group}:{key}"));
        let limit = num(&config["warnLimit"]);
        if let Some(detail) = page.strip_prefix("warning_user.") {
            let (id, offset) = detail.split_once('.').unwrap_or((detail, "0"));
            let id = id.parse::<i64>().unwrap_or_default();
            ensure!(id != 0 && id != group, "Укажите участника группы.");
            let entries = self.store.warning_list(group, id)?;
            let member = self.store.member(group, id)?;
            ensure!(!member.is_null(), "Пользователь не найден.");
            let person = if id < 0 {
                crate::sender_chats::label(&self.sender_in_list(group, id, now)?)
            } else {
                mention(&member)
            };
            let mut body = format!("<b>❗️ Предупреждения</b>\n{person}\n\n");
            let offset = offset
                .parse::<usize>()
                .unwrap_or_default()
                .min(entries.len().saturating_sub(1));
            let mut rows = Vec::new();
            for entry in entries.iter().skip(offset).take(4) {
                let stamp = |key: &str| timestamp(num(&entry[key]), num(&config["timezone"]));
                let _ = write!(body, "<b>№ {}</b>", num(&entry["seq"]));
                if num(&entry["issued"]) > 0 {
                    let _ = write!(body, " · {}", stamp("issued"));
                }
                if num(&entry["moderator"]) > 0 || entry["moderator"] == id {
                    let who = if entry["moderator"] == id {
                        "автомодерация".into()
                    } else {
                        format!("<code>{}</code>", entry["moderator"])
                    };
                    let _ = write!(body, "\nМодератор — {who}");
                }
                if num(&entry["expires"]) > 0 {
                    let _ = write!(body, "\nДо {}", stamp("expires"));
                }
                let reason = text(&entry["reason"]);
                if !reason.is_empty() {
                    let _ = write!(
                        body,
                        "\n{}",
                        escape(&reason.chars().take(240).collect::<String>())
                    );
                }
                body.push_str("\n\n");
            }
            if entries.is_empty() {
                body.push_str("Активных предупреждений нет.");
            }
            let mut nav = Vec::new();
            if offset > 0 {
                nav.push(go(
                    &format!("warning_user.{id}.{}", offset.saturating_sub(4)),
                    "⬅️",
                ));
            }
            if entries.len() > offset + 4 {
                nav.push(go(&format!("warning_user.{id}.{}", offset + 4), "➡️"));
            }
            if !nav.is_empty() {
                rows.push(nav);
            }
            rows.push(vec![go("warning_list", "🔙 Назад")]);
            return Ok(panel(body, rows));
        }
        let offset = page
            .strip_prefix("warning_list.")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_default();
        let mut members = self.store.list(group)?;
        members.retain(|m| num(&m["warns"]) > 0);
        members.sort_by_key(|m| std::cmp::Reverse(num(&m["warns"])));
        let mut body = format!("<b>❗️ ПРЕДУПРЕЖДЕНИЯ ПОЛЬЗОВАТЕЛЯ (МАКС. {limit})</b>\n\n");
        let mut rows = Vec::new();
        if members.is_empty() {
            body.push_str("В группе нет активных предупреждений.");
        } else {
            body.push_str("Нажмите на участника, чтобы посмотреть причины и сроки предупреждений.");
            let offset = if offset >= members.len() { 0 } else { offset };
            for m in members.iter().skip(offset).take(8) {
                let label = format!(
                    "{} · {}/{}",
                    if num(&m["id"]) < 0 {
                        format!(
                            "📢 {}",
                            text(&self.sender_in_list(group, num(&m["id"]), now)?["title"])
                        )
                    } else {
                        name(m)
                    }
                    .chars()
                    .take(32)
                    .collect::<String>(),
                    m["warns"],
                    limit
                );
                rows.push(vec![go(&format!("warning_user.{}", m["id"]), &label)]);
            }
            let mut nav = Vec::new();
            if offset > 0 {
                nav.push(go(
                    &format!("warning_list.{}", offset.saturating_sub(8)),
                    "⬅️",
                ));
            }
            if members.len() > offset + 8 {
                nav.push(go(&format!("warning_list.{}", offset + 8), "➡️"));
            }
            if !nav.is_empty() {
                rows.push(nav);
            }
            rows.push(vec![btn(
                "☑️ Освободить всех",
                format!("warnall:{group}:ask"),
            )]);
        }
        rows.push(vec![go("warnings", "🔙 Назад")]);
        Ok(panel(body, rows))
    }

    pub(crate) async fn clear_group_warnings(
        &self,
        q: &Value,
        group: i64,
        op: &str,
        now: i64,
    ) -> Result<String> {
        let actor = num(&q["from"]["id"]);
        let m = &q["message"];
        let key = format!(
            "warnall:{group}:{actor}:{}:{}",
            m["chat"]["id"], m["message_id"]
        );
        if op == "ask" {
            let token = format!("{:024x}", rand::random::<u128>() >> 32);
            let through = self.store.warning_snapshot(group, None)?;
            ensure!(through > 0, "Список предупреждений пуст.");
            let body = "Снять все текущие предупреждения в группе? Это действие нельзя отменить. Уже наложенные ограничения останутся в силе.";
            let rows = vec![
                vec![btn(
                    "Снять все предупреждения",
                    format!("warnall:{group}:{token}"),
                )],
                vec![btn("🔙 Назад", format!("s:{group}:warning_list"))],
            ];
            self.store
                .put(&key, &json!({"through":through,"token":token}), now + 60)?;
            self.edit(m, panel(body.into(), rows)).await?;
            return Ok(String::new());
        }
        let saved = self.store.get(&key, now)?;
        ensure!(
            saved["token"] == op && self.store.consume_preview(&key, &saved, now)?,
            "Кнопка устарела. Откройте список заново."
        );
        let count = self
            .store
            .clear_warnings(group, None, num(&saved["through"]))?;
        let config = self.config(group)?;
        let chat = json!({"id":group});
        self.context(&chat, &q["from"], m, &config, "admin", now)
            .log(&format!(
                "Модератор {actor} снял предупреждения в группе · {count}"
            ))
            .await;
        self.edit(m, self.warning_page(group, &config, "warning_list", now)?)
            .await?;
        Ok(format!("Снято предупреждений — {count}"))
    }
}
