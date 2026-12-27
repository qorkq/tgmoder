//! Events and message copies have separate consent. A log failure should
//! never prevent deletion, restore a ban or hold up a guard decision.
use crate::app::{App, Context, num, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Event {
    Manual,
    Automatic,
    Deletion,
    Permissions,
    Admission,
    Join,
    Leave,
    Ticket,
    Settings,
    Evidence,
}
use Event::*;

const EVENTS: &[(Event, &str, &str, &str, bool)] = &[
    (
        Manual,
        "manual",
        "👮 Действия модераторов",
        "👮 Moderator actions",
        true,
    ),
    (
        Automatic,
        "automatic",
        "🤖 Автоматические наказания",
        "🤖 Automatic penalties",
        true,
    ),
    (
        Deletion,
        "deletion",
        "🗑 Удаление сообщений",
        "🗑 Message deletion",
        true,
    ),
    (
        Permissions,
        "permissions",
        "🛡 Роли и разрешения",
        "🛡 Roles and permissions",
        true,
    ),
    (
        Admission,
        "admission",
        "🧠 Капча и заявки",
        "🧠 Captchas and requests",
        true,
    ),
    (Join, "join", "📥 Вступления", "📥 Members joining", false),
    (Leave, "leave", "📤 Выходы", "📤 Members leaving", false),
    (Ticket, "reports", "🆘 Жалобы", "🆘 Reports", false),
    (
        Settings,
        "settings",
        "⚙️ Изменения настроек",
        "⚙️ Settings changes",
        false,
    ),
    (
        Evidence,
        "evidence",
        "📎 Копии нарушений",
        "📎 Copies of violations",
        false,
    ),
];

fn enabled(cfg: &Value, kind: Event) -> bool {
    let Some(&(_, key, _, _, default)) = EVENTS.iter().find(|(k, ..)| *k == kind) else {
        return false;
    };
    cfg["logEvents"][key].as_bool().unwrap_or(default)
}

fn destination(cfg: &Value, group: i64) -> Option<i64> {
    cfg["logChat"].as_i64().filter(|v| *v < 0 && *v != group)
}

fn private_channel(channel: &Value, id: i64) -> bool {
    channel["type"] == "channel"
        && channel["id"] == id
        && channel["username"].is_null()
        && channel["active_usernames"]
            .as_array()
            .is_none_or(Vec::is_empty)
}

fn page(group: i64, cfg: &Value, drop: bool) -> Value {
    let en = cfg["lang"] == "en";
    let tr = |ru: &'static str, eng: &'static str| if en { eng } else { ru };
    let mut body = String::from(tr(
        "🔍 <b>Канал событий</b>\n\nПодключите канал, которым вы владеете. Назначьте бота администратором с правом публиковать сообщения. Для журнала действий лучше выбрать закрытый канал.",
        "🔍 <b>Log channel</b>\n\nConnect a channel you own. Make the bot an administrator with permission to post. A private channel is recommended.",
    ));
    let mut rows = vec![];
    let button = |title: &str, op: &str| json!({"text":title,"callback_data":format!("{op}:{group}:logChat")});
    let back = |title: &str, section: &str| json!({"text":title,"callback_data":format!("s:{group}:{section}")});
    if let Some(dest) = destination(cfg, group) {
        body.push_str(&format!(
            "\n\n{} <code>{dest}</code>",
            tr("Канал", "Channel")
        ));
        let action = |title: &str, key: &str| json!({"text":title,"callback_data":format!("audit:{group}:{dest}.{key}")});
        if drop {
            body.push_str(tr(
                "\n\nОтключить канал? Отправленные записи останутся в нём.",
                "\n\nDisconnect this channel? Previously sent messages will stay there.",
            ));
            rows.push(json!([
                back(tr("Отмена", "Cancel"), "log"),
                action(tr("Отключить", "Disconnect"), "remove")
            ]));
        } else {
            body.push_str(tr("\n\nВыберите события для журнала. Копии сообщений, удалённых фильтрами, по умолчанию выключены. Команды /log и /logdel работают отдельно.",
                "\n\nChoose which events to log. Copies of filtered messages are off by default. /log and /logdel work independently."));
            for &(kind, key, ru, eng, _) in EVENTS {
                let active = enabled(cfg, kind);
                let label = format!("{} {}", tr(ru, eng), if active { "✅" } else { "❌" });
                rows.push(json!([action(
                    &label,
                    &format!("{key}.{}", if active { "off" } else { "on" })
                )]));
            }
            rows.push(json!([
                button(tr("🔄 Сменить канал", "🔄 Change channel"), "e"),
                action(tr("Отключить", "Disconnect"), "ask")
            ]));
        }
    } else {
        rows.push(json!([button(
            tr("➕ Добавить Канал Событий", "➕ Add log channel"),
            "e"
        )]));
    }
    rows.push(json!([back(tr("🔙 Назад", "🔙 Back"), "more")]));
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

pub(crate) fn render(group: i64, cfg: &Value, section: &str) -> Option<Value> {
    (section == "log").then(|| page(group, cfg, false))
}

impl Context<'_> {
    pub(crate) async fn log(&self, body: &str) {
        self.event(Manual, body).await;
    }

    pub(crate) async fn event(&self, kind: Event, body: &str) {
        let Some(dest) =
            destination(self.config, self.group()).filter(|_| enabled(self.config, kind))
        else {
            return;
        };
        let title = text(&self.chat["title"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let header = if title.is_empty() {
            self.group().to_string()
        } else {
            format!("{title} · {}", self.group())
        };
        let body = format!("{header}\n{body}")
            .chars()
            .take(4096)
            .collect::<String>();
        let task=self.api.send(dest,json!({"text":body,"disable_notification":true,"link_preview_options":{"is_disabled":true}}));
        match tokio::time::timeout(Duration::from_secs(3), task).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("Не удалось записать событие: {e}"),
            Err(_) => eprintln!("Время отправки записи в журнал истекло."),
        }
    }

    pub(crate) async fn copy_violation(&self, mid: i64) {
        let Some(dest) =
            destination(self.config, self.group()).filter(|_| enabled(self.config, Evidence))
        else {
            return;
        };
        if mid <= 0
            || self.message["has_protected_content"] == true
            || self.message["chat"]["id"] != self.group()
        {
            return;
        }
        let owner = num(&self.config["logOwner"]);
        if owner <= 0 {
            return;
        }
        let task = async {
            let (channel, admin, founder) = tokio::try_join!(
                self.api.call("getChat", json!({"chat_id":dest})),
                self.api
                    .call("getChatMember", json!({"chat_id":dest,"user_id":owner})),
                self.api.call(
                    "getChatMember",
                    json!({"chat_id":self.group(),"user_id":owner})
                ),
            )?;
            if !private_channel(&channel, dest)
                || [&admin, &founder]
                    .iter()
                    .any(|r| r["user"]["id"] != owner || r["status"] != "creator")
            {
                return Ok(Value::Null);
            }
            self.api
                .call(
                    "copyMessage",
                    json!({"chat_id":dest,"from_chat_id":self.group(),"message_id":mid,
                "disable_notification":true,"protect_content":true}),
                )
                .await
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(2), task).await,
            Ok(Ok(_))
        ) {
            eprintln!("Не удалось сохранить копию нарушения.");
        }
    }
}

impl App {
    pub(crate) async fn audit_callback(
        &self,
        q: &Value,
        chat: &Value,
        operation: &str,
        now: i64,
    ) -> Result<String> {
        let group = num(&chat["id"]);
        let actor = num(&q["from"]["id"]);
        let (target, op) = operation.split_once('.').unwrap_or_default();
        let mut cfg = self.config(group)?;
        let dest = target.parse::<i64>().ok();
        ensure!(
            dest.is_some() && destination(&cfg, group) == dest,
            "Кнопка устарела. Снова откройте канал событий."
        );
        if op == "ask" {
            self.edit(&q["message"], page(group, &cfg, true)).await?;
            return Ok(String::new());
        }
        if op == "remove" {
            cfg["logChat"] = Value::Null;
            cfg["logEvents"] = Value::Null;
            cfg["logOwner"] = Value::Null;
        } else {
            let (field, value) = op.split_once('.').unwrap_or_default();
            let Some(&(kind, _, _, _, _)) = EVENTS.iter().find(|(_, key, _, _, _)| field == *key)
            else {
                bail!("Кнопка устарела.")
            };
            ensure!(matches!(value, "on" | "off"), "Кнопка устарела.");
            if field == "evidence" && value == "on" {
                ensure!(
                    self.role(group, actor).await? == "owner",
                    "Настройка доступна только владельцу группы."
                );
                let channel = self.api.call("getChat", json!({"chat_id":dest})).await?;
                ensure!(
                    private_channel(&channel, num(&cfg["logChat"])),
                    "Укажите закрытый канал для копий сообщений."
                );
                let owner = self
                    .api
                    .call("getChatMember", json!({"chat_id":dest,"user_id":actor}))
                    .await?;
                ensure!(
                    owner["user"]["id"] == actor && owner["status"] == "creator",
                    "Укажите канал, которым вы владеете."
                );
            }
            if field == "evidence" {
                cfg["logOwner"] = if value == "on" {
                    json!(actor)
                } else {
                    Value::Null
                };
            }
            let active = value == "on";
            if active == enabled(&cfg, kind) {
                self.edit(&q["message"], page(group, &cfg, false)).await?;
                return Ok(String::new());
            }
            cfg["logEvents"][field] = json!(active);
        }
        self.store.save(group, &cfg, now)?;
        self.edit(&q["message"], page(group, &cfg, false)).await?;
        Ok(String::new())
    }

    pub(crate) async fn settings_note(
        &self,
        chat: &Value,
        user: &Value,
        cfg: &Value,
        field: &str,
        now: i64,
    ) {
        if enabled(cfg, Settings) && destination(cfg, num(&chat["id"])).is_some() {
            let key = field.split(['.', ':']).next().unwrap_or_default();
            let field = tgmoderator::settings::field_label(key).unwrap_or_else(|| {
                match key {
                    "resp" => "Персональные команды",
                    "roleset" => "Свои роли",
                    "period" => "Настройки наказания",
                    _ if key.starts_with("captcha") => "Капча",
                    _ if key.starts_with("guard") => "Бот-страж",
                    _ if key.starts_with("repeat") => "Повторяющиеся сообщения",
                    _ if key.starts_with("bind_") => "Команды и автоответы",
                    _ => "Модерация группы",
                }
                .to_owned()
            });
            self.context(chat, user, &Value::Null, cfg, "admin", now)
                .event(
                    Settings,
                    &format!(
                        "⚙️ Администратор {} изменил настройку «{field}».",
                        user["id"]
                    ),
                )
                .await;
        }
    }
}
