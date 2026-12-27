//! Group-local commands, phrase replies, aliases and media shortcuts.
//! Expansions always return to the ordinary command parser and permission check.
#[path = "response_chain.rs"]
mod response_chain;
pub use response_chain::{chain, trigger};
#[path = "response_options.rs"]
pub mod responses;
use crate::commands;
use serde_json::{Value, json};
use std::fmt::Write;

const CATEGORIES: [(&str, &str, &str); 3] = [
    ("custom", "⌨️", "Свои команды"),
    ("replies", "💬", "Автоответы"),
    ("aliases", "↪️", "Псевдонимы"),
];
const LIMIT: usize = 50;
const PAGE: usize = 8;
const BAD_FORM: &str = "Форма устарела. Откройте настройки заново.";

fn button(chat: i64, op: &str, key: &str, title: &str) -> Value {
    json!({"text":title,"callback_data":format!("{op}:{chat}:{key}")})
}

fn page(body: &str, rows: Vec<Vec<Value>>) -> Value {
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

fn category(key: &str) -> Option<(&'static str, &'static str, &'static str)> {
    CATEGORIES.into_iter().find(|&(id, _, _)| id == key)
}

fn preview(value: &str, limit: usize) -> String {
    let line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = line.chars();
    let mut output: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        output.push('…');
    }
    output
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn category_list(chat: i64, config: &Value, id: &str, title: &str, index: usize) -> Value {
    let entries = config[id].as_object();
    let count = entries.map_or(0, |m| m.len());
    let pages = count.div_ceil(PAGE).max(1);
    let index = index.min(pages - 1);
    let mut output = format!("🔤 <b>{title}</b> · {count}\n");
    if count == 0 {
        output.push_str("\nСписок пока пуст.");
    }
    let prefix = if id == "replies" { "" } else { "/" };
    let value_prefix = if id == "aliases" { "/" } else { "" };
    for (name, value) in entries.into_iter().flatten().skip(index * PAGE).take(PAGE) {
        let _ = write!(
            output,
            "\n<code>{prefix}{}</code> → {value_prefix}{}",
            preview(name, 70),
            preview(value.as_str().unwrap_or_default(), 130)
        );
    }
    let mut rows = vec![];
    if pages > 1 {
        let mut nav = vec![];
        let _ = write!(output, "\n\nСтраница {} из {pages}", index + 1);
        if index > 0 {
            nav.push(button(
                chat,
                "s",
                &format!("bind_{id}_list_{}", index - 1),
                "← Назад",
            ));
        }
        if index + 1 < pages {
            nav.push(button(
                chat,
                "s",
                &format!("bind_{id}_list_{}", index + 1),
                "Далее →",
            ));
        }
        rows.push(nav);
    }
    for (name, _) in entries.into_iter().flatten().skip(index * PAGE).take(PAGE) {
        if let Some(key) = responses::path(config, id, name) {
            let label = name.chars().take(48).collect::<String>();
            rows.push(vec![button(
                chat,
                "s",
                &key,
                &format!("⚙️ {prefix}{label}"),
            )]);
        }
    }
    rows.push(vec![button(chat, "s", &format!("bind_{id}"), "🔙 Назад")]);
    page(&output, rows)
}

fn custom_menu(chat: i64, active: &str) -> Value {
    let body = "<b>Команды и автоответы</b>\n\n<b>Команда</b> вызывает подготовленное сообщение. Например, /faq и #faq могут прислать ответы на частые вопросы.\n\n<b>Автоответ</b> срабатывает на фразу, слово или часть текста без команды.\n\n<b>Псевдоним</b> даёт команде ещё одно имя. Права на её запуск сохраняются.";
    let mut rows = vec![];
    for (id, icon, title) in CATEGORIES {
        let selected = active == id;
        let key = format!("bind_{id}");
        let mut top = button(
            chat,
            "s",
            if selected { "custom" } else { &key },
            &if selected {
                format!("{icon} {title} ⌃")
            } else {
                format!("{icon} {title}")
            },
        );
        top["style"] = json!("primary");
        rows.push(vec![top]);
        if selected {
            rows.push(vec![button(
                chat,
                "s",
                &format!("{key}_list_0"),
                "🔤 Список",
            )]);
            rows.push(vec![
                button(chat, "e", &format!("{key}_add"), "➕ Добавить"),
                button(chat, "e", &format!("{key}_remove"), "➖ Удалить"),
            ]);
            rows.push(vec![button(
                chat,
                "s",
                &format!("{key}_confirm"),
                "🗑 Удалить все",
            )]);
        }
    }
    rows.push(vec![button(chat, "s", "more", "🔙 Назад")]);
    page(body, rows)
}

pub fn render(chat: i64, config: &Value, screen: &str) -> Option<Value> {
    if screen.starts_with("resp.") {
        return responses::render(chat, config, screen);
    }
    if config["lang"] == "en" && !screen.starts_with("bind_") {
        return None;
    }
    match screen {
        "custom" => Some(custom_menu(chat, "")),
        "magic" => {
            let status = if config["magicOn"] == false {
                "✖️ Отключено"
            } else {
                "✔️ Включено"
            };
            let body = format!(
                "<b>Стикеры и GIF как команды</b>\n{status}\n\nПривяжите команду к стикеру или GIF. Я выполню её, только если отправитель имеет право вызвать эту команду обычным способом."
            );
            Some(page(
                &body,
                vec![
                    vec![
                        button(chat, "t", "magicOn.on", "✔️ Включить"),
                        button(chat, "t", "magicOn.off", "✖️ Отключить"),
                    ],
                    vec![button(chat, "s", "magic_help", "Как привязать команду")],
                    vec![button(chat, "s", "more", "🔙 Назад")],
                ],
            ))
        }
        "magic_help" => Some(page(
            "<b>Как привязать команду</b>\n\n1. Отправьте стикер или GIF в группу.\n2. Ответьте на него сообщением <code>/magic !команда</code>. Например, <code>/magic !mute 15м флуд</code>.\n3. Чтобы применить команду к участнику, отправьте привязанный стикер или GIF в ответ на его сообщение.\n\nЧтобы снять привязку, ответьте на стикер или GIF командой /unmagic.\n\nУправлять привязками могут администраторы.",
            vec![vec![button(chat, "s", "magic", "🔙 Назад")]],
        )),
        _ => {
            let tail = screen.strip_prefix("bind_")?;
            let (id, action) = tail.split_once('_').unwrap_or((tail, ""));
            let (_, _, title) = category(id)?;
            match action {
                "" => Some(custom_menu(chat, id)),
                "confirm" => Some(page(
                    &format!(
                        "🗑 <b>{title}</b>\n\nУдалить все записи этого раздела? Отменить удаление нельзя."
                    ),
                    vec![vec![
                        button(chat, "t", &format!("bind_{id}_clear"), "🗑 Да, удалить все"),
                        button(chat, "s", &format!("bind_{id}"), "Нет"),
                    ]],
                )),
                _ => Some(category_list(
                    chat,
                    config,
                    id,
                    title,
                    action.strip_prefix("list_")?.parse().ok()?,
                )),
            }
        }
    }
}

pub fn prompt(key: &str) -> Option<String> {
    let example = match key {
        "bind_custom_add" => {
            "Отправьте команду и текст через знак «=». Например, /site = Наш сайт https://example.org"
        }
        "bind_custom_remove" => "Укажите команду для удаления, например /site.",
        "bind_replies_add" => {
            "Отправьте фразу и ответ через знак «=». Например, Как дела? = Всё хорошо, {name}!"
        }
        "bind_replies_remove" => "Укажите фразу для удаления, например Как дела?",
        "bind_aliases_add" => {
            "Отправьте новое имя и исходную команду через знак «=». Например, /тишина = /mute.\n\nВ группе тот же псевдоним можно добавить сообщением /personal тишина $/mute."
        }
        "bind_aliases_remove" => "Укажите псевдоним для удаления, например /тишина.",
        _ => return None,
    };
    Some(format!("{example}\n\n/cancel для отмены."))
}

fn command_name(input: &str) -> Option<String> {
    let name = input
        .strip_prefix(commands::PREFIXES)
        .unwrap_or(input)
        .to_lowercase();
    ((1..=32).contains(&name.chars().count())
        && name.chars().all(|c| c == '_' || c.is_alphanumeric())
        && !matches!(name.as_str(), "constructor" | "prototype" | "__proto__"))
    .then_some(name)
}

fn reserved(name: &str) -> bool {
    let canonical = commands::canonical(name);
    matches!(canonical, "magic" | "unmagic")
        || commands::allowed(&json!({"name":canonical,"role":"owner"})) == true
}

pub fn phrase(body: &str) -> String {
    body.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn key_name(id: &str, input: &str) -> Result<String, String> {
    let value = input.trim();
    if id == "replies" {
        if value.is_empty() || value.starts_with(commands::PREFIXES) || value.chars().count() > 200
        {
            return Err("Укажите фразу до 200 символов без префикса команды.".into());
        }
        return Ok(phrase(value));
    }
    let name = command_name(value)
        .ok_or("В имени команды допустимы до 32 букв, цифр и знаков подчёркивания.")?;
    if reserved(&name) {
        return Err("Имя уже используется встроенной командой.".into());
    }
    Ok(name)
}

fn valid_target(config: &Value, command: &str) -> bool {
    reserved(command) || config["custom"][command].is_string()
}

fn update(
    config: &Value,
    id: &str,
    action: &str,
    value: Option<&str>,
) -> Result<(Value, String), String> {
    if !config.is_object() || category(id).is_none() {
        return Err(BAD_FORM.into());
    }
    let mut entries = config[id].as_object().cloned().unwrap_or_default();
    match (action, value) {
        ("clear", None) => entries.clear(),
        ("remove", Some(raw)) => {
            let name = key_name(id, raw)?;
            if entries.remove(&name).is_none() {
                return Err("Такая запись не найдена. Проверьте список.".into());
            }
        }
        ("add", Some(raw)) => {
            if raw.encode_utf16().count() > 4096 {
                return Err("Сообщение слишком длинное.".into());
            }
            let (key, val) = raw
                .split_once('=')
                .ok_or("Разделите название и значение знаком «=».")?;
            let name = key_name(id, key)?;
            let mut val = val.trim().to_owned();
            if val.is_empty() {
                return Err("Укажите значение после знака «=».".into());
            }
            if entries.len() >= LIMIT && !entries.contains_key(&name) {
                return Err(format!(
                    "В одном разделе можно сохранить до {LIMIT} записей."
                ));
            }
            if id == "aliases" {
                if config["custom"][&name].is_string() {
                    return Err("Это имя уже занято персональной командой.".into());
                }
                val = command_name(&val).ok_or("Справа укажите имя команды без аргументов.")?;
                if !valid_target(config, &val) || val == name {
                    return Err(
                        "Укажите существующую команду. Нельзя ссылаться на другой псевдоним."
                            .into(),
                    );
                }
                val = commands::canonical(&val).into();
            } else if id == "custom" && config["aliases"][&name].is_string() {
                return Err("Это имя уже занято псевдонимом.".into());
            }
            entries.insert(name, Value::String(val));
        }
        _ => return Err(BAD_FORM.into()),
    }
    let mut next = config.clone();
    if let Some(previous) = next["responseOptions"][id].as_object_mut() {
        previous.retain(|name, _| entries.get(name).is_some_and(|v| *v == config[id][name]));
    }
    next[id] = Value::Object(entries);
    if id == "custom" && matches!(action, "clear" | "remove") {
        response_chain::prune_links(&mut next);
    }
    Ok((next, format!("bind_{id}")))
}

/// Unrelated fields are left to the general settings editor.
pub fn change(
    config: &Value,
    key: &str,
    value: Option<&str>,
) -> Option<Result<(Value, String), String>> {
    if key.starts_with("resp.") && value.is_none() {
        return Some(responses::modify(config, key, None));
    }
    if matches!(key, "magicOn.on" | "magicOn.off") {
        if !config.is_object() || value.is_some() {
            return Some(Err(BAD_FORM.into()));
        }
        let mut next = config.clone();
        next["magicOn"] = json!(key == "magicOn.on");
        return Some(Ok((next, "magic".into())));
    }
    let (id, action) = key.strip_prefix("bind_")?.split_once('_')?;
    Some(update(config, id, action, value))
}

/// Expand only the first token. Preserve the address verbatim for commands::parse
/// to validate against the current bot, including when a message targets another bot.
pub fn expand(config: &Value, command: &str) -> String {
    let trimmed = command.trim_start();
    let hashtag = trimmed.starts_with('#');
    let body = if let Some(body) = trimmed.strip_prefix('#') {
        body
    } else if let Some(body) = trimmed.strip_prefix(commands::PREFIXES) {
        body
    } else {
        return command.into();
    };
    let end = body.find(char::is_whitespace).unwrap_or(body.len());
    let head = &body[..end];
    let (original, address) = head.split_at(head.find('@').unwrap_or(head.len()));
    let name = original.to_lowercase();
    if reserved(&name) {
        return command.into();
    }
    let direct = config["custom"][&name].is_string();
    let alias = config["aliases"][&name].as_str().and_then(command_name);
    // Hashtags can trigger personal responses only. Recheck the destination
    // even for old aliases imported from a backup.
    if hashtag {
        let target = if direct {
            &name
        } else if let Some(alias) = &alias {
            alias
        } else {
            return command.into();
        };
        if !reserved(target) && config["custom"][target].is_string() {
            return format!("/{target}{address}{}", &body[end..]);
        }
        return command.into();
    }
    if direct {
        return command.into();
    }
    let Some(target) = alias else {
        return command.into();
    };
    if !valid_target(config, &target) {
        return command.into();
    }
    format!(
        "{}{target}{address}{}",
        &command[..command.len() - body.len()],
        &body[end..]
    )
}

pub fn reply<'a>(config: &'a Value, content: &str) -> Option<&'a str> {
    config["replies"][trigger(config, content)?]
        .as_str()
        .filter(|s| !s.trim().is_empty())
}

/// Store a stable file_unique_id → command mapping. The caller verifies the
/// editor's permissions, saves the new group config and handles command routing.
pub fn magic(config: &Value, message: &Value, cmd: &Value) -> Result<Value, String> {
    let reply = &message["reply_to_message"];
    let file = ["sticker", "animation"]
        .into_iter()
        .find_map(|kind| reply[kind]["file_unique_id"].as_str())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .ok_or("Ответьте на стикер или GIF командой /magic !команда или /unmagic.")?;
    if !config.is_object() {
        return Err(BAD_FORM.into());
    }
    let mut entries = config["magic"].as_object().cloned().unwrap_or_default();
    match cmd["name"].as_str() {
        Some("magic") => {
            let args = cmd["args"].as_str().unwrap_or_default().trim();
            let raw = args.strip_prefix(commands::PREFIXES).unwrap_or(args);
            let parsed = commands::parse(&json!({"text": expand(config, &format!("/{raw}"))}));
            let name = parsed["name"].as_str().unwrap_or_default();
            if matches!(name, "" | "magic" | "unmagic") || !valid_target(config, name) {
                return Err(
                    "Укажите команду после /magic. Например, /magic !mute 15м флуд.".into(),
                );
            }
            if entries.len() >= LIMIT && !entries.contains_key(file) {
                return Err(format!("Можно сохранить до {LIMIT} привязок."));
            }
            entries.insert(file.into(), Value::String(raw.into()));
        }
        Some("unmagic") => {
            if entries.remove(file).is_none() {
                return Err("К этому стикеру или GIF не привязана команда.".into());
            }
        }
        _ => return Err(BAD_FORM.into()),
    }
    let mut next = config.clone();
    next["magic"] = Value::Object(entries);
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edit(config: &Value, key: &str, value: &str) -> Value {
        change(config, key, Some(value))
            .expect("binding field")
            .expect("valid input")
            .0
    }

    #[test]
    fn categories_expand_and_delete_only_after_confirmation() {
        let config = json!({"custom":{"faq":"ответ"},"aliases":{"q":"faq"}});
        let menu = render(-1001, &config, "custom").unwrap();
        let rows = &menu["reply_markup"]["inline_keyboard"];
        assert_eq!(rows.as_array().unwrap().len(), 4);
        for (i, (id, _, _)) in CATEGORIES.iter().enumerate() {
            assert_eq!(rows[i][0]["style"], "primary");
            assert_eq!(rows[i][0]["callback_data"], format!("s:-1001:bind_{id}"));
            let active = render(-1001, &config, &format!("bind_{id}")).unwrap();
            let open = &active["reply_markup"]["inline_keyboard"];
            assert!(open[i][0]["text"].as_str().unwrap().contains('⌃'));
            assert_eq!(open[i + 1][0]["text"], "🔤 Список");
            assert_eq!(
                open[i + 2][0]["callback_data"],
                format!("e:-1001:bind_{id}_add")
            );
            assert_eq!(
                open[i + 2][1]["callback_data"],
                format!("e:-1001:bind_{id}_remove")
            );
            assert_eq!(
                open[i + 3][0]["callback_data"],
                format!("s:-1001:bind_{id}_confirm")
            );
            let confirm = render(-1001, &config, &format!("bind_{id}_confirm")).unwrap();
            assert_eq!(
                confirm["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
                format!("t:-1001:bind_{id}_clear")
            );
            assert!(prompt(&format!("bind_{id}_add")).is_some());
            assert!(prompt(&format!("bind_{id}_remove")).is_some());
        }
        let (updated, dest) = change(&config, "bind_aliases_clear", None)
            .unwrap()
            .unwrap();
        assert_eq!(dest, "bind_aliases");
        assert_eq!(updated["aliases"], json!({}));
        assert_eq!(updated["custom"], config["custom"]);
        assert_eq!(config["aliases"]["q"], "faq");
        assert!(render(-10, &json!({"lang":"en"}), "custom").is_none());
        assert!(render(-10, &config, "rules").is_none());
        assert!(change(&config, "rules", None).is_none());
        assert!(
            change(&config, "bind_logChat_clear", None)
                .unwrap()
                .is_err()
        );
    }

    #[test]
    fn editing_preserves_template_text_and_exact_replies() {
        let cfg = edit(
            &json!({}),
            "bind_custom_add",
            "/Site = Наш сайт https://example.org/?q=A=B",
        );
        assert_eq!(cfg["custom"]["site"], "Наш сайт https://example.org/?q=A=B");
        let cfg = edit(
            &cfg,
            "bind_replies_add",
            "Как    дела? = Привет, {name}!\nВсё хорошо.",
        );
        assert_eq!(
            reply(&cfg, "  КАК дела?  "),
            Some("Привет, {name}!\nВсё хорошо.")
        );
        assert!(reply(&cfg, "Скажи, как дела?").is_none());
        let next = edit(&cfg, "bind_replies_remove", "как ДЕЛА?");
        assert!(reply(&next, "Как дела?").is_none());
        assert!(
            change(&cfg, "bind_custom_add", Some(" /site = "))
                .unwrap()
                .is_err()
        );
        assert!(
            change(&cfg, "bind_replies_add", Some("/help = обход"))
                .unwrap()
                .is_err()
        );
    }

    #[test]
    fn aliases_preserve_address_arguments_and_permissions() {
        let cfg = edit(&json!({}), "bind_aliases_add", "/тишина = /мут");
        for prefix in commands::PREFIXES {
            let input = format!("{prefix}ТИШИНА@OurBot @alice 15м  причина");
            let expanded = expand(&cfg, &input);
            assert_eq!(expanded, format!("{prefix}mute@OurBot @alice 15м  причина"));
            let command = commands::parse(&json!({"text":expanded,"username":"ourbot"}));
            assert_eq!(command["target"], "@alice");
            assert_eq!(command["seconds"], 900);
            assert_eq!(command["reason"], "причина");
            assert_eq!(
                commands::allowed(&json!({"role":"user","name":command["name"]})),
                false
            );
            assert!(commands::parse(&json!({"text":expanded,"username":"otherbot"})).is_null());
        }
        assert_eq!(expand(&cfg, "тишина 1"), "тишина 1");
        assert_eq!(expand(&cfg, "   !тишина\nX"), "   !mute\nX");
        let cfg = edit(&cfg, "bind_custom_add", "/faq = Текст");
        let cfg = edit(&cfg, "bind_aliases_add", "q = /faq");
        assert_eq!(expand(&cfg, ".q"), ".faq");
        let cfg = edit(&cfg, "bind_custom_remove", "faq");
        assert_eq!(expand(&cfg, ".q"), ".q");
    }

    #[test]
    fn aliases_cannot_shadow_commands_or_form_chains() {
        let cfg = edit(&json!({}), "bind_aliases_add", "тайм = mute");
        for input in [
            "ban = mute",
            "мут = rules",
            "help = ban",
            "new = /тайм",
            "new = new",
            "bad = ban@Bot",
            "a = /ban 42",
        ] {
            assert!(
                change(&cfg, "bind_aliases_add", Some(input))
                    .unwrap()
                    .is_err(),
                "{input}"
            );
        }
        assert!(
            change(&cfg, "bind_custom_add", Some("/тайм = txt"))
                .unwrap()
                .is_err()
        );
        let invalid = json!({"aliases":{"бан":"help","help":"kick","new":"mute @anonymous"}});
        for input in ["/бан 123", "/help", "/new"] {
            assert_eq!(expand(&invalid, input), input);
        }
    }

    #[test]
    fn long_lists_are_paginated_and_html_is_escaped() {
        let mut cfg = json!({});
        for i in 0..15 {
            cfg = edit(
                &cfg,
                "bind_custom_add",
                &format!("/item{i} = <A&B> {}", "🎭".repeat(300)),
            );
        }
        let first = render(-1001, &cfg, "bind_custom_list_0").unwrap();
        let body = first["text"].as_str().unwrap();
        assert!(body.contains("&lt;A&amp;B&gt;"));
        assert!(!body.contains("<A&B>"));
        assert!(body.encode_utf16().count() < 4096);
        assert_eq!(
            first["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
            "s:-1001:bind_custom_list_1"
        );
        let last = render(-1001, &cfg, "bind_custom_list_999").unwrap();
        assert!(last["text"].as_str().unwrap().contains("2 из 2"));
    }

    #[test]
    fn magic_attaches_to_stable_media_id_and_toggles_independently() {
        for kind in ["sticker", "animation"] {
            let message = json!({"reply_to_message":{(kind):{"file_unique_id":"a_B-123","file_id":"volatile"}}});
            let cmd = json!({"name":"magic","args":"!mute 15м спам"});
            let cfg = magic(&json!({}), &message, &cmd).unwrap();
            assert_eq!(cfg["magic"], json!({"a_B-123":"mute 15м спам"}));
            let (off, screen) = change(&cfg, "magicOn.off", None).unwrap().unwrap();
            assert_eq!(screen, "magic");
            assert_eq!(off["magicOn"], false);
            assert_eq!(off["magic"], cfg["magic"]);
            assert!(
                render(-10, &off, "magic").unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .contains("Отключено")
            );
            let cfg = magic(&off, &message, &json!({"name":"unmagic"})).unwrap();
            assert_eq!(cfg["magic"], json!({}));
            assert_eq!(cfg["magicOn"], false);
            for input in [
                "!not_a_command",
                "! mute",
                "/mute@otherbot",
                "!magic",
                "!unmagic",
            ] {
                assert!(magic(&cfg, &message, &json!({"name":"magic","args":input})).is_err());
            }
            assert!(magic(&cfg, &json!({}), &cmd).is_err());
        }
    }
}
