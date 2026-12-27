//! Per-content actions. A page or a selection lives in the
//! keyboard callback; merely browsing the panel never rewrites the group.
use super::{Lang, Rows, button, escape, screen};
use crate::engine::{content_rule, filter_action};
use serde_json::{Value, json};
use std::fmt::Write;

type Item = (&'static str, &'static str, &'static str, &'static str);
const ALPHABETS: &[Item] = &[
    ("arabic", "☪️", "Арабский", "Arabic"),
    ("cyrillic", "🇷🇺", "Кириллица", "Cyrillic"),
    ("chinese", "🇨🇳", "Китайский", "Chinese"),
    ("latin", "🔤", "Латинский", "Latin"),
    ("devanagari", "🇮🇳", "Хинди", "Hindi"),
    ("bengali", "🇧🇩", "Бенгальские", "Bengali"),
];
// Earlier group-wide menus also supported these two categories. Keep them
// visible for groups with saved settings so their sanctions can be disabled.
const HEBREW: Item = ("hebrew", "🇮🇱", "Иврит", "Hebrew");
const VENUE: Item = ("venue", "🏛", "Места", "Venues");

fn legacy_item(config: &Value, rule: &str, item: Item) -> Option<Item> {
    let (keys, overrides) = if rule == "alphabet" {
        ("alphabets", "alphabetRules")
    } else {
        ("mediaTypes", "mediaRules")
    };
    (config[keys]
        .as_array()
        .is_some_and(|keys| keys.iter().any(|key| key == item.0))
        || config[overrides][item.0].is_object())
    .then_some(item)
}
const MEDIA: &[(&str, &[Item])] = &[
    (
        "media",
        &[
            ("story", "📲", "История", "Stories"),
            ("widget", "🧩", "Виджет", "Widgets"),
            ("guest_bot", "🛸", "Гостевой Бот", "Guest bots"),
            ("via_bot", "🤖", "Встроенный Бот", "Inline bots"),
            ("giveaway", "🎁", "Розыгрыши", "Giveaways"),
            ("contact", "☎️", "Контакты", "Contacts"),
            ("location", "📍", "Геопозиция", "Locations"),
            ("payment", "💶", "Платежи", "Payments"),
            (
                "rich_message",
                "🔣",
                "Расширенное сообщение",
                "Rich messages",
            ),
        ],
    ),
    (
        "media2",
        &[
            ("photo", "📸", "Фото", "Photos"),
            ("video", "🎞", "Видео", "Videos"),
            ("album", "🖼", "Альбомы", "Albums"),
            ("live_photo", "✨", "Живое фото", "Live Photos"),
            ("animation", "🎥", "GIF", "GIFs"),
            ("sticker", "🃏", "Стикеры", "Stickers"),
            (
                "animated_sticker",
                "🎭",
                "Анимированные стикеры",
                "Animated stickers",
            ),
            ("document", "💾", "Файл", "Files"),
            ("voice", "🎤", "Голосовое", "Voice messages"),
            ("audio", "🎧", "Музыка", "Music"),
        ],
    ),
    (
        "media3",
        &[
            ("video_note", "👁‍🗨", "Видеосообщение", "Video messages"),
            ("dice", "🎲", "Анимированные игры", "Animated games"),
            ("emoji", "😀", "Анимированные эмодзи", "Animated emoji"),
            ("custom_emoji", "👾", "Премиум эмодзи", "Premium emoji"),
            ("poll", "📊", "Опросы", "Polls"),
            ("checklist", "📋", "Список задач", "Checklists"),
            ("caps", "🆎", "Заглавные буквы", "All caps"),
            ("game", "🎮", "Игры", "Games"),
            ("spoiler", "🗯", "Спойлер", "Text spoilers"),
            ("media_spoiler", "🌌", "Спойлер Медиа", "Media spoilers"),
        ],
    ),
];
const ACTIONS: &[Item] = &[
    ("off", "☑️", "Выкл", "Off"),
    ("warn", "❕", "Предупреждение", "Warn"),
    ("kick", "❗️", "Исключить", "Kick"),
    ("mute", "🔇", "Ограничить", "Mute"),
    ("ban", "🚷", "Заблокировать", "Ban"),
    ("delete", "🗑", "Удаление", "Delete"),
];

fn styled(mut b: Value, style: &str) -> Value {
    b["style"] = style.into();
    b
}

fn mark(b: Value, on: bool) -> Value {
    if on { styled(b, "success") } else { b }
}

pub(super) fn penalty_info(rule: &str, kind: &str, l: Lang) -> Option<(String, String)> {
    if rule == "alphabet" {
        let (_, icon, ru, en) = ALPHABETS
            .iter()
            .copied()
            .chain([HEBREW])
            .find(|a| a.0 == kind)?;
        return Some((
            format!("{icon} {}", l.pick(ru, en)),
            format!("alphabet:{kind}"),
        ));
    }
    if rule == "media" {
        for (page, items) in MEDIA {
            if let Some((_, icon, ru, en)) = items
                .iter()
                .copied()
                .chain((*page == "media").then_some(VENUE))
                .find(|m| m.0 == kind)
            {
                return Some((format!("{icon} {}", l.pick(ru, en)), page.to_string()));
            }
        }
    }
    None
}

fn status(lang: Lang, action: &str, delete: bool, alphabet: bool) -> String {
    let (_, emoji, ru, en) = ACTIONS
        .iter()
        .find(|a| a.0 == action)
        .unwrap_or(&ACTIONS[0]);
    let title = lang.pick(ru, en);
    let removal = lang.pick("🗑 Удаление", "🗑 Delete");
    match (action, delete, alphabet) {
        ("off", false, true) => title.into(),
        ("off", true, _) => removal.into(),
        (_, true, _) => format!("{emoji} {title} + {removal}"),
        _ => format!("{emoji} {title}"),
    }
}

fn delete_button(lang: Lang, chat: i64, key: &str, delete: bool) -> Value {
    let sign = if delete { "✅" } else { "✖️" };
    mark(
        button(
            &format!(
                "🗑 {} {sign}",
                lang.pick("Удалять сообщения", "Delete messages")
            ),
            format!("t:{chat}:{key}"),
        ),
        delete,
    )
}

fn sanction_rows(
    lang: Lang,
    chat: i64,
    action: &str,
    delete: bool,
    key: impl Fn(&str) -> String,
) -> Rows {
    let mut rows = Rows::new();
    for choices in ACTIONS[..5].chunks(3) {
        rows.push(
            choices
                .iter()
                .map(|&(entry, icon, ru, en)| {
                    let title = lang.pick(ru, en);
                    let emoji = match entry {
                        "off" => "❌",
                        "kick" => "❗",
                        _ => icon,
                    };
                    mark(
                        button(
                            &format!("{emoji} {title}"),
                            format!("t:{chat}:{}", key(entry)),
                        ),
                        entry == action,
                    )
                })
                .collect(),
        );
    }
    rows.push(vec![delete_button(lang, chat, &key("delete"), delete)]);
    rows
}

fn alphabet(chat: i64, config: &Value, selected: &str) -> Value {
    let lang = Lang(config["lang"] == "en");
    let mut text = String::from(lang.pick(
        "🕉 <b>Алфавиты</b>\n\nВыберите наказание для любого пользователя, отправляющего сообщения, написанные определенными алфавитами.\n",
        "🕉 <b>Alphabets</b>\n\nChoose what happens when someone sends a message using one of these writing systems.\n",
    ));
    let mut rows = Rows::new();
    let mut alphabets = ALPHABETS.to_vec();
    alphabets.extend(legacy_item(config, "alphabet", HEBREW));
    for pair in alphabets.chunks(2) {
        let mut row = Vec::new();
        for &(key, icon, ru, en) in pair {
            let title = lang.pick(ru, en);
            let (action, delete) = content_rule(config, "alphabet", key);
            let _ = write!(
                text,
                "\n{icon} <b>{title}</b> (?)\n  └ {}: {}",
                lang.pick("Статус", "Status"),
                status(lang, action, delete, true)
            );
            let label = format!("{icon} {}", title.to_uppercase());
            let choice = if key == selected {
                styled(
                    button(&format!("» {label} «"), format!("s:{chat}:alphabet")),
                    "primary",
                )
            } else {
                button(&label, format!("s:{chat}:alphabet:{key}"))
            };
            row.push(choice);
        }
        rows.push(row);
    }
    if !selected.is_empty() {
        let (action, delete) = content_rule(config, "alphabet", selected);
        rows.push(vec![button(
            "────────────────────",
            format!("s:{chat}:alphabet:{selected}"),
        )]);
        rows.extend(sanction_rows(lang, chat, action, delete, |key| {
            format!("alphabet:{selected}:{key}")
        }));
    }
    rows.push(vec![button(
        lang.pick("🔙 Назад", "🔙 Back"),
        format!("s:{chat}:main"),
    )]);
    screen(&text, rows)
}

fn media(chat: i64, config: &Value, current: &str, items: &[Item]) -> Value {
    let lang = Lang(config["lang"] == "en");
    let mut text = String::from(lang.pick(
        "📸 <b>Блокировка Медиа</b>\n\n❕ = Предупреждение | ❗️ = Исключить\n🔇 = Ограничить | 🚷 = Заблокировать\n🗑 = Удаление\n☑️ = Выкл\n______________________________\n\n",
        "📸 <b>Media restrictions</b>\n\n❕ = Warn | ❗️ = Kick\n🔇 = Mute | 🚷 = Ban\n🗑 = Delete\n☑️ = Off\n______________________________\n\n",
    ));
    if current == "media" {
        text.push_str(lang.pick("💡 <i>На первой странице показаны типы медиаконтента, которые мы рекомендуем блокировать, так как они часто используются в злонамеренных целях.</i>\n\n", "💡 <i>We recommend blocking the media types on this page because they are often used for spam or abuse.</i>\n\n"));
    }
    let mut rows = Rows::new();
    let venue = legacy_item(config, "media", VENUE).filter(|_| current == "media");
    for (key, icon, ru, en) in items.iter().copied().chain(venue) {
        let title = lang.pick(ru, en);
        let (action, delete) = content_rule(config, "media", key);
        let _ = writeln!(
            text,
            "{icon} {title} = {}",
            status(lang, action, delete, false)
        );
        let mut row = vec![styled(
            button(icon, format!("s:{chat}:penalty:media:{key}")),
            "primary",
        )];
        for &(command, emoji, _, _) in ACTIONS {
            let enabled = match command {
                "delete" => delete,
                "off" => action == "off" && !delete,
                _ => command == action,
            };
            row.push(mark(
                button(emoji, format!("t:{chat}:media:{key}:{command}")),
                enabled,
            ));
        }
        rows.push(row);
    }
    if current == "media" {
        let count = config["blockedMedia"].as_object().map_or(0, |m| m.len());
        rows.push(vec![button(
            &format!(
                "{} · {count}",
                lang.pick("🚫 Стикеры, наборы и GIF", "🚫 Stickers, sets and GIFs")
            ),
            format!("s:{chat}:blocked.0"),
        )]);
    }
    rows.push(
        MEDIA
            .iter()
            .enumerate()
            .map(|(index, (page, _))| {
                let n = index + 1;
                let label = if *page == current {
                    format!("·{n}·")
                } else {
                    n.to_string()
                };
                button(&label, format!("s:{chat}:{page}"))
            })
            .collect(),
    );
    rows.push(vec![
        button(lang.pick("🔙 Назад", "🔙 Back"), format!("s:{chat}:main")),
        button("🔇🕒🚷", format!("s:{chat}:penalty:media")),
    ]);
    screen(text.trim_end(), rows)
}

fn word_list(config: &Value, second: bool) -> (&'static str, &'static str, &[Value]) {
    let (page, field) = if second {
        ("words2", "bannedWords2")
    } else {
        ("words", "bannedWords")
    };
    (
        page,
        field,
        config[field]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    )
}

fn filter_panel(chat: i64, config: &Value, page: &str) -> Value {
    let (action, delete) = filter_action(config, page);
    let mut rows = sanction_rows(Lang(false), chat, action, delete, |key| {
        if key == "delete" {
            format!("{page}Delete")
        } else {
            format!("{page}.{key}")
        }
    });
    let penalty = status(Lang(false), action, false, true);
    let removal = if delete { "Да" } else { "Нет" };
    let state = format!("<b>Наказание:</b> {penalty}\n<b>Удалять сообщения:</b> {removal}");
    let (body, parent) = if page == "length" {
        let min = config["minLength"].as_u64().unwrap_or(0);
        let max = config["maxLength"].as_u64().unwrap_or(2000);
        let minimum = if min == 0 {
            "Выкл".to_owned()
        } else {
            format!("{min} символов")
        };
        rows.push(vec![button(
            "📏 Минимальная длина",
            format!("e:{chat}:minLength"),
        )]);
        rows.push(vec![button(
            "📏 Максимальная длина",
            format!("e:{chat}:maxLength"),
        )]);
        (
            format!(
                "📏 <b>Длина сообщения</b>\n\nВыберите наказание для пользователей, отправляющих сообщения короче минимальной или длиннее максимальной длины.\n\n{state}\n\n<b>Минимальная длина:</b> {minimum}\n<b>Максимальная длина:</b> {max} символов"
            ),
            "more",
        )
    } else {
        let second = page == "words2";
        let (_, field, words) = word_list(config, second);
        let label = if second {
            "2️⃣ Запрещенные слова"
        } else {
            "🔤 Запрещенные слова"
        };
        rows.push(vec![
            button("➕ Добавить", format!("a:{chat}:{field}")),
            button("➖ Удалить", format!("d:{chat}:{field}")),
        ]);
        rows.push(vec![button("🔤 Список", format!("s:{chat}:{page}:list:0"))]);
        if second {
            let mark = if config["words2Profile"] == true {
                "✅"
            } else {
                "✖️"
            };
            rows.push(vec![button(
                &format!("Проверять имя и @username {mark}"),
                format!("t:{chat}:words2Profile"),
            )]);
        } else {
            rows.push(vec![button(
                "2️⃣ Запрещенные слова 🆕",
                format!("s:{chat}:words2"),
            )]);
        }
        (
            format!(
                "<b>{label}</b>\n\nВыберите наказание за запрещённые слова или фразы.\n\n<code>рек(*)ма</code> — один или несколько символов без пробелов\n<code>приз &amp;&amp; перевод</code> — оба слова в любом порядке\n<code>\"добрый день\"</code> — только это сообщение.\n\n{state}\n<b>Слов и фраз в списке:</b> {}",
                words.len()
            ),
            if second { "words" } else { "more" },
        )
    };
    rows.push(vec![button("🔙 Назад", format!("s:{chat}:{parent}"))]);
    screen(&body, rows)
}

fn list_panel(chat: i64, config: &Value, second: bool, index: usize) -> Value {
    // At most 12 phrases of 100 characters, even for non-BMP text.
    const LIMIT: usize = 12;
    let (page, _, words) = word_list(config, second);
    let mut body = if second {
        "2️⃣ <b>Запрещенные слова · Список</b>\n".to_string()
    } else {
        "🔤 <b>Запрещенные слова · Список</b>\n".to_string()
    };
    let pages = words.len().div_ceil(LIMIT).max(1);
    let index = index.min(pages - 1);
    let mut rows = Rows::new();
    if words.is_empty() {
        body.push_str("\nСписок пуст.");
    } else {
        for (i, word) in words.iter().enumerate().skip(index * LIMIT).take(LIMIT) {
            let _ = write!(
                body,
                "\n{}. <code>{}</code>",
                i + 1,
                escape(word.as_str().unwrap_or_default())
            );
        }
    }
    if pages > 1 {
        let go = |title: &str, n: usize| button(title, format!("s:{chat}:{page}:list:{n}"));
        let mut row = vec![];
        if index > 0 {
            row.push(go("◀️", index - 1));
        }
        row.push(go(&format!("{} / {pages}", index + 1), index));
        if index + 1 < pages {
            row.push(go("▶️", index + 1));
        }
        rows.push(row);
    }
    rows.push(vec![button("🔙 Назад", format!("s:{chat}:{page}"))]);
    screen(&body, rows)
}

fn night_panel(chat: i64, config: &Value) -> Value {
    let mode = config["night"].as_str().unwrap_or("off");
    let label = match mode {
        "delete" => "🤫 Полная тишина".to_owned(),
        "media" => "📸 Удалять медиа".to_owned(),
        _ => status(Lang(false), mode, false, true),
    };
    let start = escape(config["nightStart"].as_str().unwrap_or("23:00"));
    let end = escape(config["nightEnd"].as_str().unwrap_or("07:00"));
    let tz = config["timezone"].as_i64().unwrap_or(3);
    let body = format!(
        "🌒 <b>Ночной режим</b>\n\n📸 <b>Удалять медиа</b> — ночью участники могут отправлять текстовые сообщения.\n🤫 <b>Полная тишина</b> — ночью все сообщения участников удаляются.\n\n<b>Режим:</b> {label}\n<b>Время:</b> {start} – {end} (UTC{tz:+})\n\nЧтобы выключить ночной режим, нажмите на выбранную кнопку ещё раз."
    );
    let toggle = |title: &str, kind: &str| {
        let target = if mode == kind { "off" } else { kind };
        mark(
            button(title, format!("t:{chat}:night.{target}")),
            mode == kind,
        )
    };
    let mut rows = vec![
        vec![
            toggle("📸 Удалять медиа", "media"),
            toggle("🤫 Полная тишина", "delete"),
        ],
        vec![
            button(
                &format!("🌒 Начало · {start}"),
                format!("e:{chat}:nightStart"),
            ),
            button(&format!("☀️ Конец · {end}"), format!("e:{chat}:nightEnd")),
        ],
        vec![button(
            &format!("🕒 Часовой пояс · UTC{tz:+}"),
            format!("e:{chat}:timezone"),
        )],
    ];
    if !matches!(mode, "off" | "media" | "delete") {
        rows.push(vec![button("✖️ Отключить", format!("t:{chat}:night.off"))]);
    }
    rows.push(vec![button("🔙 Назад", format!("s:{chat}:main"))]);
    screen(&body, rows)
}

fn hidden_panel(chat: i64, config: &Value) -> Value {
    let (action, delete) = filter_action(config, "channel");
    let enabled = action != "off";
    let state = if enabled { "Вкл" } else { "Выкл" };
    let removal = if delete { "Да" } else { "Нет" };
    let exceptions = config["exceptChannels"].as_array().map_or(0, Vec::len);
    let seconds = super::penalties::duration(config, "channel", "ban");
    let impact = if seconds == 0 {
        "⚠️ При бессрочном бане Telegram запретит владельцу писать в группу от имени любого из его каналов.".to_string()
    } else {
        format!(
            "При временном бане бот удаляет следующие сообщения этого канала в течение {}.",
            super::penalties::short(seconds, Lang(false))
        )
    };
    let hide = if config["hideUsers"] == true {
        "✅"
    } else {
        "❌"
    };
    let body = format!(
        "😶‍🌫️ <b>Скрытые пользователи</b>\n\nПользователи могут скрывать свой профиль, отправляя сообщения от имени канала. Включите эту функцию, чтобы бот блокировал такие каналы. Для доверенных каналов добавьте исключения.\n\n{impact}\n\n<b>Статус:</b> {state}\n<b>Удалять сообщения:</b> {removal}\n<b>Исключений:</b> {exceptions}"
    );
    screen(
        &body,
        vec![
            vec![
                mark(
                    button("✖️ Отключить", format!("t:{chat}:channel.off")),
                    !enabled,
                ),
                mark(
                    button("✔️ Включить", format!("t:{chat}:channel.ban")),
                    enabled,
                ),
            ],
            vec![delete_button(Lang(false), chat, "channelDelete", delete)],
            vec![button(
                &format!("👥 Скрывать данные участников {hide}"),
                format!("t:{chat}:hideUsers"),
            )],
            vec![
                button("🔙 Назад", format!("s:{chat}:more")),
                button("☀️ Исключения", format!("e:{chat}:exceptChannels")),
            ],
        ],
    )
}

pub(super) fn render(chat: i64, config: &Value, page: &str) -> Option<Value> {
    if page == "alphabet" {
        return Some(alphabet(chat, config, ""));
    }
    if let Some(key) = page.strip_prefix("alphabet:") {
        return valid_alphabet(config, key).then(|| alphabet(chat, config, key));
    }
    if let Some((_, items)) = MEDIA.iter().find(|(p, _)| *p == page) {
        return Some(media(chat, config, page, items));
    }
    if config["lang"] == "en" {
        return None;
    }
    match page {
        "length" | "words" | "words2" => return Some(filter_panel(chat, config, page)),
        "night" => return Some(night_panel(chat, config)),
        "hidden" => return Some(hidden_panel(chat, config)),
        _ => {}
    }
    if let Some((kind @ ("words" | "words2"), index)) = page.split_once(":list:") {
        return Some(list_panel(
            chat,
            config,
            kind == "words2",
            index.parse().ok()?,
        ));
    }
    None
}

fn valid_alphabet(config: &Value, kind: &str) -> bool {
    ALPHABETS.iter().any(|a| a.0 == kind)
        || (kind == HEBREW.0 && legacy_item(config, "alphabet", HEBREW).is_some())
}

pub(super) fn change(config: &Value, key: &str) -> Option<(Value, String)> {
    if !config.is_object()
        || (config["lang"] == "en" && !key.starts_with("media:") && !key.starts_with("alphabet:"))
    {
        return None;
    }
    let (base, suffix) = key.split_once('.').unwrap_or((key, ""));
    let rule = base.strip_suffix("Delete").unwrap_or(base);
    if matches!(rule, "words" | "words2" | "length" | "channel") {
        let page = if rule == "channel" { "hidden" } else { rule };
        let (current, remove) = filter_action(config, rule);
        let (action, delete) = if base != rule && base == key {
            (current, !remove)
        } else if base == rule
            && ACTIONS[..5].iter().any(|a| a.0 == suffix)
            && (rule != "channel" || matches!(suffix, "off" | "ban"))
        {
            (suffix, remove)
        } else {
            return None;
        };
        let mut result = config.clone();
        result[rule] = action.into();
        result[format!("{rule}Delete")] = delete.into();
        return Some((result, page.into()));
    }
    if base == "night" && matches!(suffix, "off" | "media" | "delete") {
        let mut result = config.clone();
        result["night"] = suffix.into();
        return Some((result, "night".into()));
    }
    let (rule, suffix) = key.split_once(':')?;
    let (kind, command) = suffix.split_once(':')?;
    if !ACTIONS.iter().any(|a| a.0 == command) {
        return None;
    }
    let (field, page) = match rule {
        "alphabet" if valid_alphabet(config, kind) => ("alphabetRules", format!("alphabet:{kind}")),
        "media" if kind == VENUE.0 && legacy_item(config, "media", VENUE).is_some() => {
            ("mediaRules", "media".to_owned())
        }
        "media" => {
            let (page, _) = MEDIA
                .iter()
                .find(|(_, items)| items.iter().any(|m| m.0 == kind))?;
            ("mediaRules", (*page).to_owned())
        }
        _ => return None,
    };
    let (previous, remove) = content_rule(config, rule, kind);
    let (action, delete) = match command {
        "delete" => (previous, !remove),
        "off" if rule == "media" => ("off", false),
        _ => (command, remove),
    };
    let mut result = config.clone();
    if !result.is_object() || !(result[field].is_null() || result[field].is_object()) {
        return None;
    }
    result[field][kind] = json!({"action":action,"delete":delete});
    Some((result, page))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::evaluate;

    fn evaluate_message(config: &Value, msg: Value) -> Value {
        evaluate(&json!({"config":config,"message":msg}))
    }

    #[test]
    fn length_uses_characters_and_independent_deletion() {
        let panel = render(-21, &json!({}), "length").unwrap();
        let rows = &panel["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][0]["style"], "success");
        assert_eq!(rows[2][0]["text"], "🗑 Удалять сообщения ✖️");
        assert_eq!(rows[3][0]["callback_data"], "e:-21:minLength");
        assert_eq!(rows[4][0]["callback_data"], "e:-21:maxLength");
        assert_eq!(rows[5][0]["callback_data"], "s:-21:more");
        assert!(panel["text"].as_str().unwrap().contains("2000 символов"));
        let (cfg, _) = change(&json!({"minLength":2}), "lengthDelete").unwrap();
        for text in ["я", "🙃", "a\u{200b}"] {
            assert_eq!(
                evaluate_message(&cfg, json!({"caption":text}))["action"],
                "delete"
            );
        }
        for msg in [
            json!({"text":"я🙃"}),
            json!({"photo":[{}]}),
            json!({"text":"ё".repeat(2000)}),
        ] {
            assert!(evaluate_message(&cfg, msg).is_null());
        }
        let (cfg, _) = change(&cfg, "length.mute").unwrap();
        let (cfg, _) = change(&cfg, "lengthDelete").unwrap();
        let result = evaluate_message(&cfg, json!({"text":"ё".repeat(2001)}));
        assert_eq!(result["action"], "mute");
        assert_eq!(result["delete"], false);
        let (cfg, _) = change(&json!({"length":"delete"}), "lengthDelete").unwrap();
        assert!(evaluate_message(&cfg, json!({"text":"ё".repeat(2001)})).is_null());
    }

    #[test]
    fn word_lists_have_separate_settings_and_safe_paginated_previews() {
        let phrases: Vec<String> = (0..100)
            .map(|i| format!("<{i}>&{}", "😍".repeat(90)))
            .collect();
        let cfg = json!({"bannedWords":phrases,"bannedWords2":["ссылка"]});
        for (page, field, parent) in [
            ("words", "bannedWords", "more"),
            ("words2", "bannedWords2", "words"),
        ] {
            let panel = render(-15, &cfg, page).unwrap();
            let rows = panel["reply_markup"]["inline_keyboard"].as_array().unwrap();
            assert_eq!(rows[2][0]["style"], "success");
            assert_eq!(rows[3][0]["callback_data"], format!("a:-15:{field}"));
            assert_eq!(rows[3][1]["callback_data"], format!("d:-15:{field}"));
            assert_eq!(rows[4][0]["callback_data"], format!("s:-15:{page}:list:0"));
            assert_eq!(
                rows.last().unwrap()[0]["callback_data"],
                format!("s:-15:{parent}")
            );
        }
        for page in 0..9 {
            let view = render(-15, &cfg, &format!("words:list:{page}")).unwrap();
            let body = view["text"].as_str().unwrap();
            assert!(body.encode_utf16().count() < 4096);
            assert!(body.contains(&format!("&lt;{}&gt;&amp;", page * 12)));
            assert!(!body.contains("ссылка"));
        }
        let cfg = json!({"bannedWords":["казино"],"bannedWords2":["ссылка"]});
        assert_eq!(
            evaluate_message(&cfg, json!({"text":"КаЗиНо"}))["action"],
            "delete"
        );
        let (cfg, page) = change(&cfg, "words2.ban").unwrap();
        assert_eq!(page, "words2");
        let (cfg, _) = change(&cfg, "words2Delete").unwrap();
        let other = evaluate_message(&cfg, json!({"caption":"ССЫЛКА"}));
        assert_eq!(other["rule"], "words2");
        assert_eq!(other["action"], "ban");
        assert_eq!(other["delete"], false);
        let both = evaluate_message(&cfg, json!({"text":"ссылка на казино"}));
        assert_eq!(both["action"], "ban");
        assert_eq!(both["delete"], true);
        let (cfg, _) = change(&cfg, "wordsDelete").unwrap();
        assert!(evaluate_message(&cfg, json!({"text":"казино"})).is_null());
    }

    #[test]
    fn night_media_allows_plain_text_and_toggles_off() {
        let cfg = json!({"timezone":0});
        let (cfg, _) = change(&cfg, "night.media").unwrap();
        for msg in [
            json!({"photo":[{}]}),
            json!({"voice":{}}),
            json!({"video":{},"caption":"caption"}),
        ] {
            assert_eq!(evaluate_message(&cfg, msg)["action"], "delete");
        }
        assert!(
            evaluate_message(
                &cfg,
                json!({"text":"СЛОВО","entities":[{"type":"spoiler"}]})
            )
            .is_null()
        );
        assert!(evaluate(&json!({"message":{"photo":[{}]},"config":cfg,"now":3600*7})).is_null());
        let page = render(-6, &cfg, "night").unwrap();
        let rows = &page["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][0]["callback_data"], "t:-6:night.off");
        assert_eq!(rows[0][0]["style"], "success");
        assert_eq!(rows[0][1]["callback_data"], "t:-6:night.delete");
        assert_eq!(rows[2][0]["callback_data"], "e:-6:timezone");
        let (cfg, _) = change(&cfg, "night.delete").unwrap();
        assert_eq!(
            evaluate_message(&cfg, json!({"text":"text"}))["action"],
            "delete"
        );
        let (cfg, _) = change(&cfg, "night.off").unwrap();
        assert!(evaluate_message(&cfg, json!({"video":{}})).is_null());
    }

    #[test]
    fn hidden_channels_exempt_only_the_intended_filter() {
        let cfg = json!({"exceptChannels":[-10009999],"bannedWords":["казино"]});
        let (cfg, next) = change(&cfg, "channel.ban").unwrap();
        assert_eq!(next, "hidden");
        let sender = json!({"sender_chat":{"id":-1111,"type":"channel"}});
        let hit = evaluate_message(&cfg, sender.clone());
        assert_eq!(hit["action"], "ban");
        assert_eq!(hit["delete"], false);
        let (cfg, _) = change(&cfg, "channelDelete").unwrap();
        assert_eq!(evaluate_message(&cfg, sender.clone())["delete"], true);
        let mut allowed = json!({"sender_chat":{"id":-10009999,"type":"channel"}});
        assert!(evaluate_message(&cfg, allowed.clone()).is_null());
        allowed["text"] = "казино".into();
        assert_eq!(evaluate_message(&cfg, allowed)["rule"], "words");
        let (cfg, _) = change(&cfg, "channel.off").unwrap();
        assert_eq!(evaluate_message(&cfg, sender)["action"], "delete");
        let view = render(-9, &cfg, "hidden").unwrap();
        let rows = &view["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][1]["callback_data"], "t:-9:channel.ban");
        assert_eq!(rows[1][0]["callback_data"], "t:-9:channelDelete");
        assert_eq!(rows[2][0]["callback_data"], "t:-9:hideUsers");
        assert_eq!(rows[3][1]["callback_data"], "e:-9:exceptChannels");
        let permanent = render(-9, &json!({"penalties":{"channel":{"ban":0}}}), "hidden").unwrap();
        assert!(
            permanent["text"]
                .as_str()
                .unwrap()
                .contains("любого из его каналов")
        );
    }

    #[test]
    fn selections_and_sanctions_are_scoped_to_the_original_chat() {
        let config = json!({});
        let page = render(-123, &config, "alphabet").unwrap();
        assert_eq!(
            page["reply_markup"]["inline_keyboard"][0][1]["callback_data"],
            "s:-123:alphabet:cyrillic"
        );
        assert_eq!(
            page["text"]
                .as_str()
                .unwrap()
                .matches("Статус: Выкл")
                .count(),
            6
        );
        let (config, key) = change(&config, "alphabet:cyrillic:mute").unwrap();
        assert_eq!(key, "alphabet:cyrillic");
        let page = render(-123, &config, &key).unwrap();
        let rows = &page["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][1]["style"], "primary");
        assert_eq!(rows[5][0]["style"], "success");
        assert_eq!(rows[6][0]["text"], "🗑 Удалять сообщения ✖️");
        let blocked = evaluate_message(&config, json!({"caption":"Кириллица"}));
        assert_eq!(blocked["action"], "mute");
        assert_eq!(blocked["delete"], false);
        let (config, _) = change(&config, "alphabet:latin:delete").unwrap();
        let mixed = evaluate_message(&config, json!({"text":"A я"}));
        assert_eq!(mixed["action"], "mute");
        assert_eq!(mixed["delete"], true);
        assert_eq!(
            evaluate_message(&config, json!({"text":"A"}))["action"],
            "delete"
        );
        assert!(evaluate_message(&config, json!({"text":"আ"})).is_null());
        for (code, letter) in [
            ("arabic", "ت"),
            ("cyrillic", "ы"),
            ("latin", "a"),
            ("bengali", "আ"),
            ("devanagari", "व"),
            ("chinese", "你"),
        ] {
            let (changed, _) = change(&config, &format!("alphabet:{code}:ban")).unwrap();
            assert_eq!(
                evaluate_message(&changed, json!({"text":letter}))["action"],
                "ban",
                "{code}"
            );
        }
    }

    #[test]
    fn all_media_buttons_select_real_message_filters() {
        let examples = json!({
            "story":{"story":{}}, "widget":{"widget":{"html":"<b>Hello</b>"}},
            "guest_bot":{"guest_bot_caller_user":{"id":12}}, "via_bot":{"via_bot":{"id":22}},
            "giveaway":{"giveaway":{}}, "contact":{"contact":{}}, "location":{"venue":{}},
            "payment":{"invoice":{}}, "rich_message":{"rich_message":{}},
            "photo":{"photo":[{}]}, "video":{"video":{}}, "album":{"media_group_id":"g","photo":[{}]},
            "live_photo":{"photo":[{}],"live_photo":{}}, "animation":{"animation":{},"document":{}},
            "sticker":{"sticker":{"is_animated":false,"is_video":false}},
            "animated_sticker":{"sticker":{"is_video":true}}, "document":{"document":{}},
            "voice":{"voice":{}}, "audio":{"audio":{}}, "video_note":{"video_note":{}}, "dice":{"dice":{}},
            "emoji":{"text":"🤩"}, "custom_emoji":{"text":"🥳","entities":[{"type":"custom_emoji"}]},
            "poll":{"poll":{}}, "checklist":{"checklist":{}}, "caps":{"text":"ВСЕ В ЧАТ!"},
            "game":{"game":{}}, "spoiler":{"caption":"скрыто","caption_entities":[{"type":"spoiler"}]},
            "media_spoiler":{"has_media_spoiler":true}
        });
        let mut total = 0;
        for &(page, items) in MEDIA {
            let view = render(-123, &json!({}), page).unwrap();
            let rows = view["reply_markup"]["inline_keyboard"].as_array().unwrap();
            assert_eq!(rows.len(), items.len() + 2 + usize::from(page == "media"));
            if page == "media" {
                assert_eq!(rows[items.len()][0]["callback_data"], "s:-123:blocked.0");
            }
            for (row, (key, _, _, _)) in rows.iter().zip(items) {
                total += 1;
                assert_eq!(row[0]["style"], "primary");
                assert_eq!(row[1]["style"], "success");
                assert_eq!(row.as_array().unwrap().len(), 7);
                for button in &row.as_array().unwrap()[1..] {
                    let data = button["callback_data"]
                        .as_str()
                        .unwrap()
                        .strip_prefix("t:-123:")
                        .unwrap();
                    let (cfg, next_page) = change(&json!({}), data).unwrap();
                    assert_eq!(page, next_page);
                    let result = evaluate_message(&cfg, examples[*key].clone());
                    let action = data.rsplit_once(':').unwrap().1;
                    if action == "off" {
                        assert!(result.is_null());
                    } else {
                        assert_eq!(result["action"], action, "{data}");
                    }
                    assert!(data.len() + 22 <= 64);
                }
            }
        }
        assert_eq!(total, 29);
    }

    #[test]
    fn switching_languages_preserves_active_actions_and_their_controls() {
        let (cfg, _) = change(&json!({"lang":"ru"}), "media:photo:ban").unwrap();
        let (cfg, _) = change(&cfg, "alphabet:cyrillic:mute").unwrap();
        let (mut cfg, _) = change(&cfg, "alphabet:cyrillic:delete").unwrap();
        let mut pages = vec!["media", "media2", "media3", "alphabet", "alphabet:cyrillic"];
        for page in pages.drain(..) {
            cfg["lang"] = "ru".into();
            let ru = render(-7, &cfg, page).unwrap();
            cfg["lang"] = "en".into();
            let en = render(-7, &cfg, page).unwrap();
            assert!(
                !en.to_string()
                    .chars()
                    .any(|c| matches!(c, 'А'..='я' | 'ё' | 'Ё'))
            );
            let controls = |panel: &Value| {
                panel["reply_markup"]["inline_keyboard"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|row| row.as_array().unwrap())
                    .map(|b| (b["callback_data"].clone(), b["style"].clone()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(controls(&en), controls(&ru), "{page}");
            match page {
                "media2" => {
                    assert!(en["text"].as_str().unwrap().contains("Photos = 🚷 Ban"));
                    assert_eq!(
                        en["reply_markup"]["inline_keyboard"][0][5]["style"],
                        "success"
                    );
                }
                "alphabet:cyrillic" => {
                    assert!(
                        en["text"]
                            .as_str()
                            .unwrap()
                            .contains("Status: 🔇 Mute + 🗑 Delete")
                    );
                    assert_eq!(
                        en["reply_markup"]["inline_keyboard"][6][0]["text"],
                        "🗑 Delete messages ✅"
                    );
                }
                _ => {}
            }
        }
        let (cfg, page) = change(&cfg, "media:photo:off").unwrap();
        assert_eq!(page, "media2");
        assert!(evaluate_message(&cfg, json!({"photo":[{}]})).is_null());
        let (cfg, page) = change(&cfg, "alphabet:cyrillic:off").unwrap();
        assert_eq!(page, "alphabet:cyrillic");
        assert_eq!(
            evaluate_message(&cfg, json!({"text":"ё"}))["action"],
            "delete"
        );
        let (mut cfg, _) = change(&cfg, "alphabet:cyrillic:delete").unwrap();
        cfg["lang"] = "ru".into();
        assert!(evaluate_message(&cfg, json!({"text":"ё"})).is_null());
        assert!(
            render(-7, &cfg, "media2").unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("Фото = ☑️ Выкл")
        );
    }

    #[test]
    fn old_group_wide_venue_and_hebrew_sanctions_are_still_editable() {
        let cfg = json!({"lang":"en","media":"ban","mediaTypes":["venue"],"alphabet":"mute","alphabets":["hebrew"]});
        assert!(
            render(-7, &cfg, "media").unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("Venues = 🚷 Ban")
        );
        assert!(
            render(-7, &cfg, "alphabet:hebrew").unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("Status: 🔇 Mute")
        );
        let (cfg, _) = change(&cfg, "media:venue:off").unwrap();
        let (cfg, _) = change(&cfg, "alphabet:hebrew:off").unwrap();
        let (cfg, _) = change(&cfg, "alphabet:hebrew:delete").unwrap();
        assert!(evaluate_message(&cfg, json!({"venue":{}})).is_null());
        assert!(evaluate_message(&cfg, json!({"text":"א"})).is_null());
    }

    #[test]
    fn individual_rules_override_only_the_selected_legacy_items() {
        let cfg = json!({"media":"ban","mediaTypes":["photo","video"],"alphabet":"warn","alphabets":["cyrillic","latin"]});
        let (cfg, _) = change(&cfg, "media:photo:off").unwrap();
        assert!(evaluate_message(&cfg, json!({"photo":[{}]})).is_null());
        assert_eq!(evaluate_message(&cfg, json!({"video":{}}))["action"], "ban");
        let (cfg, _) = change(&cfg, "alphabet:latin:mute").unwrap();
        assert_eq!(
            evaluate_message(&cfg, json!({"text":"п"}))["action"],
            "warn"
        );
        assert_eq!(
            evaluate_message(&cfg, json!({"text":"p"}))["action"],
            "mute"
        );
        for bad in [
            "media:admin:ban",
            "media:photo:unknown",
            "media:photo:warn:delete",
            "alphabet:x:delete",
            "alphabet",
        ] {
            assert!(change(&cfg, bad).is_none());
        }
        assert!(render(-1, &json!({"lang":"en"}), "length").is_none());
        assert!(render(-1, &cfg, "alphabet:x").is_none());
    }

    #[test]
    fn overlapping_types_and_client_only_emoji_are_conservative() {
        for (k, msg) in [
            ("emoji", json!({"text":"😀 😀"})),
            (
                "emoji",
                json!({"text":"👾","entities":[{"type":"custom_emoji"}]}),
            ),
            ("caps", json!({"text":"USB"})),
            ("caps", json!({"text":"КАПС и текст"})),
            ("document", json!({"animation":{},"document":{}})),
            ("photo", json!({"live_photo":{},"photo":[{}]})),
            ("sticker", json!({"sticker":{"is_animated":true}})),
        ] {
            let (config, _) = change(&json!({}), &format!("media:{k}:delete")).unwrap();
            assert!(evaluate_message(&config, msg).is_null(), "{k}");
        }
        let (cfg, _) = change(&json!({}), "media:album:kick").unwrap();
        let (cfg, _) = change(&cfg, "media:photo:delete").unwrap();
        let v = evaluate_message(&cfg, json!({"media_group_id":"42","photo":[{}]}));
        assert_eq!(v["action"], "kick");
        assert_eq!(v["delete"], true);
    }
}
