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
        const PAGE: i64 = 8;
        let public = page.starts_with("warning_public.");
        if public {
            ensure!(
                config["hideUsers"] != true,
                "Откройте список предупреждений в личных сообщениях."
            );
        }
        let mut offset = page
            .split_once('.')
            .and_then(|(_, v)| v.parse::<i64>().ok())
            .filter(|n| (0..=100_000_000).contains(n) && n % PAGE == 0)
            .unwrap_or_default();
        let mut members = self.store.warned_members(group, offset, PAGE)?;
        if members.is_empty() && offset > 0 {
            offset = 0;
            members = self.store.warned_members(group, 0, PAGE)?;
        }
        let mut body = format!(
            "<b>{}ПРЕДУПРЕЖДЕНИЯ ПОЛЬЗОВАТЕЛЯ (МАКС. {limit})</b>",
            if public { "" } else { "❗️ " }
        );
        let mut rows = Vec::new();
        if !public {
            body.push_str(if members.is_empty() {
                "\n\nВ группе нет активных предупреждений."
            } else {
                "\n\nНажмите на участника, чтобы посмотреть причины и сроки предупреждений."
            });
        }
        for m in members.iter().take(PAGE as usize) {
            let uid = num(&m["id"]);
            let title = if uid < 0 {
                format!(
                    "📢 {}",
                    text(&self.sender_in_list(group, uid, now)?["title"])
                )
            } else {
                name(m)
            };
            let label = format!(
                "{} · {}/{}",
                title
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(32)
                    .collect::<String>(),
                m["warns"],
                limit
            );
            rows.push(vec![if public {
                btn(&label, format!("warnview:{group}:user.{uid}"))
            } else {
                go(&format!("warning_user.{uid}"), &label)
            }]);
        }
        let navigate = |index: i64, title: &str| {
            if public {
                btn(title, format!("warnview:{group}:{index}"))
            } else {
                go(&format!("warning_list.{index}"), title)
            }
        };
        let mut nav = Vec::new();
        if offset > 0 {
            nav.push(navigate(offset - PAGE, "⬅️"));
        }
        if members.len() > PAGE as usize {
            nav.push(navigate(offset + PAGE, "➡️"));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        if public || !members.is_empty() {
            let ask = if public { "ask_group" } else { "ask" };
            rows.push(vec![btn(
                "☑️ Освободить всех",
                format!("warnall:{group}:{ask}"),
            )]);
        }
        if !public {
            rows.push(vec![go("warnings", "🔙 Назад")]);
        }
        Ok(panel(body, rows))
    }

    /// The group card lists counts. Reasons and the moderator's identity
    /// must stay in the private conversation with an authorized administrator.
    pub(crate) async fn public_warnings(
        &self,
        q: &Value,
        group: i64,
        key: &str,
        now: i64,
    ) -> Result<String> {
        let m = &q["message"];
        let actor = num(&q["from"]["id"]);
        let cfg = self.config(group)?;
        ensure!(
            m["chat"]["id"] == group && cfg["hideUsers"] != true,
            "Откройте список с помощью /ammoniti."
        );
        if let Some(value) = key.strip_prefix("user.") {
            let uid = value.parse::<i64>().unwrap_or_default();
            ensure!(
                uid != 0 && uid != group && self.store.warning_snapshot(group, Some(uid))? > 0,
                "Список изменился."
            );
            let mut card = self.warning_page(group, &cfg, &format!("warning_user.{uid}"), now)?;
            card["protect_content"] = json!(true);
            self.api
                .send(actor, card)
                .await
                .map_err(|_| anyhow::anyhow!("Откройте личный чат с ботом и нажмите «Старт»."))?;
            return Ok("Отправлено в личные сообщения.".into());
        }
        let offset = key.parse::<i64>().unwrap_or(-1);
        ensure!(
            (0..=100_000_000).contains(&offset) && offset % 8 == 0,
            "Откройте список с помощью /ammoniti."
        );
        let p = self.warning_page(group, &cfg, &format!("warning_public.{offset}"), now)?;
        self.edit(m, p).await?;
        Ok(String::new())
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
        let key = format!("warnall:{group}:{}:{}", m["chat"]["id"], m["message_id"]);
        if matches!(op, "ask" | "ask_group") {
            let public = op == "ask_group";
            ensure!(
                !public || m["chat"]["id"] == group && self.config(group)?["hideUsers"] != true,
                "Откройте список с помощью /ammoniti."
            );
            let token = format!("{:024x}", rand::random::<u128>() >> 32);
            let through = self.store.warning_snapshot(group, None)?;
            ensure!(through > 0, "Список предупреждений пуст.");
            let body = "Снять все текущие предупреждения в группе? Это действие нельзя отменить. Уже наложенные ограничения останутся в силе.";
            let rows = vec![
                vec![btn(
                    "Снять все предупреждения",
                    format!("warnall:{group}:{token}"),
                )],
                vec![btn("🔙 Назад", format!("warnall:{group}:back.{token}"))],
            ];
            let request = json!({"through":through,"token":token,"actor":actor,"public":public});
            self.store.put(&key, &request, now + 60)?;
            if let Err(error) = self.edit(m, panel(body.into(), rows)).await {
                self.store.remove_state(&key, &request)?;
                return Err(error);
            }
            return Ok(String::new());
        }
        let saved = self.store.get(&key, now)?;
        let back = op.strip_prefix("back.");
        ensure!(
            saved["actor"] == actor
                && saved["token"] == back.unwrap_or(op)
                && self.store.consume_preview(&key, &saved, now)?,
            "Кнопка устарела. Откройте список заново."
        );
        let config = self.config(group)?;
        let public = saved["public"] == true;
        if public && config["hideUsers"] == true {
            self.edit(m,json!({"text":"Список теперь доступен только в личных сообщениях. Отправьте /ammoniti."})).await?;
            return Ok("Настройки изменились.".into());
        }
        let index = if public {
            "warning_public.0"
        } else {
            "warning_list"
        };
        if back.is_some() {
            self.edit(m, self.warning_page(group, &config, index, now)?)
                .await?;
            return Ok(String::new());
        }
        let count = self
            .store
            .clear_warnings(group, None, num(&saved["through"]))?;
        let chat = json!({"id":group});
        self.context(&chat, &q["from"], m, &config, "admin", now)
            .log(&format!(
                "Модератор {actor} снял предупреждения в группе · {count}"
            ))
            .await;
        self.edit(
            m,
            self.warning_page(group, &self.config(group)?, index, now)?,
        )
        .await?;
        Ok(format!("Снято предупреждений — {count}"))
    }
}
