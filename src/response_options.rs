//! Settings for a named command or phrase. Keep the primary text in
//! the original map so existing aliases and pre-upgrade groups keep working.
use super::{BAD_FORM, PAGE, button, key_name, page, preview, update};
use serde_json::{Value, json};
use std::fmt::Write;
use std::hash::{DefaultHasher, Hash, Hasher};

pub const MAX_REPLIES: usize = 5;

fn tag(id: &str) -> Option<&'static str> {
    match id {
        "custom" => Some("c"),
        "replies" => Some("r"),
        _ => None,
    }
}

pub fn path(cfg: &Value, id: &str, name: &str) -> Option<String> {
    let tag = tag(id)?;
    let value = cfg[id][name].as_str()?;
    let mut revision = DefaultHasher::new();
    (id, name, value, &cfg["responseOptions"][id][name]).hash(&mut revision);
    Some(format!("resp.{tag}.{:016x}", revision.finish()))
}

pub fn resolve<'a>(cfg: &'a Value, key: &str) -> Option<(&'static str, &'a str)> {
    let id = match key.split('.').nth(1)? {
        "c" => "custom",
        "r" => "replies",
        _ => return None,
    };
    if key.len() != 23 || !key.starts_with("resp.") {
        return None;
    }
    cfg[id]
        .as_object()?
        .keys()
        .find(|k| path(cfg, id, k).as_deref() == Some(key))
        .map(|k| (id, k.as_str()))
}

fn option<'a>(cfg: &'a Value, id: &str, name: &str) -> &'a Value {
    &cfg["responseOptions"][id][name]
}

pub fn variants(cfg: &Value, id: &str, name: &str) -> Vec<Value> {
    let Some(value) = cfg[id][name].as_str() else {
        return vec![];
    };
    let opts = option(cfg, id, name);
    let primary = json!({"text":value,"media":opts["media"],"entities":opts["entities"],"buttons":opts["buttons"]});
    std::iter::once(primary)
        .chain(opts["extra"].as_array().into_iter().flatten().cloned())
        .take(MAX_REPLIES)
        .collect()
}

pub fn render(group: i64, cfg: &Value, key: &str) -> Option<Value> {
    let (base, op) = if let Some((head, op)) = key.split_once(':') {
        (head, op)
    } else {
        (key, "")
    };
    let (id, name) = resolve(cfg, base)?;
    let opts = option(cfg, id, name);
    let prefix = if id == "custom" { "/" } else { "" };
    let title = format!("{prefix}{}", preview(name, 100));
    let go = |action: &str, tail: &str, label: &str| {
        button(group, action, &format!("{base}:{tail}"), label)
    };
    let back = || vec![button(group, "s", base, "🔙 Назад")];
    let entries = variants(cfg, id, name);
    let at = cfg[id]
        .as_object()?
        .keys()
        .position(|k| k == name)
        .unwrap_or(0)
        / PAGE;
    if op == "confirm" {
        return Some(page(
            &format!("🗑 Удалить <b>{title}</b> и все варианты ответа?"),
            vec![vec![go("t", "delete", "🗑 Удалить")], back()],
        ));
    }
    if let Some(value) = op.strip_prefix("item.") {
        let n = value.parse::<usize>().ok()?;
        let item = entries.get(n)?;
        let mut body = format!(
            "💬 <b>{title}</b> · Ответ {}\n\n{}",
            n + 1,
            preview(item["text"].as_str().unwrap_or(""), 800)
        );
        if let Some(media) = item["media"]["type"].as_str() {
            let _ = write!(body, "\n\n📎 Вложение · {}", preview(media, 30));
        }
        let count = item["buttons"].as_array().map_or(0, |r| {
            r.iter()
                .flat_map(|r| r.as_array().into_iter().flatten())
                .count()
        });
        if count > 0 {
            let _ = write!(body, "\n🔗 Кнопок · {count}");
        }
        let mut rows = vec![
            vec![go("e", &format!("edit.{n}"), "✏️ Заменить сообщение")],
            vec![
                go("e", &format!("buttons.{n}"), "🔗 Кнопки"),
                go("preview", &format!("show.{n}"), "👁 Посмотреть"),
            ],
        ];
        if entries.len() > 1 {
            rows.push(vec![go("s", &format!("remove.{n}"), "🗑 Удалить ответ")]);
        }
        rows.push(back());
        return Some(page(&body, rows));
    }
    if let Some(n) = op
        .strip_prefix("remove.")
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n < entries.len() && entries.len() > 1)
    {
        return Some(page(
            &format!("Убрать ответ №{} у <b>{title}</b>?", n + 1),
            vec![
                vec![go("t", &format!("drop.{n}"), "🗑 Удалить ответ")],
                back(),
            ],
        ));
    }
    if !op.is_empty() {
        return None;
    }
    let body = format!(
        "💬 <b>{title}</b>\n\nВыберите, кому и куда отправлять ответ. Можно сохранить до {MAX_REPLIES} вариантов. Нажмите на сообщение, чтобы изменить текст, вложение или кнопки."
    );
    let toggle = |key: &str, on: &str, off: &str| {
        vec![go("t", key, if opts[key] == true { on } else { off })]
    };
    let mut rows = vec![
        toggle("private", "💌 Куда · В личку", "👥 Куда · В группу"),
        toggle(
            "staff",
            "👮 Кто вызывает · Команда группы",
            "👤 Кто вызывает · Все",
        ),
    ];
    if id == "replies" {
        let which = match opts["match"].as_str() {
            Some("word") => "Отдельные слова",
            Some("contains") => "Часть текста",
            _ => "Точное совпадение",
        };
        rows.push(vec![go("t", "match", &format!("🔎 {which}"))]);
    }
    let next = opts["then"]
        .as_str()
        .map(|s| format!("/{s}"))
        .unwrap_or_else(|| "нет".into());
    let cooldown = opts["cooldown"]
        .as_i64()
        .filter(|s| *s > 0)
        .map(|s| format!("{s} сек."))
        .unwrap_or_else(|| "нет".into());
    rows.push(vec![go(
        "e",
        "then",
        &format!("🔗 Следующая команда · {next}"),
    )]);
    rows.push(vec![go(
        "e",
        "cooldown",
        &format!("⏱ Пауза между вызовами · {cooldown}"),
    )]);
    if entries.len() > 1 {
        rows.push(toggle(
            "random",
            "🔀 Один случайный ответ",
            "📚 Все ответы по порядку",
        ));
    }
    for (n, item) in entries.iter().enumerate() {
        let raw = item["text"]
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or("Вложение");
        let text = raw
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(40)
            .collect::<String>();
        rows.push(vec![go(
            "s",
            &format!("item.{n}"),
            &format!("{}. {text}", n + 1),
        )]);
    }
    if entries.len() < MAX_REPLIES {
        rows.push(vec![go("e", "append", "➕ Добавить ответ")]);
    }
    rows.push(vec![go("s", "confirm", "🗑 Удалить запись")]);
    rows.push(vec![button(
        group,
        "s",
        &format!("bind_{id}_list_{at}"),
        "🔙 К списку",
    )]);
    Some(page(&body, rows))
}

pub fn prompt(cfg: &Value, key: &str) -> Option<String> {
    let (base, op) = key.split_once(':')?;
    resolve(cfg, base)?;
    let body = if op == "then" {
        "Пришлите имя ещё одной персональной команды, например /faq. Бот отправит её после текущего ответа, сохранив ограничения доступа. В цепочке может быть до пяти записей. Чтобы убрать связь, отправьте «-»."
    } else if op == "cooldown" {
        "Укажите паузу для одного участника от 30 секунд до суток. Например, 5м. Чтобы отключить паузу, отправьте 0."
    } else if op == "append" || op.starts_with("edit.") {
        "Пришлите новое сообщение. Подойдут текст с оформлением Telegram или HTML, статья, фото, видео, GIF, документ, аудио или голосовое сообщение. Текст под медиа станет подписью."
    } else if op.starts_with("buttons.") {
        "Пришлите кнопки по образцу. Каждая строка задаёт новый ряд.\n\nСайт - https://example.org\nПодсказка - popup:Откройте /rules | Убрать - del\n\nПодсказка видна только нажавшему и вмещает до 200 символов. Убрать ответ может вызвавший его участник или администратор с правом удаления. Чтобы очистить кнопки, отправьте «-»."
    } else {
        return None;
    };
    Some(format!("{body}\n\n/cancel для отмены."))
}

fn save_entries(cfg: &mut Value, id: &str, name: &str, entries: &[Value]) {
    let first = &entries[0];
    cfg[id][name] = first["text"].clone();
    let options = &mut cfg["responseOptions"][id][name];
    for key in ["entities", "media", "buttons"] {
        options[key] = first[key].clone();
    }
    options["extra"] = json!(&entries[1..]);
}

fn valid(item: &Value) -> bool {
    item["text"].as_str().is_some_and(|s| {
        s.encode_utf16().count() <= 4096
            && (!s.trim().is_empty() || item["media"]["file_id"].is_string())
    })
}

/// Mutations target a content revision, not an array index from an old menu.
pub fn modify(cfg: &Value, key: &str, content: Option<&Value>) -> Result<(Value, String), String> {
    let (base, op) = key.split_once(':').ok_or(BAD_FORM)?;
    let (id, name) = resolve(cfg, base).ok_or(BAD_FORM)?;
    let mut result = cfg.clone();
    let mut entries = variants(cfg, id, name);
    let mut show = None;
    match (op, content) {
        ("delete", None) => return update(cfg, id, "remove", Some(name)),
        ("match", None) if id == "replies" => {
            result["responseOptions"][id][name]["match"] =
                json!(match option(cfg, id, name)["match"].as_str() {
                    Some("word") => "contains",
                    Some("contains") => "exact",
                    _ => "word",
                });
        }
        ("then", Some(item)) => super::response_chain::set_link(&mut result, id, name, item)?,
        ("cooldown", Some(item)) => {
            let value = item["text"]
                .as_str()
                .and_then(crate::commands::duration_seconds)
                .filter(|s| *s <= 86400)
                .ok_or("Укажите время от 30 секунд до суток или 0.")?;
            result["responseOptions"][id][name]["cooldown"] = json!(value);
        }
        ("private" | "staff" | "random", None) => {
            result["responseOptions"][id][name][op] = json!(option(cfg, id, name)[op] != true);
        }
        ("append", Some(item)) if entries.len() < MAX_REPLIES && valid(item) => {
            show = Some(entries.len());
            entries.push(item.clone());
            save_entries(&mut result, id, name, &entries);
        }
        _ => {
            let (action, n) = op.split_once('.').ok_or(BAD_FORM)?;
            let n = n
                .parse::<usize>()
                .ok()
                .filter(|v| *v < entries.len())
                .ok_or(BAD_FORM)?;
            match (action, content) {
                ("edit", Some(item)) if valid(item) => {
                    let buttons = entries[n]["buttons"].clone();
                    entries[n] = item.clone();
                    entries[n]["buttons"] = buttons;
                    show = Some(n);
                }
                ("buttons", Some(data)) if data.is_array() => {
                    entries[n]["buttons"] = data.clone();
                    show = Some(n);
                }
                ("drop", None) if entries.len() > 1 => {
                    entries.remove(n);
                }
                _ => return Err(BAD_FORM.into()),
            }
            save_entries(&mut result, id, name, &entries);
        }
    }
    let mut next = path(&result, id, name).ok_or(BAD_FORM)?;
    if let Some(n) = show {
        let _ = write!(next, ":item.{n}");
    }
    Ok((result, next))
}

pub fn set_primary(
    cfg: &Value,
    id: &str,
    input: &str,
    item: &Value,
) -> Result<(Value, String), String> {
    if tag(id).is_none() || !valid(item) {
        return Err("Укажите текст или прикрепите медиа.".into());
    }
    let name = key_name(id, input)?;
    let (mut out, _) = update(cfg, id, "add", Some(&format!("{input} = …")))?;
    let mut list = variants(cfg, id, &name);
    let mut first = item.clone();
    if let Some(old) = list.first() {
        first["buttons"] = old["buttons"].clone();
    }
    if list.is_empty() {
        list.push(first);
    } else {
        list[0] = first;
    }
    if !option(cfg, id, &name).is_null() {
        out["responseOptions"][id][&name] = option(cfg, id, &name).clone();
    }
    save_entries(&mut out, id, &name, &list);
    let next = path(&out, id, &name).ok_or(BAD_FORM)?;
    Ok((out, next))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_keep_access_settings_and_reject_stale_or_ambiguous_rows() {
        let item =
            json!({"text":"Здравствуйте","entities":[{"type":"bold","offset":0,"length":4}]});
        let (cfg, old) = set_primary(&json!({}), "custom", "/h", &item).unwrap();
        let (cfg, key) = modify(&cfg, &format!("{old}:staff"), None).unwrap();
        assert!(modify(&cfg, &format!("{old}:delete"), None).is_err());
        let (cfg, _) = modify(
            &cfg,
            &format!("{key}:append"),
            Some(&json!({"text":"Вариант"})),
        )
        .unwrap();
        let (cfg, base) = set_primary(&cfg, "custom", "h", &json!({"text":"Первый"})).unwrap();
        assert_eq!(variants(&cfg, "custom", "h")[1]["text"], "Вариант");
        assert_eq!(cfg["responseOptions"]["custom"]["h"]["staff"], true);
        let (cfg, base) = modify(&cfg, &format!("{base}:drop.0"), None).unwrap();
        assert_eq!(cfg["custom"]["h"], "Вариант");
        assert!(modify(&cfg, &format!("{base}:drop.0"), None).is_err());
        let (cfg, _) = modify(&cfg, &format!("{base}:delete"), None).unwrap();
        assert!(cfg["custom"]["h"].is_null());
        assert!(cfg["responseOptions"]["custom"]["h"].is_null());
    }

    #[test]
    fn arbitrarily_long_names_fit_all_keyboards_without_using_the_name_as_a_callback() {
        let name = "ф".repeat(200);
        let (mut cfg, _) = set_primary(
            &json!({}),
            "replies",
            &name,
            &json!({"text":"<&>".repeat(1200)}),
        )
        .unwrap();
        for n in 1..MAX_REPLIES {
            let base = path(&cfg, "replies", &name).unwrap();
            cfg = modify(
                &cfg,
                &format!("{base}:append"),
                Some(&json!({"text":n.to_string()})),
            )
            .unwrap()
            .0;
        }
        let base = path(&cfg, "replies", &name).unwrap();
        assert!(
            modify(
                &cfg,
                &format!("{base}:append"),
                Some(&json!({"text":"ещё"}))
            )
            .is_err()
        );
        for suffix in ["", ":item.0", ":item.4", ":confirm", ":remove.3"] {
            let page = render(-1001234567891234, &cfg, &format!("{base}{suffix}")).unwrap();
            for btn in page["reply_markup"]["inline_keyboard"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|r| r.as_array().unwrap())
            {
                let data = btn["callback_data"].as_str().unwrap();
                assert!(!data.contains(&name) && data.len() <= 64, "{data}");
            }
        }
    }
}
