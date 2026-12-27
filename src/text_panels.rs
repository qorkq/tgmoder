//! Russian menus for group messages. Settings callbacks always carry the
//! original group ID, even when the administrator opens them in a private chat.
use super::{button, escape, screen};
use serde_json::Value;

fn message_editor(chat: i64, config: &Value, key: &str) -> Option<Value> {
    let repeat_parent = key
        .strip_prefix("repeatText")
        .and_then(|suffix| {
            if suffix.is_empty() {
                Some(1)
            } else {
                suffix
                    .parse::<u8>()
                    .ok()
                    .filter(|n| *n > 1 && suffix == n.to_string())
            }
        })
        .filter(|n| (1..=50).contains(n))
        .map(|n| format!("repeat_{n}"));
    let (title, parent) = match key {
        "rules" => ("📜 Правила", "rules"),
        "welcome" => ("💬 Приветствие", "welcome"),
        "goodbye" => ("👋🏻 Прощание", "goodbye"),
        _ if repeat_parent.is_some() => ("🗓 Публикации по расписанию", repeat_parent.as_deref()?),
        "commentText" => ("🪧 Первый комментарий", "comment"),
        _ => return None,
    };
    let mark = |set| if set { "✅" } else { "❌" };
    let text = mark(config[key].as_str().is_some_and(|s| !s.trim().is_empty()));
    let text = if config["formatting"][key]["article"].is_object() {
        "📰 Статья Telegram"
    } else {
        text
    };
    let media = mark(config["attachments"][key].is_object());
    let buttons = mark(
        config["buttons"][key]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()),
    );
    let body = format!(
        "<b>{title}</b>\n\nТекст  {text}\nВложение  {media}\nКнопки  {buttons}\n\nСоберите сообщение из нужных частей и проверьте его целиком. Чтобы ограничить сохранение и пересылку, добавьте в текст <code>&lt;protected&gt;</code>."
    );
    let preview = |label: &str, part: &str| button(label, format!("v:{chat}:{key}.{part}"));
    let row = |label: &str, op: &str, part: &str| {
        vec![
            button(label, format!("{op}:{chat}:{key}")),
            preview("👀 Просмотр", part),
        ]
    };
    let mut rows = vec![
        row("📄 Текст", "e", "text"),
        row("📎 Вложение", "m", "media"),
        row("🔗 Кнопки", "b", "buttons"),
        vec![preview("Посмотреть сообщение целиком", "all")],
    ];
    if key == "welcome" {
        rows.push(vec![button(
            "🗂 Выбрать тему",
            format!("s:{chat}:welcome_topic"),
        )]);
    }
    rows.push(vec![button("🔙 Назад", format!("s:{chat}:{parent}"))]);
    Some(screen(&body, rows))
}

pub(super) fn render(chat: i64, config: &Value, page: &str) -> Option<Value> {
    if config["lang"] == "en" && !page.starts_with("edit_repeatText") {
        return None;
    }
    if let Some(key) = page.strip_prefix("edit_") {
        return message_editor(chat, config, key);
    }
    let go = |label: &str, page: &str| button(label, format!("s:{chat}:{page}"));
    let back = |parent: &str| vec![go("🔙 Назад", parent)];
    let edit = |label: &str, key: &str| button(label, format!("e:{chat}:{key}"));
    let rights = || vec![go("🗝 Доступ к командам", "command_access")];
    let set = |label: &str, key: &str| button(label, format!("t:{chat}:{key}"));
    let toggle = |label: &str, key: &str| {
        let state = if config[key] == true {
            "✔️"
        } else {
            "✖️"
        };
        set(&format!("{label} {state}"), key)
    };
    let view = match page {
        "rules" => screen(
            "<b>Правила чата</b>\n\nЭто сообщение я покажу по команде /rules. Можно добавить иллюстрацию и кнопки со ссылками.\n\nВ разделе «Доступ к командам» выберите, кто может запросить правила и куда придёт ответ.",
            vec![
                vec![go("✏️ Редактировать сообщение", "edit_rules")],
                rights(),
                back("main"),
            ],
        ),
        "welcome_topic" => {
            let selected = match config["welcomeTopic"].as_i64() {
                Some(0) => "Общий чат".into(),
                Some(n) => format!("Тема №{n}"),
                None => "По общей настройке группы".into(),
            };
            screen(
                &format!(
                    "🗂 <b>Тема приветствий</b>\n\nСейчас выбрано — {selected}.\n\nОтправьте /topic_welcome в нужной теме. Для общего чата используйте <code>/topic_welcome general</code>, для сброса — <code>/topic_welcome reset</code>."
                ),
                vec![back("edit_welcome")],
            )
        }
        "welcome" | "goodbye" => {
            let enabled = format!("{page}On");
            let status = if config[&enabled] == true {
                "включено"
            } else {
                "выключено"
            };
            let (body, mode) = if page == "welcome" {
                let mode = if config["welcomeOnce"] == true {
                    "только при первом входе"
                } else {
                    "при каждом входе"
                };
                (
                    format!(
                        "<b>Приветствие</b> · {status}\n\nКогда приветствие включено, я отправляю его {mode}. Расскажите, с чего начать, или добавьте кнопку с правилами.\n\nДля входа по заявке место отправки выбирается в разделах «Заявки на вход» и «Бот-страж»."
                    ),
                    vec![
                        set("При каждом входе", "welcomeOnce.off"),
                        set("Только в первый раз", "welcomeOnce.on"),
                    ],
                )
            } else {
                (
                    format!(
                        "<b>Прощание</b> · {status}\n\nКогда участник выйдет из группы, я отправлю это сообщение в чат. Если включить личную отправку, его увидит только сам участник, который уже открыл диалог со мной."
                    ),
                    vec![toggle("💌 Отправлять в личный чат", "goodbyePrivate")],
                )
            };
            screen(
                &body,
                vec![
                    vec![
                        set("✖️ Отключить", &format!("{enabled}.off")),
                        set("✔️ Включить", &format!("{enabled}.on")),
                    ],
                    vec![go("✏️ Редактировать сообщение", &format!("edit_{page}"))],
                    mode,
                    vec![toggle(
                        "♻️ Удалять предыдущее сообщение бота",
                        &format!("{page}Clean"),
                    )],
                    back("main"),
                ],
            )
        }
        "link" => {
            let link = config["link"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Своя ссылка не задана.");
            let body = format!(
                "<b>Ссылка для участников</b>\n\nЭту ссылку получают участники по команде /link. Администратор с правом приглашать людей может создать отдельное приглашение с лимитом или сроком действия.\n\n{}",
                escape(link)
            );
            screen(
                &body,
                vec![vec![edit("✏️ Изменить ссылку", "link")], back("main")],
            )
        }
        "repeat" => {
            let minutes = config["repeatMinutes"].as_i64().unwrap_or(60);
            screen(
                "🕑 <b>Публикации по расписанию</b>\nБот будет публиковать сообщение через заданный интервал. Очистите текст, чтобы остановить публикации.",
                vec![
                    vec![go("✏️ Редактировать сообщение", "edit_repeatText")],
                    vec![edit(
                        &format!("🕑 Интервал · {minutes} мин."),
                        "repeatMinutes",
                    )],
                    back("more"),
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
    use serde_json::json;

    #[test]
    fn rules_open_the_editor_for_the_original_chat() {
        let config = json!({"rules":"<script> & привет"});
        let page = render(-123, &config, "rules").unwrap();
        let rows = &page["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][0]["callback_data"], "s:-123:edit_rules");
        assert_eq!(rows[1][0]["callback_data"], "s:-123:command_access");
        assert_eq!(rows[2][0]["callback_data"], "s:-123:main");
        let editor = render(-123, &config, "edit_rules").unwrap();
        assert!(!editor["text"].as_str().unwrap().contains("<script>"));
        assert!(render(-123, &json!({"lang":"en"}), "rules").is_none());
        assert!(render(-123, &config, "other").is_none());
    }

    #[test]
    fn greetings_offer_explicit_state_and_separate_delivery_options() {
        for key in ["welcome", "goodbye"] {
            let view = render(-123, &json!({}), key).unwrap();
            let rows = &view["reply_markup"]["inline_keyboard"];
            assert!(view["text"].as_str().unwrap().contains("выключено"));
            assert_eq!(rows[0][0]["callback_data"], format!("t:-123:{key}On.off"));
            assert_eq!(rows[0][1]["callback_data"], format!("t:-123:{key}On.on"));
            assert_eq!(rows[1][0]["callback_data"], format!("s:-123:edit_{key}"));
            if key == "welcome" {
                assert_eq!(rows[2][0]["callback_data"], "t:-123:welcomeOnce.off");
                assert_eq!(rows[2][1]["callback_data"], "t:-123:welcomeOnce.on");
            } else {
                assert_eq!(rows[2][0]["callback_data"], "t:-123:goodbyePrivate");
            }
            assert_eq!(rows[3][0]["callback_data"], format!("t:-123:{key}Clean"));
            assert_eq!(rows[4][0]["callback_data"], "s:-123:main");
        }
        let view = render(
            -123,
            &json!({"welcomeOn":true,"welcomeOnce":true,"welcomeClean":true}),
            "welcome",
        )
        .unwrap();
        let text = view["text"].as_str().unwrap();
        assert!(text.contains("включено") && text.contains("только при первом"));
        assert_eq!(
            view["reply_markup"]["inline_keyboard"][3][0]["text"],
            "♻️ Удалять предыдущее сообщение бота ✔️"
        );
        let view = render(-123, &json!({}), "link").unwrap();
        assert!(
            view["text"]
                .as_str()
                .unwrap()
                .ends_with("Своя ссылка не задана.")
        );
        assert_eq!(
            view["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
            "e:-123:link"
        );
        assert_eq!(
            view["reply_markup"]["inline_keyboard"][1][0]["callback_data"],
            "s:-123:main"
        );
    }

    #[test]
    fn message_parts_have_scoped_previews_and_status() {
        let empty = render(-123, &json!({}), "edit_rules").unwrap();
        assert_eq!(empty["text"].as_str().unwrap().matches('❌').count(), 3);
        for key in ["rules", "welcome", "goodbye", "repeatText", "commentText"] {
            let config = json!({
                (key): "Текст",
                "attachments": {(key): {"type":"photo", "file_id":"internal"}},
                "buttons": {(key): [[{"text":"Site", "url":"https://example.org"}]]}
            });
            let page = format!("edit_{key}");
            let editor = render(-123, &config, &page).unwrap();
            assert_eq!(editor["text"].as_str().unwrap().matches('✅').count(), 3);
            assert!(!editor.to_string().contains("internal"));
            let rows = editor["reply_markup"]["inline_keyboard"]
                .as_array()
                .unwrap();
            assert_eq!(rows.len(), if key == "welcome" { 6 } else { 5 });
            if key == "welcome" {
                assert_eq!(rows[4][0]["callback_data"], "s:-123:welcome_topic");
            }
            for (i, (op, part)) in [("e", "text"), ("m", "media"), ("b", "buttons")]
                .iter()
                .enumerate()
            {
                assert_eq!(rows[i][0]["callback_data"], format!("{op}:-123:{key}"));
                assert_eq!(rows[i][1]["callback_data"], format!("v:-123:{key}.{part}"));
            }
            assert_eq!(rows[3][0]["callback_data"], format!("v:-123:{key}.all"));
            let parent = match key {
                "repeatText" => "repeat_1",
                "commentText" => "comment",
                _ => key,
            };
            assert_eq!(
                rows.last().unwrap()[0]["callback_data"],
                format!("s:-123:{parent}")
            );
        }
        assert!(render(-123, &json!({}), "edit_unknown").is_none());
    }
}
