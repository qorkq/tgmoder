//! Group topics, channel posts and command permissions.
use super::{Rows, button, screen};
use serde_json::{Value, json};
use std::fmt::Write;

const ACCESS: &[(&str, &str, &str, &str)] = &[
    (
        "staff",
        "accessStaff",
        "all",
        "Кто может помочь с модерацией чата.",
    ),
    (
        "rules",
        "accessRules",
        "admin",
        "Показывает правила группы.",
    ),
    (
        "me",
        "accessMe",
        "private",
        "Показывает участнику его данные, предупреждения и сведения о группе.",
    ),
    (
        "translate",
        "accessTranslate",
        "all",
        "Переводит сообщение, на которое ответили командой.",
    ),
    ("link", "accessLink", "all", "Показывает ссылку группы."),
];
const MODES: &[(&str, &str)] = &[
    ("off", "✖️"),
    ("admin", "👮🏻"),
    ("all", "👥"),
    ("private", "🤖"),
];

fn supports(command: &str, mode: &str) -> bool {
    !matches!(
        (command, mode),
        ("me", "all") | ("translate" | "link", "private")
    )
}

fn permissions(chat: i64, config: &Value, selected: Option<&str>) -> Value {
    let mut body = String::from(
        "<b>Доступ к командам</b>\n\nНажмите на команду, чтобы увидеть её назначение. Значки справа меняют доступ.\n\n✖️ Выключена  ·  👥 Все участники\n🤖 Ответ в личном чате\n👮🏻 Администраторы и модераторы\n",
    );
    let mut rows = Rows::new();
    for &(command, key, initial, description) in ACCESS {
        let saved = config[key].as_str().unwrap_or(initial);
        let mode = MODES
            .iter()
            .find(|(name, _)| *name == saved && supports(command, name))
            .or_else(|| MODES.iter().find(|(name, _)| *name == initial))
            .unwrap();
        let _ = write!(body, "\n{}  /{command}", mode.1);
        let target = if selected == Some(command) {
            let _ = write!(body, "  <i>{description}</i>");
            "command_access".to_owned()
        } else {
            format!("command_access_{command}")
        };
        let mut label = button(&format!("/{command}"), format!("s:{chat}:{target}"));
        label["style"] = "primary".into();
        let mut row = vec![label];
        for &(name, icon) in MODES {
            if !supports(command, name) {
                continue;
            }
            let mut choice = button(icon, format!("t:{chat}:{key}.{name}"));
            if name == mode.0 {
                choice["style"] = "success".into();
            }
            row.push(choice);
        }
        rows.push(row);
    }
    rows.push(vec![button("🔙 Назад", format!("s:{chat}:permissions"))]);
    screen(&body, rows)
}

pub(super) fn render(chat: i64, config: &Value, page: &str) -> Option<Value> {
    let en = config["lang"] == "en";
    if en && !matches!(page, "access" | "permissions" | "channels") {
        return None;
    }
    let go = |label: &str, dest: &str| button(label, format!("s:{chat}:{dest}"));
    let back = |parent: &str| vec![go("🔙 Назад", parent)];
    let set = |label: &str, key: &str| button(label, format!("t:{chat}:{key}"));
    if let Some(command) = page.strip_prefix("command_access_")
        && ACCESS.iter().any(|entry| entry.0 == command)
    {
        return Some(permissions(chat, config, Some(command)));
    }
    let view = match page {
        "topics" => screen(
            "<b>Тема для уведомлений</b>\n\nОткройте нужную тему в группе и отправьте /topic_default. В эту тему я буду отправлять сообщения, которые не являются ответом на команду.",
            vec![
                vec![
                    json!({"text":"💬 Информация","url":"https://telegram.org/blog/topics-in-groups-collectible-usernames/ru"}),
                ],
                back("more"),
            ],
        ),
        "discussion" => {
            let action = match config["discussionAction"].as_str() {
                Some("unpin") => "unpin",
                Some("delete") => "delete",
                _ => "off",
            };
            let status = match action {
                "unpin" => "📌 Откреплять записи",
                "delete" => "🗑 Удалять сообщения",
                _ => "❌ Выкл",
            };
            let option = |label: &str, value: &str| {
                let text = if value == action {
                    format!("{label} ✓")
                } else {
                    label.to_owned()
                };
                vec![set(&text, &format!("discussionAction.{value}"))]
            };
            screen(
                &format!(
                    "<b>Обсуждение публикаций</b>\n\nTelegram пересылает сюда новые записи связанного канала. Можно оставить их в группе, снять закрепление или удалить.\n\nТекущее действие  <b>{status}</b>"
                ),
                vec![
                    option("✖️ Отключить", "off"),
                    option("📌 Откреплять записи", "unpin"),
                    option("🗑 Удалять сообщения", "delete"),
                    vec![go("🪧 Первый комментарий", "comment")],
                    back("more"),
                ],
            )
        }
        "comment" => {
            let status = if config["commentOn"] != true {
                "выключен"
            } else if config["discussionAction"] == "delete" {
                "на паузе"
            } else if !super::comment_ready(config) {
                "нет сообщения"
            } else {
                "включён"
            };
            let hint = if config["discussionAction"] == "delete" {
                "Сейчас бот удаляет публикации в группе. Чтобы оставлять комментарии, вернитесь на шаг назад и отключите удаление."
            } else if !super::comment_ready(config) {
                "Добавьте текст, вложение или кнопки. Например, можно напомнить о правилах обсуждения."
            } else {
                "Перед включением проверьте сообщение в редакторе."
            };
            screen(
                &format!(
                    "<b>Первый комментарий</b> · {status}\n\nЯ отвечу на каждую новую публикацию связанного канала. К альбому оставлю один комментарий.\n\n{hint}"
                ),
                vec![
                    vec![
                        set("✔️ Включить", "commentOn.on"),
                        set("✖️ Отключить", "commentOn.off"),
                    ],
                    vec![go("✏️ Редактировать сообщение", "edit_commentText")],
                    back("discussion"),
                ],
            )
        }
        "log" => {
            let mut body = String::from(
                "<b>Канал событий</b>\n\nЗдесь можно вести журнал действий модераторов и автоматических ограничений. Подключите свой канал и разрешите мне публиковать в нём сообщения. Для копий содержимого нужен закрытый канал.",
            );
            if let Some(id) = config["logChat"].as_i64().filter(|id| *id < 0) {
                let _ = write!(body, "\n\n<b>Канал:</b> <code>{id}</code>");
            }
            screen(
                &body,
                vec![
                    vec![button("➕ Подключить канал", format!("e:{chat}:logChat"))],
                    back("more"),
                ],
            )
        }
        "channels" => {
            let l = super::Lang(en);
            screen(l.pick(
                "<b>Каналы</b>\n\nВыберите, как связать канал с группой. Можно проверять подписку, следить за комментариями или отправлять события модерации в закрытый канал.",
                "<b>Channels</b>\n\nChoose how channels work with this group. Check subscriptions, moderate comments or send moderation events to a private channel.",
            ), vec![
                vec![go(l.pick("📌 Обязательная подписка", "📌 Required subscriptions"), "subscriptions")],
                vec![go(l.pick("💬 Обсуждение публикаций", "💬 Channel discussions"), "discussion")],
                vec![go(l.pick("🎭 Сообщения от имени каналов", "🎭 Posting as a channel"), "hidden")],
                vec![go(l.pick("🔍 Канал событий", "🔍 Log channel"), "log")],
                vec![go(l.pick("‹ Назад", "‹ Back"), "more")],
            ])
        }
        "permissions" if en => screen(
            "🔏 <b>Permissions</b>\n\nChoose who can run commands and change the group settings.",
            vec![
                vec![go("🕹 Command permissions", "command_access")],
                vec![go("👻 Anonymous admins", "anonymous")],
                vec![go("⚙️ Settings access", "access")],
                vec![go("🧰 Group roles", "named")],
                vec![go("🔙 Back", "more")],
            ],
        ),
        "permissions" => screen(
            "<b>Права доступа</b>\n\nРешите, кто может менять настройки, пользоваться командами и работать от имени группы. Для отдельных задач можно создать свою роль.",
            vec![
                vec![go("🗝 Доступ к командам", "command_access")],
                vec![go("👻 Анонимный администратор", "anonymous")],
                vec![go("⚙️ Изменение настроек", "access")],
                vec![go("🧰 Свои роли", "named")],
                back("more"),
            ],
        ),
        "command_access" => permissions(chat, config, None),
        "anonymous" => {
            let toggle = |label: &str, key: &str| {
                let status = if config[key] == true { "✅" } else { "❌" };
                vec![set(&format!("{label} {status}"), key)]
            };
            screen(
                "👻 <b>Анонимный администратор</b>\n\nЕсли у администратора уникальная подпись, бот сверяет его права с Telegram. Если подписи нет или она повторяется, действуют настройки ниже. Их меняют владелец и сооснователи группы. В журнале сохраняется только ID группы.",
                vec![
                    toggle("Блокировка пользователей", "anonBan"),
                    toggle("Закрепление сообщений", "anonPin"),
                    toggle("Удаление сообщений", "anonDelete"),
                    toggle("Назначение ролей бота", "anonPromote"),
                    back("permissions"),
                ],
            )
        }
        "access" => {
            let restricted = config["requireChangeInfo"] != false;
            let choice = |label: &str, value: &str, selected: bool| {
                let caption = if selected {
                    format!("{label} ✅")
                } else {
                    label.to_owned()
                };
                vec![set(&caption, &format!("requireChangeInfo.{value}"))]
            };
            screen(
                if en {
                    "⚙️ <b>Who can change settings?</b>\n\nThe owner and co-founders choose which administrators can manage this group."
                } else {
                    "⚙️ <b>Кто может изменять настройки?</b>\n\nВладелец и сооснователи могут открыть настройки всем администраторам или только тем, кто может менять профиль группы."
                },
                vec![
                    choice(
                        if en {
                            "All administrators"
                        } else {
                            "Все администраторы"
                        },
                        "off",
                        !restricted,
                    ),
                    choice(
                        if en {
                            "Only with permission to change group info"
                        } else {
                            "С изменением профиля группы"
                        },
                        "on",
                        restricted,
                    ),
                    if en {
                        vec![go("🔙 Back", "permissions")]
                    } else {
                        back("permissions")
                    },
                ],
            )
        }
        _ => return None,
    };
    Some(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn keyboard(config: &Value, page: &str) -> Value {
        render(-1001, config, page).unwrap()["reply_markup"]["inline_keyboard"].clone()
    }

    #[test]
    fn command_access_rows_expose_only_supported_modes() {
        let rows = keyboard(&json!({}), "command_access");
        for (i, (key, width, selected)) in [
            ("accessStaff", 5, 3),
            ("accessRules", 5, 2),
            ("accessMe", 4, 3),
            ("accessTranslate", 4, 3),
            ("accessLink", 4, 3),
        ]
        .into_iter()
        .enumerate()
        {
            let row = rows[i].as_array().unwrap();
            assert_eq!(row.len(), width);
            assert_eq!(row[0]["style"], "primary");
            assert_eq!(row[selected]["style"], "success");
            assert_eq!(row.iter().filter(|b| b["style"] == "success").count(), 1);
            for b in &row[1..] {
                assert!(
                    b["callback_data"]
                        .as_str()
                        .unwrap()
                        .starts_with(&format!("t:-1001:{key}."))
                );
            }
        }
        assert_eq!(rows[2][3]["callback_data"], "t:-1001:accessMe.private");
        assert_eq!(rows[5][0]["callback_data"], "s:-1001:permissions");
        let rows = keyboard(&json!({"accessLink":"off"}), "command_access");
        assert_eq!(rows[4][1]["style"], "success");
    }

    #[test]
    fn discussion_and_comment_settings_follow_the_saved_state() {
        let rows = keyboard(&json!({}), "discussion");
        assert_eq!(rows[0][0]["text"], "✖️ Отключить ✓");
        assert_eq!(
            rows[1][0]["callback_data"],
            "t:-1001:discussionAction.unpin"
        );
        assert_eq!(
            rows[2][0]["callback_data"],
            "t:-1001:discussionAction.delete"
        );
        assert_eq!(rows[3][0]["callback_data"], "s:-1001:comment");
        assert_eq!(rows[4][0]["callback_data"], "s:-1001:more");
        let rows = keyboard(&json!({"discussionAction":"delete"}), "discussion");
        assert_eq!(rows[2][0]["text"], "🗑 Удалять сообщения ✓");
        let rows = keyboard(&json!({}), "comment");
        assert_eq!(rows[1][0]["callback_data"], "s:-1001:edit_commentText");
        assert_eq!(rows[2][0]["callback_data"], "s:-1001:discussion");
    }

    #[test]
    fn channel_tools_open_group_settings_without_leaving_the_bot() {
        for lang in ["ru", "en"] {
            let rows = keyboard(&json!({"lang":lang}), "channels");
            for (i, key) in ["subscriptions", "discussion", "hidden", "log", "more"]
                .iter()
                .enumerate()
            {
                assert_eq!(rows[i][0]["callback_data"], format!("s:-1001:{key}"));
                assert!(rows[i][0].get("url").is_none());
            }
        }
    }

    #[test]
    fn access_is_restricted_by_default_and_overrides_are_visible() {
        let rows = keyboard(&json!({}), "access");
        assert_eq!(rows[1][0]["text"], "С изменением профиля группы ✅");
        let rows = keyboard(&json!({"requireChangeInfo":false}), "access");
        assert_eq!(rows[0][0]["text"], "Все администраторы ✅");
        let rows = keyboard(&json!({"anonDelete":true}), "anonymous");
        assert_eq!(rows[0][0]["text"], "Блокировка пользователей ❌");
        assert_eq!(rows[2][0]["text"], "Удаление сообщений ✅");
        assert_eq!(
            keyboard(&json!({"lang":"en"}), "permissions")[2][0]["callback_data"],
            "s:-1001:access"
        );
        assert_eq!(
            keyboard(&json!({"lang":"en"}), "access")[0][0]["callback_data"],
            "t:-1001:requireChangeInfo.off"
        );
        assert_eq!(
            keyboard(&json!({}), "log")[0][0]["callback_data"],
            "e:-1001:logChat"
        );
    }
}
