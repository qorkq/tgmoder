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

const PRIVATE_TOOLS: &[(&str, &str)] = &[
    ("multisend", "Опубликовать сообщение в нескольких группах"),
    ("lang", "Язык личного меню"),
    ("support", "Помощь с настройкой и сообщения об ошибках"),
    ("cancel", "Отменить ввод"),
];
const GROUP_TOOLS: &[(&str, &str)] = &[
    ("geturl", "Ссылка на сообщение в ответе"),
    ("pinned", "Последнее закреплённое сообщение"),
    ("support", "Помощь с ботом"),
    ("cancel", "Отменить ввод"),
];
const ADMIN_TOOLS: &[(&str, &str)] = &[
    ("delwarn", "Удалить сообщение и выдать предупреждение"),
    ("delmute", "Удалить сообщение и ограничить автора"),
    ("delban", "Удалить сообщение и заблокировать автора"),
    ("delkick", "Удалить сообщение и исключить автора"),
    ("mutelist", "Список ограниченных участников"),
    ("banlist", "Список заблокированных участников"),
    ("ammoniti", "Участники с предупреждениями"),
    ("role", "Назначить роль участнику"),
    ("unrole", "Снять выбранную роль"),
    ("listroles", "Участники с особыми ролями"),
    ("mod", "Назначить модератора"),
    ("unmod", "Снять роль модератора"),
    ("send", "Отправить сообщение от имени бота"),
    ("admin", "Назначить администратора Telegram"),
    ("unadmin", "Снять права администратора Telegram"),
    ("silence", "Включить режим тишины"),
    ("unsilence", "Выключить режим тишины"),
    ("protection", "Включить усиленную проверку новичков"),
    ("unprotection", "Завершить усиленную проверку"),
    ("block", "Заблокировать стикер, набор или GIF"),
    ("unblock", "Снять блокировку стикера, набора или GIF"),
    ("antiflood", "Настроить защиту от флуда"),
    ("badd", "Добавить запрещённые слова"),
    ("bdel", "Удалить слова из первого списка"),
    ("b2add", "Добавить слова во второй список"),
    ("b2del", "Удалить слова из второго списка"),
    ("personal", "Создать персональную команду"),
    ("unpersonal", "Удалить персональную команду"),
    ("alias", "Добавить другое имя команды"),
    ("unalias", "Удалить другое имя команды"),
    ("reply", "Настроить ответ на фразу"),
    ("unreply", "Удалить ответ на фразу"),
    ("commands", "Показать персональные команды"),
    ("pin", "Закрепить сообщение"),
    ("npin", "Закрепить с уведомлением"),
    ("spin", "Закрепить без уведомления"),
    ("unpin", "Открепить сообщение"),
    ("unpinall", "Снять все закрепления в группе или теме"),
    ("repin", "Повторно закрепить с уведомлением"),
    ("editpin", "Изменить закреплённое сообщение бота"),
    ("delpin", "Удалить закреплённое сообщение"),
    ("log", "Скопировать сообщение в журнал"),
    ("logdel", "Сохранить в журнале и удалить из группы"),
    ("intervention", "Позвать команду группы"),
    ("mmute", "Ограничить нескольких участников"),
    ("mban", "Заблокировать нескольких участников"),
    ("mkick", "Исключить нескольких участников"),
    ("munmute", "Снять ограничения с нескольких участников"),
    ("munban", "Разблокировать нескольких участников"),
    ("inactives", "Найти неактивных участников"),
    ("top10", "Самые активные участники"),
    ("graphic", "График численности группы"),
    ("chatid", "Узнать ID группы и темы"),
    (
        "whosettings",
        "Выбрать администраторов с доступом к настройкам",
    ),
    ("backup", "Получить копию настроек в личке"),
    ("restore", "Восстановить настройки из копии"),
    ("lang", "Язык группы"),
    ("game", "Сыграть вдвоём"),
    ("dice", "Бросить один или несколько кубиков"),
    ("lotteria", "Выбрать случайного участника"),
];

// Older releases advertised /warnlist as the group list instead of the
// individual card. Accept the old spelling only in an otherwise exact match.
fn matches_tools(current: &[Value], expected: &[Value]) -> bool {
    current.len() == expected.len()
        && current.iter().zip(expected).all(|(item, next)| {
            if item == next {
                return true;
            }
            if next["command"] != "ammoniti" {
                return false;
            }
            let mut old = next.clone();
            old["command"] = json!("warnlist");
            item == &old
        })
}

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
        let prior = *existing == items;
        if kind == "all_private_chats" {
            items.extend(entries(PRIVATE_TOOLS));
        } else {
            items.extend(entries(GROUP_TOOLS));
            if kind == "all_chat_administrators" {
                items.extend(entries(ADMIN_TOOLS));
            }
        }
        let previous_tools = matches_tools(existing, &items);
        if kind != "all_group_chats" {
            items.push(json!({"command":"blacklist","description":"Общие чёрные списки"}));
        }
        let with_lists = matches_tools(existing, &items);
        if kind == "all_private_chats" {
            items.push(json!({"command":"status","description":"Проверить права бота в группе"}));
            items.push(json!({"command":"ownedgroups","description":"Группы, которыми я владею"}));
        }
        if *existing == items
            || (!existing.is_empty()
                && !original
                && !previous
                && !prior
                && !previous_tools
                && !with_lists
                && !matches_tools(existing, &items))
        {
            continue;
        }
        api.call("setMyCommands", json!({"scope":scope, "commands":items}))
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::RefCell,
        collections::{BTreeMap, BTreeSet},
        rc::Rc,
    };
    use tgmoderator::commands;

    #[tokio::test]
    async fn menus_upgrade_once_and_only_offer_valid_commands() -> Result<()> {
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        let original: Vec<_> = entries(MANAGEMENT)
            .chain(entries(GROUP))
            .chain(entries(NEW_MANAGEMENT))
            .chain(entries(NEW_GROUP))
            .chain(entries(MODERATION))
            .collect();
        let scopes = Rc::new(RefCell::new(BTreeMap::from([(
            "all_chat_administrators".to_owned(),
            json!(original),
        )])));
        let logged = scopes.clone();
        let count = Rc::new(std::cell::Cell::new(0));
        let writes = count.clone();
        api.mock = Some(Box::new(move |method, body| {
            let scope = body["scope"]["type"].as_str().unwrap();
            match method {
                "getMyCommands" => Ok(logged
                    .borrow()
                    .get(scope)
                    .cloned()
                    .unwrap_or_else(|| json!([]))),
                "setMyCommands" => {
                    logged
                        .borrow_mut()
                        .insert(scope.into(), body["commands"].clone());
                    writes.set(writes.get() + 1);
                    Ok(json!(true))
                }
                _ => unreachable!(),
            }
        }));
        initialize(&api).await?;
        initialize(&api).await?;
        assert_eq!(count.get(), 3);
        let private = "all_private_chats";
        let latest_private = scopes.borrow()[private].clone();
        let mut previous_private = latest_private.clone();
        let old = previous_private.as_array_mut().unwrap();
        assert_eq!(old.pop().unwrap()["command"], "ownedgroups");
        assert_eq!(old.pop().unwrap()["command"], "status");
        scopes.borrow_mut().insert(private.into(), previous_private);
        initialize(&api).await?;
        assert_eq!(scopes.borrow()[private], latest_private);
        assert_eq!(count.get(), 4);
        let scope = "all_chat_administrators";
        let latest = scopes.borrow()[scope].clone();
        let mut previous = latest.clone();
        previous
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|cmd| cmd["command"] == "ammoniti")
            .unwrap()["command"] = json!("warnlist");
        scopes.borrow_mut().insert(scope.into(), previous.clone());
        initialize(&api).await?;
        assert_eq!(scopes.borrow()[scope], latest);
        assert_eq!(count.get(), 5);
        previous[0]["description"] = json!("Мой вариант");
        scopes.borrow_mut().insert(scope.into(), previous.clone());
        initialize(&api).await?;
        assert_eq!(scopes.borrow()[scope], previous);
        assert_eq!(count.get(), 5);
        scopes.borrow_mut().insert(scope.into(), latest);
        for (scope, menu) in scopes.borrow().iter() {
            let list = menu.as_array().unwrap();
            assert!(
                (1..=100).contains(&list.len()),
                "{scope} has {} entries",
                list.len()
            );
            let mut seen = BTreeSet::new();
            for entry in list {
                let cmd = entry["command"].as_str().unwrap();
                assert!(seen.insert(cmd), "Duplicate /{cmd}");
                assert!(
                    (1..=32).contains(&cmd.len())
                        && cmd
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                );
                assert!(
                    (1..=256).contains(&entry["description"].as_str().unwrap().chars().count())
                );
                let role = if scope == "all_group_chats" {
                    "user"
                } else {
                    "owner"
                };
                assert_eq!(
                    commands::allowed(&json!({"role":role,"name":commands::canonical(cmd)})),
                    true,
                    "{cmd}"
                );
            }
            assert!(seen.contains("support"));
            if scope == "all_chat_administrators" {
                assert!(seen.is_superset(&BTreeSet::from([
                    "link",
                    "role",
                    "unrole",
                    "graphic",
                    "protection",
                    "backup",
                    "ammoniti"
                ])));
            } else {
                assert!(!seen.contains("ban"));
            }
        }
        Ok(())
    }
}
