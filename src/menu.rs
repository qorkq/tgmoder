use crate::api::Api;
use anyhow::Result;
use serde_json::{Value, json};

const PRIVATE: &[(&str, &str)] = &[
    ("start", "Открыть главное меню"),
    ("help", "Команды и примеры"),
];
const GROUP: &[(&str, &str)] = &[
    ("help", "Команды и примеры"),
    ("rules", "Правила группы"),
    ("staff", "Администраторы и модераторы"),
    ("me", "Мой профиль в группе"),
    ("report", "Пожаловаться на сообщение"),
];
const MANAGEMENT: &[(&str, &str)] = &[
    ("settings", "Настройки группы"),
    ("warn", "Выдать предупреждение"),
    ("mute", "Ограничить отправку сообщений"),
    ("unmute", "Снять ограничения"),
    ("ban", "Заблокировать участника"),
    ("unban", "Снять блокировку"),
    ("kick", "Исключить участника"),
    ("del", "Удалить сообщение"),
    ("info", "Сведения об участнике"),
    ("trend", "Статистика группы"),
];

/// Leave custom command menus configured by the bot owner intact.
pub async fn initialize(api: &Api) -> Result<()> {
    for (kind, commands) in [
        ("all_private_chats", PRIVATE),
        ("all_group_chats", GROUP),
        ("all_chat_administrators", MANAGEMENT),
    ] {
        let scope = json!({"type":kind});
        let current = api.call("getMyCommands", json!({"scope":scope})).await?;
        if current.as_array().is_none_or(|a| !a.is_empty()) {
            continue;
        }
        let extra = if kind == "all_chat_administrators" {
            GROUP
        } else {
            &[]
        };
        let items: Vec<Value> = commands
            .iter()
            .chain(extra)
            .map(|(command, description)| json!({"command":command,"description":description}))
            .collect();
        api.call("setMyCommands", json!({"scope":scope, "commands":items}))
            .await?;
    }
    Ok(())
}
