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

const NEW_GROUP: &[(&str, &str)] = &[
    ("link", "Ссылка на группу"),
    ("translate", "Перевести сообщение в ответе"),
];
const NEW_MANAGEMENT: &[(&str, &str)] = &[
    ("topic_default", "Выбрать тему для уведомлений"),
    ("magic", "Привязать команду к стикеру или GIF"),
    ("unmagic", "Удалить привязку к стикеру или GIF"),
];

fn entries(list: &'static [(&'static str, &'static str)]) -> impl Iterator<Item = Value> {
    list.iter()
        .map(|(command, description)| json!({"command":command,"description":description}))
}

const PRIVATE_SETTINGS: &[(&str, &str)] = &[("settings", "Мои группы")];
const MODERATION: &[(&str, &str)] = &[
    ("warns", "Предупреждения участника"),
    ("unwarn", "Снять предупреждение"),
    ("rmute", "Запретить реакции"),
    ("runmute", "Снять запрет на реакции"),
    ("rdel", "Удалить реакцию с сообщения"),
    ("rdelall", "Удалить последние реакции участника"),
    ("delall", "Начать выбор диапазона сообщений"),
    ("delallgo", "Закончить выбор диапазона"),
    ("multidel", "Удалить последние сообщения"),
    ("free", "Выбрать исключения из проверок"),
    ("unfree", "Убрать исключения"),
    ("infopvt", "Получить карточку участника в личке"),
    ("pvtconfig", "Открыть настройки в личке"),
    ("topic_captcha", "Выбрать тему для капчи"),
    ("reload", "Обновить список администраторов"),
];

/// Upgrade only known complete menu revisions. Leave custom commands intact.
pub async fn initialize(api: &Api) -> Result<()> {
    for (kind, commands) in [
        ("all_private_chats", PRIVATE),
        ("all_group_chats", GROUP),
        ("all_chat_administrators", MANAGEMENT),
    ] {
        let scope = json!({"type":kind});
        let current = api.call("getMyCommands", json!({"scope":scope})).await?;
        let extra = if kind == "all_chat_administrators" {
            GROUP
        } else {
            &[]
        };
        let mut items: Vec<_> = entries(commands).chain(entries(extra)).collect();
        let Some(existing) = current.as_array() else {
            continue;
        };
        let original = *existing == items;
        if kind == "all_chat_administrators" {
            items.extend(entries(NEW_MANAGEMENT));
        }
        if kind != "all_private_chats" {
            items.extend(entries(NEW_GROUP));
        }
        let previous = *existing == items;
        match kind {
            "all_chat_administrators" => items.extend(entries(MODERATION)),
            "all_private_chats" => items.extend(entries(PRIVATE_SETTINGS)),
            _ => {}
        }
        if *existing == items || (!existing.is_empty() && !original && !previous) {
            continue;
        }
        api.call("setMyCommands", json!({"scope":scope, "commands":items}))
            .await?;
    }
    Ok(())
}
