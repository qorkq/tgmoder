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
            (
                "media_spoiler",
                "🌌",
                "Медиа со спойлером",
                "Media spoilers",
            ),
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

pub(super) fn mark(b: Value, on: bool) -> Value {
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
        "<b>Алфавиты</b>\n\nДля каждого алфавита можно задать своё правило. Фильтр проверяет текст и подписи к файлам, даже если в них смешаны разные алфавиты.\n",
        "<b>Writing systems</b>\n\nChoose what happens when someone sends a message using one of these writing systems.\n",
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
                "\n{icon} <b>{title}</b> · {} {}",
                lang.pick("фильтр", "filter"),
                status(lang, action, delete, true)
            );
            let label = format!("{icon} {title}");
            let choice = if key == selected {
                styled(
                    button(&format!("{label} ⌃"), format!("s:{chat}:alphabet")),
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
        "<b>Медиафайлы</b>\n\nПервая кнопка в строке открывает детали. Справа выберите действие. Удаление можно включить отдельно.\n\n❕ Предупреждение · ❗️ Исключение\n🔇 Мут · 🚷 Бан · 🗑 Удаление · ☑️ Выкл.\n\n",
        "<b>Media filters</b>\n\nUse the first button in a row to open its settings. Select an action on the right. Deletion works independently.\n\n❕ Warn · ❗️ Kick · 🔇 Mute · 🚷 Ban\n🗑 Delete · ☑️ Off\n\n",
    ));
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

pub(super) fn length_presets(field: &str) -> &'static [u64] {
    if field == "minLength" {
        &[5, 10, 20, 25, 50, 100, 200, 400, 800, 1000, 1500, 2000]
    } else {
        &[
            50, 100, 150, 200, 400, 800, 1000, 1500, 2000, 2500, 3000, 4000,
        ]
    }
}

pub(super) fn length_label(n: u64, lang: Lang) -> String {
    if n == 0 {
        return lang.pick("Без лимита", "No limit").into();
    }
    let unit = match (n % 100, n % 10) {
        (11..=14, _) => "символов",
        (_, 1) => "символ",
        (_, 2..=4) => "символа",
        _ => "символов",
    };
    format!(
        "{n} {}",
        lang.pick(unit, if n == 1 { "character" } else { "characters" })
    )
}

fn length_panel(chat: i64, config: &Value, page: &str) -> Value {
    let lang = Lang(config["lang"] == "en");
    let (action, delete) = filter_action(config, "length");
    let mut rows = sanction_rows(lang, chat, action, delete, |k| {
        if k == "delete" {
            "lengthDelete".into()
        } else {
            format!("length.{k}")
        }
    });
    let mut body = lang.pick(
        "📏 <b>Длина сообщения</b>\n\nПроверяю текст и подписи к медиа. Для сообщений без текста ограничение не действует.",
        "📏 <b>Message length</b>\n\nThe limits apply to text and captions. Media without a caption is exempt.",
    ).to_owned();
    let _ = write!(
        body,
        "\n\n<b>{}</b>  {}",
        lang.pick("Действие", "Action"),
        status(lang, action, delete, true)
    );
    for (field, screen, title, initial) in [
        (
            "minLength",
            "length_min",
            lang.pick("Минимальная длина", "Minimum length"),
            0,
        ),
        (
            "maxLength",
            "length_max",
            lang.pick("Максимальная длина", "Maximum length"),
            2000,
        ),
    ] {
        let current = config[field].as_u64().unwrap_or(initial);
        let _ = write!(body, "\n<b>{title}</b>  {}", length_label(current, lang));
        let active = screen == page;
        let dest = if active { "length" } else { screen };
        let suffix = if active { " ⌃" } else { "" };
        rows.push(vec![button(
            &format!("📏 {title}{suffix}"),
            format!("s:{chat}:{dest}"),
        )]);
        if !active {
            continue;
        }
        let pick = |n: u64| {
            let label = if n == 0 {
                length_label(0, lang)
            } else {
                n.to_string()
            };
            mark(
                button(&label, format!("t:{chat}:{field}.{n}")),
                n == current,
            )
        };
        rows.push(vec![pick(0)]);
        rows.extend(
            length_presets(field)
                .chunks(3)
                .map(|row| row.iter().copied().map(pick).collect()),
        );
        rows.push(vec![button(
            lang.pick("✏️ Ввести число", "✏️ Enter a number"),
            format!("e:{chat}:{field}"),
        )]);
    }
    rows.push(vec![button(
        lang.pick("🔙 Назад", "🔙 Back"),
        format!("s:{chat}:more"),
    )]);
    screen(&body, rows)
}

fn filter_panel(chat: i64, config: &Value, page: &str) -> Value {
    let l = Lang(config["lang"] == "en");
    let (action, delete) = filter_action(config, page);
    let mut rows = sanction_rows(l, chat, action, delete, |key| {
        if key == "delete" {
            format!("{page}Delete")
        } else {
            format!("{page}.{key}")
        }
    });
    let second = page == "words2";
    let (_, field, words) = word_list(config, second);
    let label = if second {
        l.pick("2️⃣ Запрещённые слова", "2️⃣ Blocked words")
    } else {
        l.pick("🔤 Запрещённые слова", "🔤 Blocked words")
    };
    rows.push(vec![
        button(l.pick("➕ Добавить", "➕ Add"), format!("a:{chat}:{field}")),
        button(
            l.pick("➖ Удалить", "➖ Remove"),
            format!("d:{chat}:{field}"),
        ),
    ]);
    rows.push(vec![button(
        l.pick("🔤 Список", "🔤 List"),
        format!("s:{chat}:{page}:list:0"),
    )]);
    if second {
        rows.push(vec![mark(
            button(
                l.pick("Проверять имя и @username", "Check name and @username"),
                format!("t:{chat}:words2Profile"),
            ),
            config["words2Profile"] == true,
        )]);
    } else {
        rows.push(vec![button(
            l.pick("2️⃣ Запрещённые слова", "2️⃣ Blocked words"),
            format!("s:{chat}:words2"),
        )]);
    }
    let description = if second {
        l.pick("У второго списка свои настройки. Можно также проверять имя и часть @username. В кавычках @username должен совпасть целиком.",
            "The second list has its own action. You can also check names and partial @usernames. Put an @username in quotes for an exact match.")
    } else {
        l.pick("Проверяю слова и фразы в сообщениях и подписях. Слово «кот» не совпадёт с «котёнок». Чтобы задать шаблон, нажмите «Добавить».",
            "I check whole words and phrases in messages and captions. “Cat” won’t match “catalog”. Choose Add for pattern examples.")
    };
    let parent = if second { "words" } else { "more" };
    rows.push(vec![button(
        l.pick("🔙 Назад", "🔙 Back"),
        format!("s:{chat}:{parent}"),
    )]);
    screen(
        &format!(
            "<b>{label}</b>\n\n{description}\n\n<b>{}</b>  {}\n<b>{}</b>  {} / 100",
            l.pick("Действие", "Action"),
            status(l, action, delete, true),
            l.pick("Записей", "Entries"),
            words.len()
        ),
        rows,
    )
}

pub fn word_prompt(chat: i64, config: &Value, field: &str, op: &str, examples: bool) -> Value {
    let l = Lang(config["lang"] == "en");
    let add = op == "a";
    let title = if field == "bannedWords2" {
        l.pick("Второй список", "Second list")
    } else {
        l.pick("Первый список", "First list")
    };
    let body = if add {
        l.pick(
            "Пришлите слова и фразы, по одной записи в строке или через запятую. В списке помещается 100 записей, в каждой до 100 символов. Регистр не важен.",
            "Send words or phrases, one per line or separated by commas. Each list holds 100 entries of up to 100 characters each. Case doesn’t matter.",
        )
    } else {
        l.pick(
            "Скопируйте из списка записи для удаления. Сохраните кавычки и знаки шаблона. Каждую запись можно отправить с новой строки.",
            "Copy the entries to remove, including quotes and pattern symbols. You can send several entries on separate lines.",
        )
    };
    let mut body = format!("🔤 <b>{title}</b>\n\n{body}");
    if add && examples {
        body.push_str(l.pick(
            "\n\n<b>Как работают шаблоны</b>\n\n<code>приз</code> — отдельное слово. «Приз!» подойдёт, «призёр» не подойдёт.\n\n<code>он(*)лайн</code> — между частями может быть что угодно, даже пробелы или пустая строка. Подойдут «онлайн» и «он лайн».\n\n<code>рек(+)ма</code> — хотя бы один символ без пробелов. Подойдёт «реклама».\n\n<code>бонус &amp;&amp; карта</code> — оба слова в любом порядке. Так можно связать и больше слов.\n\n<code>\"добрый день\"</code> — всё сообщение должно совпасть с фразой в кавычках.",
            "\n\n<b>How patterns work</b>\n\n<code>cat</code> matches a whole word, such as “cat!”, but skips “catalog”.\n\n<code>on(*)line</code> allows any gap, even spaces or no gap. It matches “online” and “on line”.\n\n<code>pr(+)ze</code> needs at least one non-space character in the gap. It matches “prize”.\n\n<code>bonus &amp;&amp; card</code> requires both words, in any order. You can include more words.\n\n<code>\"good morning\"</code> must match the entire message.",
        ));
    }
    body.push_str(l.pick("\n\nДля отмены — /cancel.", "\n\nUse /cancel to stop."));
    let mut rows = Rows::new();
    if add {
        let (label, key) = if examples {
            (l.pick("Скрыть примеры", "Hide examples"), "short")
        } else {
            (
                l.pick("🔎 Как работают шаблоны", "🔎 How patterns work"),
                "examples",
            )
        };
        rows.push(vec![button(label, format!("wordhelp:{chat}:{key}"))]);
    }
    rows.push(vec![button(
        l.pick("✖️ Отмена", "✖️ Cancel"),
        format!("wordhelp:{chat}:cancel"),
    )]);
    screen(&body, rows)
}

fn list_panel(chat: i64, config: &Value, second: bool, index: usize) -> Value {
    // At most 12 phrases of 100 characters, even for non-BMP text.
    const LIMIT: usize = 12;
    let (page, _, words) = word_list(config, second);
    let l = Lang(config["lang"] == "en");
    let icon = if second { "2️⃣" } else { "🔤" };
    let mut body = format!(
        "{icon} <b>{}</b>\n",
        l.pick("Запрещённые слова · Список", "Blocked words · List")
    );
    let pages = words.len().div_ceil(LIMIT).max(1);
    let index = index.min(pages - 1);
    let mut rows = Rows::new();
    if words.is_empty() {
        body.push_str(l.pick("\nСписок пуст.", "\nThe list is empty."));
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
    rows.push(vec![button(
        l.pick("🔙 Назад", "🔙 Back"),
        format!("s:{chat}:{page}"),
    )]);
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
        "<b>Сообщения от имени каналов</b>\n\nКогда участник пишет от имени канала, Telegram показывает канал вместо личного профиля. Здесь можно запретить такие сообщения и сделать исключения для доверенных каналов.\n\n{impact}\n\n<b>Статус:</b> {state}\n<b>Удалять сообщения:</b> {removal}\n<b>Исключений:</b> {exceptions}"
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
                button("☀️ Исключения", format!("trust:{chat}:s.page.0")),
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
    if matches!(page, "length" | "length_min" | "length_max") {
        return Some(length_panel(chat, config, page));
    }
    if config["lang"] == "en" {
        return None;
    }
    match page {
        "words" | "words2" => return Some(filter_panel(chat, config, page)),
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
        || (config["lang"] == "en"
            && !key.starts_with("media:")
            && !key.starts_with("alphabet:")
            && !key.starts_with("length.")
            && key != "lengthDelete")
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
    fn length_choices_are_independent_and_share_validation_with_the_editor() {
        let cfg = json!({"length":"off","lengthDelete":true,"maxLength":120,"minLength":20});
        for (page, field, choices) in [
            (
                "length_min",
                "minLength",
                [5, 10, 20, 25, 50, 100, 200, 400, 800, 1000, 1500, 2000],
            ),
            (
                "length_max",
                "maxLength",
                [
                    50, 100, 150, 200, 400, 800, 1000, 1500, 2000, 2500, 3000, 4000,
                ],
            ),
        ] {
            let view = render(-21, &cfg, page).unwrap();
            let buttons: Vec<_> = view["reply_markup"]["inline_keyboard"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|r| r.as_array().unwrap())
                .collect();
            for n in std::iter::once(0).chain(choices) {
                let key = format!("{field}.{n}");
                let b = buttons
                    .iter()
                    .find(|b| b["callback_data"] == format!("t:-21:{key}"))
                    .unwrap();
                assert_eq!(b["style"] == "success", cfg[field] == n);
                let changed = super::super::change(&cfg, &key, None);
                let edited = super::super::change(&cfg, field, Some(&n.to_string()));
                assert_eq!(changed, edited);
                assert_eq!(changed.is_ok(), field == "maxLength" || n <= 120);
            }
            assert!(
                buttons
                    .iter()
                    .any(|b| b["callback_data"] == format!("e:-21:{field}"))
            );
            assert!(super::super::change(&cfg, &format!("{field}.15"), None).is_err());
            assert!(super::super::change(&cfg, field, Some("4097")).is_err());
        }
        let (cfg, page) = super::super::change(&cfg, "maxLength.0", None).unwrap();
        assert_eq!(page, "length");
        assert!(evaluate_message(&cfg, json!({"text":"💬".repeat(4096)})).is_null());
        assert_eq!(
            evaluate_message(&cfg, json!({"text":"коротко"}))["action"],
            "delete"
        );
        let (cfg, _) = super::super::change(&cfg, "minLength", Some("2500")).unwrap();
        assert!(super::super::change(&cfg, "maxLength.2000", None).is_err());
        let (cfg, _) = super::super::change(&cfg, "minLength.0", None).unwrap();
        assert!(evaluate_message(&cfg, json!({"caption":"x"})).is_null());
        assert_eq!(cfg["lengthDelete"], true);
        assert!(super::super::change(&json!({}), "maxLength.50", None).is_ok());
        assert!(super::super::change(&json!({}), "minLength.0", None).is_ok());
        assert_eq!(length_label(1, Lang(false)), "1 символ");
        assert_eq!(length_label(22, Lang(false)), "22 символа");
        assert_eq!(length_label(12, Lang(false)), "12 символов");
    }

    #[test]
    fn length_uses_characters_and_independent_deletion() {
        let panel = render(-21, &json!({}), "length").unwrap();
        let rows = &panel["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][0]["style"], "success");
        assert_eq!(rows[2][0]["text"], "🗑 Удалять сообщения ✖️");
        assert_eq!(rows[3][0]["callback_data"], "s:-21:length_min");
        assert_eq!(rows[4][0]["callback_data"], "s:-21:length_max");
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
        let page = super::super::night_panel::render(-6, &cfg, "night").unwrap();
        let rows = &page["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][0]["callback_data"], "t:-6:night.off");
        assert_eq!(rows[0][0]["style"], "success");
        assert_eq!(rows[0][1]["callback_data"], "t:-6:night.delete");
        assert_eq!(rows[2][0]["callback_data"], "s:-6:timezone");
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
        assert_eq!(rows[3][1]["callback_data"], "trust:-9:s.page.0");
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
                .matches("фильтр Выкл")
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
                            .contains("filter 🔇 Mute + 🗑 Delete")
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
                .contains("filter 🔇 Mute")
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
        assert!(
            render(-1, &json!({"lang":"en"}), "length").unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("Message length")
        );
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
