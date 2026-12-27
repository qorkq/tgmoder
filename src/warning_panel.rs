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

fn translator(en: bool) -> impl Fn(&'static str, &'static str) -> &'static str {
    move |ru, eng| if en { eng } else { ru }
}

pub fn render(group: i64, config: &Value, page: &str) -> Option<Value> {
    if !matches!(page, "warnings" | "warnings_more") {
        return None;
    }
    let en = config["lang"] == "en";
    let tr = translator(en);
    let cb = |op: &str, key: &str, label: &str| btn(label, format!("{op}:{group}:{key}"));
    let go = |key: &str, label: &str| cb("s", key, label);
    let edit = |key: &str, label: &str| cb("e", key, label);
    let duration = |field: &str| crate::entry_policy::duration(num(&config[field]), en);
    let back = tr("‹ Назад", "‹ Back");
    if page == "warnings_more" {
        let expiry = duration("autoWarnDuration");
        let default = duration("duration");
        let body = if en {
            format!(
                "<b>How long warnings last</b>\n\nAutomatic warnings · <b>{expiry}</b>\nDefault penalty · <b>{default}</b>\n\nA warning expires on its own schedule. Changing this value only affects new warnings. Each filter can override the default penalty."
            )
        } else {
            format!(
                "<b>Сроки предупреждений и наказаний</b>\n\nАвтоматический варн · <b>{expiry}</b>\nНаказание по умолчанию · <b>{default}</b>\n\nУ каждого варна свой срок. Изменения коснутся только новых предупреждений. Для отдельных фильтров можно задать собственный срок наказания."
            )
        };
        return Some(panel(
            body,
            vec![
                vec![edit(
                    "autoWarnDuration",
                    tr("Срок автоматического варна", "Automatic warning expiry"),
                )],
                vec![edit(
                    "duration",
                    tr("Общий срок наказаний", "Default penalty duration"),
                )],
                vec![edit("warnLimit", tr("Указать свой лимит", "Custom limit"))],
                vec![go("warnings", back)],
            ],
        ));
    }
    let limit = num(&config["warnLimit"]).max(1);
    let action = |key: &str, label: &str| {
        let mut b = cb("t", &format!("warnAction.{key}"), label);
        if config["warnAction"] == key {
            b["style"] = json!("success");
        }
        b
    };
    let mode = text(&config["warnAction"]);
    let title = match mode {
        "mute" => tr("Мут", "Mute"),
        "kick" => tr("Исключение", "Kick"),
        "ban" => tr("Бан", "Ban"),
        _ => tr("Только считать", "Count only"),
    };
    let mut body = if en {
        format!("<b>Warnings</b>\n\nLimit · <b>{limit}</b>\nAt the limit · <b>{title}</b>")
    } else {
        format!(
            "<b>Предупреждения</b>\n\nЛимит · <b>{limit}</b>\nПри достижении лимита · <b>{title}</b>"
        )
    };
    let mut rows = vec![
        vec![go(
            "warning_list",
            tr("Активные предупреждения", "Active warnings"),
        )],
        vec![
            action("off", tr("Только считать", "Count only")),
            action("kick", tr("Исключить", "Kick")),
        ],
        vec![
            action("mute", tr("🔇 Мут", "🔇 Mute")),
            action("ban", tr("🚫 Бан", "🚫 Ban")),
        ],
    ];
    if matches!(mode, "ban" | "mute") {
        let _ = write!(
            body,
            "\n{} · <b>{}</b>",
            tr("Срок", "Duration"),
            duration("warnDuration")
        );
        if mode == "ban" && num(&config["warnDuration"]) == 0 {
            body.push_str(tr("\n\nЕсли лимита достиг канал, его владелец потеряет возможность писать сюда от имени любых своих каналов.","\n\nIf a channel reaches the limit, its owner will lose the ability to post here on behalf of any of their channels."));
        }
        let label = if mode == "ban" {
            tr("Срок бана", "Ban duration")
        } else {
            tr("Срок мута", "Mute duration")
        };
        rows.push(vec![edit("warnDuration", label)]);
    }
    body.push_str(if mode=="off" {
        tr("\n\nВарны продолжают накапливаться. Бот не наказывает за достижение лимита.","\n\nWarnings keep adding up. Reaching the limit does not trigger a penalty.")
    }else{
        tr("\n\nПосле успешного наказания я спишу набранные варны в пределах лимита. Если Telegram отклонит действие, счётчик сохранится.","\n\nAfter a successful penalty I clear one set of warnings up to the limit. If Telegram rejects the action, the count stays the same.")
    });
    body.push_str(tr("\n\nОтветьте на сообщение командой <code>/warn реклама</code>. Проверить счётчик можно через /warns, снять последнее предупреждение — через /unwarn.","\n\nReply with <code>/warn spam</code> to issue a warning. Use /warns to check the count or /unwarn to remove the latest warning."));
    rows.push(
        (2..=6)
            .map(|n| {
                let mut b = cb("t", &format!("warnLimit.{n}"), &n.to_string());
                if n == limit {
                    b["style"] = json!("success");
                }
                b
            })
            .collect(),
    );
    rows.push(vec![go(
        "warnings_more",
        tr("Другой лимит и сроки", "More limits and durations"),
    )]);
    rows.push(vec![go("main", back)]);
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
        let tr = translator(config["lang"] == "en");
        if let Some(detail) = page.strip_prefix("warning_user.") {
            let (id, offset) = detail.split_once('.').unwrap_or((detail, "0"));
            let id = id.parse::<i64>().unwrap_or_default();
            ensure!(id != 0 && id != group, "Укажите участника группы.");
            let member = self.store.member(group, id)?;
            ensure!(!member.is_null(), "Пользователь не найден.");
            let mut offset = offset
                .parse::<i64>()
                .ok()
                .filter(|v| (0..=100_000_000).contains(v) && v % 4 == 0)
                .unwrap_or_default();
            let mut entries = self.store.warning_page(group, id, offset, 5)?;
            if entries.is_empty() && offset > 0 {
                offset = 0;
                entries = self.store.warning_page(group, id, 0, 5)?;
            }
            let person = if id < 0 {
                crate::sender_chats::label(&self.sender_in_list(group, id, now)?)
            } else {
                mention(&member)
            };
            let mut body = format!(
                "<b>{}</b> · {}/{limit}\n{person}\n\n",
                tr("Предупреждения", "Warnings"),
                num(&member["warns"])
            );
            let mut rows = Vec::new();
            let mut removals = Vec::new();
            for entry in entries.iter().take(4) {
                let seq = num(&entry["seq"]);
                removals.push(btn(
                    &format!("{} № {seq}", tr("Снять", "Remove")),
                    format!("warnone:{group}:ask.{seq}"),
                ));
                let stamp = |key: &str| timestamp(num(&entry[key]), config);
                let _ = write!(body, "<b>№ {}</b>", num(&entry["seq"]));
                if num(&entry["issued"]) > 0 {
                    let _ = write!(body, " · {}", stamp("issued"));
                }
                if num(&entry["moderator"]) > 0 || entry["moderator"] == id {
                    let who = if entry["moderator"] == id {
                        tr("автомодерация", "automatic").into()
                    } else {
                        format!("<code>{}</code>", entry["moderator"])
                    };
                    let _ = write!(body, "\n{} · {who}", tr("Модератор", "Moderator"));
                }
                if num(&entry["expires"]) > 0 {
                    let _ = write!(body, "\n{} {}", tr("До", "Until"), stamp("expires"));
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
                body.push_str(tr("Активных предупреждений нет.", "No active warnings."));
            }
            rows.extend(removals.chunks(2).map(|pair| pair.to_vec()));
            let mut nav = Vec::new();
            if offset > 0 {
                nav.push(go(
                    &format!("warning_user.{id}.{}", (offset - 4).max(0)),
                    "⬅️",
                ));
            }
            if entries.len() > 4 {
                nav.push(go(&format!("warning_user.{id}.{}", offset + 4), "➡️"));
            }
            if !nav.is_empty() {
                rows.push(nav);
            }
            rows.push(vec![go("warning_list", tr("‹ К списку", "‹ All warnings"))]);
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
            "<b>{}</b>\n{} — {limit}.",
            tr("Предупреждения в группе", "Group warnings"),
            tr("Лимит на участника", "Limit per member")
        );
        let mut rows = Vec::new();
        body.push_str(if members.is_empty() {
            tr(
                "\n\nАктивных предупреждений нет.",
                "\n\nNo active warnings.",
            )
        } else if public {
            tr(
                "\n\nМодераторы могут открыть причины и сроки в личном чате со мной.",
                "\n\nModerators can view details and expiry dates in private.",
            )
        } else {
            tr(
                "\n\nВыберите участника, чтобы посмотреть причины и сроки.",
                "\n\nChoose a member to view reasons and expiry dates.",
            )
        });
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
                tr("Снять все предупреждения", "Clear all warnings"),
                format!("warnall:{group}:{ask}"),
            )]);
        }
        if !public {
            rows.push(vec![go("warnings", tr("‹ Назад", "‹ Back"))]);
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

    /// The confirmation identifies one immutable warning. A newer warning
    /// must never become the target if the selected entry has expired.
    pub(crate) async fn remove_selected_warning(
        &self,
        q: &Value,
        group: i64,
        op: &str,
        now: i64,
    ) -> Result<String> {
        let actor = num(&q["from"]["id"]);
        let m = &q["message"];
        let mid = num(&m["message_id"]);
        ensure!(
            mid > 0 && m["chat"]["id"] == actor && m["chat"]["type"] == "private",
            "Снятие отдельного варна доступно в личном чате."
        );
        let config = self.config(group)?;
        let tr = translator(config["lang"] == "en");
        let stale = tr(
            "Этот варн уже снят или срок подтверждения истёк. Откройте список заново.",
            "This warning was removed or the confirmation expired. Open the list again.",
        );
        let key = format!("warn-one:{group}:{actor}:{mid}");
        if let Some(value) = op.strip_prefix("ask.") {
            let seq = value.parse::<i64>().unwrap_or_default();
            let uid = self
                .store
                .warning_target(group, seq, now)?
                .ok_or_else(|| anyhow::anyhow!("{stale}"))?;
            let token = format!("{:024x}", rand::random::<u128>() >> 32);
            let request = json!({"seq":seq,"actor":actor,"target":uid,"token":token});
            let body = format!(
                "<b>{} № {seq}?</b>\n\nID · <code>{uid}</code>\n{}",
                tr("Снять предупреждение", "Remove warning"),
                tr(
                    "Остальные варны и действующие ограничения сохранятся.",
                    "Other warnings and active restrictions will stay in place."
                )
            );
            let rows = vec![
                vec![btn(
                    tr("Снять этот варн", "Remove warning"),
                    format!("warnone:{group}:yes.{token}"),
                )],
                vec![btn(
                    tr("‹ Назад", "‹ Back"),
                    format!("warnone:{group}:back.{token}"),
                )],
            ];
            self.store.put(&key, &request, now + 60)?;
            if let Err(e) = self.edit(m, panel(body, rows)).await {
                self.store.remove_state(&key, &request)?;
                return Err(e);
            }
            return Ok(String::new());
        }
        let (action, token) = op.split_once('.').unwrap_or_default();
        let saved = self.store.get(&key, now)?;
        ensure!(
            matches!(action, "back" | "yes")
                && saved["actor"] == actor
                && saved["token"] == token
                && self.store.consume_preview(&key, &saved, now)?,
            "{stale}"
        );
        let uid = num(&saved["target"]);
        let seq = num(&saved["seq"]);
        if action == "yes" {
            ensure!(
                self.store.warning_target(group, seq, now)? == Some(uid)
                    && self.store.cancel_warning(group, uid, seq)?,
                "{stale}"
            );
            let chat = json!({"id":group});
            self.context(&chat, &q["from"], m, &config, "admin", now)
                .log(&format!(
                    "Модератор {actor} снял предупреждение № {seq} у {uid}"
                ))
                .await;
        }
        self.edit(
            m,
            self.warning_page(group, &config, &format!("warning_user.{uid}"), now)?,
        )
        .await?;
        Ok(if action == "yes" {
            tr("Предупреждение снято.", "Warning removed.").into()
        } else {
            String::new()
        })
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
        let config = self.config(group)?;
        let tr = translator(config["lang"] == "en");
        let key = format!("warnall:{group}:{}:{}", m["chat"]["id"], m["message_id"]);
        if matches!(op, "ask" | "ask_group") {
            let public = op == "ask_group";
            ensure!(
                if public {
                    m["chat"]["id"] == group && config["hideUsers"] != true
                } else {
                    m["chat"]["id"] == actor
                        || m["chat"]["id"] == group && config["hideUsers"] != true
                },
                "Откройте список с помощью /ammoniti."
            );
            let token = format!("{:024x}", rand::random::<u128>() >> 32);
            let through = self.store.warning_snapshot(group, None)?;
            ensure!(
                through > 0,
                "{}",
                tr(
                    "Список предупреждений пуст.",
                    "There are no warnings to clear."
                )
            );
            let body = tr(
                "Снять все текущие предупреждения в группе? Это действие нельзя отменить. Уже наложенные ограничения останутся в силе.",
                "Clear all current warnings in this group? This cannot be undone. Active restrictions stay in place.",
            );
            let rows = vec![
                vec![btn(
                    tr("Да, снять предупреждения", "Yes, clear warnings"),
                    format!("warnall:{group}:{token}"),
                )],
                vec![btn(
                    tr("🔙 Назад", "‹ Back"),
                    format!("warnall:{group}:back.{token}"),
                )],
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
        let public = saved["public"] == true;
        if m["chat"]["id"] == group && config["hideUsers"] == true {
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
        Ok(format!(
            "{} — {count}",
            tr("Снято предупреждений", "Warnings cleared")
        ))
    }
}
