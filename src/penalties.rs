//! Overrides are sparse. A missing entry inherits the category or group value,
//! while an explicit zero always means no expiry.
use super::{Lang, button, content_panels, escape, find, screen};
use serde_json::{Value, json};

const RULES: &[&str] = &[
    "flood",
    "links",
    "telegram",
    "forward",
    "quote",
    "checks",
    "surname",
    "avatar",
    "subscription",
    "nameFilter",
    "spamName",
    "checkInvite",
    "block",
    "repeated",
    "alphabet",
    "media",
    "porn",
    "mentions",
    "length",
    "words",
    "words2",
    "channel",
];

fn info(key: &str, lang: Lang) -> Option<(String, String)> {
    if let Some((category, variant)) = key.split_once(':') {
        if category == "nameFilter" {
            return super::checks_panel::penalty_info(variant, lang);
        }
        if matches!(category, "forward" | "quote") {
            return super::forwarding::penalty_info(category, variant, lang);
        }
        return content_panels::penalty_info(category, variant, lang);
    }
    if !RULES.contains(&key) {
        return None;
    }
    let field = find(key)?;
    let title = match key {
        "flood" => lang.pick("🗣 Антифлуд", "🗣 Anti-flood"),
        "words" => lang.pick("🔤 Запрещённые слова", "🔤 Banned words"),
        "words2" => lang.pick("2️⃣ Второй список слов", "2️⃣ Second word list"),
        "length" => lang.pick("📏 Длина сообщения", "📏 Message length"),
        "mentions" => lang.pick("🛎 Упоминания", "🛎 Mentions"),
        "media" => lang.pick("📸 Медиа", "📸 Media"),
        "alphabet" => lang.pick("🕉 Алфавиты", "🕉 Alphabets"),
        "porn" => lang.pick("🔞 Фильтр 18+", "🔞 Adult content"),
        _ => lang.pick(field.ru, field.en),
    };
    let back = match key {
        "channel" if !lang.0 => "hidden".to_owned(),
        "mentions" => "mention_filter".to_owned(),
        _ if matches!(field.page, "spam" | "checks" | "block") => format!("action_{key}"),
        _ => field.page.into(),
    };
    Some((title.into(), back))
}

fn scoped<'a>(cfg: &'a Value, scope: &str, name: &str) -> &'a Value {
    let specific = &cfg["penalties"][scope][name];
    if specific.is_null()
        && let Some((parent, _)) = scope.split_once(':')
    {
        return &cfg["penalties"][parent][name];
    }
    specific
}

pub(super) fn duration(cfg: &Value, scope: &str, action: &str) -> i64 {
    let valid = |value: &Value| {
        value
            .as_i64()
            .filter(|v| *v == 0 || (30..=31_536_000).contains(v))
    };
    valid(scoped(cfg, scope, action)).unwrap_or_else(|| {
        if action == "warn" {
            valid(&cfg["autoWarnDuration"]).unwrap_or(0)
        } else {
            valid(&cfg["duration"]).unwrap_or(3600)
        }
    })
}

pub(crate) fn apply(cfg: &Value, hit: &mut Value, kind: &str) {
    let rule = hit["rule"].as_str().unwrap_or_default();
    let scope = if kind.is_empty() {
        rule.to_string()
    } else {
        format!("{rule}:{kind}")
    };
    let action = hit["action"].as_str().unwrap_or_default();
    hit["seconds"] = json!(duration(cfg, &scope, action));
    if let Some(reason) = scoped(cfg, &scope, "reason")
        .as_str()
        .filter(|r| !r.is_empty())
    {
        hit["reason"] = json!(reason);
    }
    hit["silent"] = json!(
        scoped(cfg, &scope, "silent")
            .as_bool()
            .unwrap_or(cfg["silent"] == true)
    );
}

/// Return the effective duration, visibility and reason through the same
/// override path as a real moderation decision. Never evaluate a live user.
pub fn penalty_example(cfg: &Value, scope: &str, action: &str) -> Option<Value> {
    info(scope, Lang(false))?;
    if scope == "channel" || !matches!(action, "mute" | "ban" | "warn" | "kick") {
        return None;
    }
    let (rule, variant) = scope.split_once(':').unwrap_or((scope, ""));
    let reason = if rule == "length" && cfg["maxLength"] == 0 {
        "Сообщение слишком короткое"
    } else {
        crate::engine::filter_reason(rule)
    };
    let mut hit = json!({"rule":rule,"action":action,"reason":reason});
    apply(cfg, &mut hit, variant);
    Some(hit)
}

pub(super) fn short(seconds: i64, l: Lang) -> String {
    if seconds == 0 {
        return l.pick("бессрочно", "forever").into();
    }
    for (n, ru, en) in [
        (86400, "дн.", "d"),
        (3600, "ч", "h"),
        (60, "мин", "m"),
        (1, "сек", "s"),
    ] {
        if seconds % n == 0 {
            return format!("{} {}", seconds / n, l.pick(ru, en));
        }
    }
    unreachable!()
}

pub(super) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    let scope = page.strip_prefix("penalty:")?;
    let l = Lang(cfg["lang"] == "en");
    let (title, back) = info(scope, l)?;
    let mut rows = Vec::new();
    let btn = |label: &str, op: &str, name: &str| {
        button(label, format!("{op}:{group}:period:{scope}:{name}"))
    };
    for (key, ru, en) in [
        ("warn", "❕ Предупреждение", "❕ Warning"),
        ("mute", "🔇 Мут", "🔇 Mute"),
        ("ban", "🚷 Бан", "🚷 Ban"),
    ] {
        let inherited = if cfg["penalties"][scope][key].is_null() {
            l.pick(" · по умолчанию", " · default")
        } else {
            ""
        };
        let caption = format!(
            "{} · {}{inherited}",
            l.pick(ru, en),
            short(duration(cfg, scope, key), l)
        );
        rows.push(vec![btn(&caption, "e", key)]);
    }
    let is_silent = scoped(cfg, scope, "silent")
        .as_bool()
        .unwrap_or(cfg["silent"] == true);
    let status = if is_silent { "❌" } else { "✅" };
    rows.push(vec![btn(
        &format!("{status} {}", l.pick("Ответ в группе", "Notify the group")),
        "t",
        "silent",
    )]);
    rows.push(vec![btn(
        l.pick("📝 Причина наказания", "📝 Reason"),
        "e",
        "reason",
    )]);
    if scope != "channel" {
        rows.push(vec![button(
            l.pick("🧪 Посмотреть пример ответа", "🧪 Preview a reply"),
            format!("s:{group}:ex:mute:{scope}"),
        )]);
    }
    rows.push(vec![btn(
        l.pick("↺ Вернуть общие настройки", "↺ Restore defaults"),
        "t",
        "reset",
    )]);
    rows.push(vec![button(
        l.pick("🔙 Назад", "🔙 Back"),
        format!("s:{group}:{back}"),
    )]);
    let reason = scoped(cfg, scope, "reason")
        .as_str()
        .unwrap_or(l.pick("Стандартная", "Default"));
    let body=format!("🕒 <b>{title}</b>\n\n{}\n\n<b>{}</b> {}",l.pick(
        "Сроки относятся только к этому фильтру. Выберите наказание, чтобы задать срок. Само действие выбирается на предыдущей странице.",
        "These durations apply to this filter only. Select a penalty to set its duration. Choose the active action on the previous screen."),
        l.pick("Причина:","Reason:"),escape(reason));
    Some(screen(&body, rows))
}

pub(super) fn decorate(mut view: Value, group: i64, cfg: &Value, page: &str) -> Value {
    let key = match page {
        "words" | "words2" | "length" | "flood" | "porn" | "mentions" | "alphabet" => page,
        "hidden" => "channel",
        _ if page.starts_with("nameFilter:")
            || page.starts_with("alphabet:")
            || page.starts_with("forward:")
            || page.starts_with("quote:") =>
        {
            page
        }
        _ => page.strip_prefix("action_").unwrap_or(""),
    };
    if info(key, Lang(false)).is_some()
        && let Some(rows) = view["reply_markup"]["inline_keyboard"].as_array_mut()
    {
        let label = Lang(cfg["lang"] == "en")
            .pick("🕒 Сроки и ответ бота", "🕒 Durations and notification");
        rows.insert(
            rows.len().saturating_sub(1),
            json!([button(label, format!("s:{group}:penalty:{key}"))]),
        );
    }
    view
}

pub(super) fn prompt(key: &str, cfg: &Value) -> Option<String> {
    let (scope, operation) = key.strip_prefix("period:")?.rsplit_once(':')?;
    let l = Lang(cfg["lang"] == "en");
    let (title, _) = info(scope, l)?;
    let hint=match operation{
        "warn"|"mute"|"ban"=>l.pick("Укажите срок от 30 секунд до 365 дней, например 15м или 2ч 30м. Отправьте 0 для бессрочного действия или «-» для общего срока.",
            "Set a duration between 30 seconds and 365 days, e.g. 15m or 2h 30m. Use 0 for no expiry or - for the default."),
        "reason"=>l.pick("Пришлите причину до 250 символов. Для возврата к стандартной причине отправьте «-».","Send a reason of up to 250 characters. Send - to restore the default."),
        _=>return None,
    };
    Some(format!("{title}\n\n{hint}\n\n/cancel"))
}

pub(super) fn change(
    cfg: &Value,
    key: &str,
    value: Option<&str>,
) -> Result<(Value, String), String> {
    let bad = "Откройте настройки наказания заново.";
    let (scope, operation) = key
        .strip_prefix("period:")
        .and_then(|s| s.rsplit_once(':'))
        .ok_or(bad)?;
    info(scope, Lang(false)).ok_or(bad)?;
    let mut out = cfg.clone();
    if !out.is_object()
        || !(out["penalties"].is_null() || out["penalties"].is_object())
        || !(out["penalties"][scope].is_null() || out["penalties"][scope].is_object())
    {
        return Err(bad.into());
    }
    let target = &mut out["penalties"][scope];
    match (operation, value.map(str::trim)) {
        ("reset", None) => *target = Value::Null,
        ("silent", None) => {
            target["silent"] = json!(
                !scoped(cfg, scope, "silent")
                    .as_bool()
                    .unwrap_or(cfg["silent"] == true)
            )
        }
        ("warn" | "mute" | "ban" | "reason", Some("-")) => target[operation] = Value::Null,
        ("warn" | "mute" | "ban", Some(raw)) => {
            target[operation] = json!(
                crate::commands::duration_seconds(raw)
                    .ok_or("Укажите 0 или срок от 30 секунд до 365 дней.")?
            )
        }
        ("reason", Some(raw)) if (1..=250).contains(&raw.chars().count()) => {
            target[operation] = json!(raw)
        }
        ("reason", Some(_)) => return Err("Укажите от 1 до 250 символов.".into()),
        _ => return Err(bad.into()),
    }
    Ok((out, format!("penalty:{scope}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overrides_are_sparse_and_independent_for_every_media_type() {
        let cfg = json!({
            "duration":300, "autoWarnDuration":7200, "silent":true,
            "penalties":{"media":{"mute":120,"reason":"Все медиа"}}
        });
        let (cfg, page) = change(&cfg, "period:media:photo:mute", Some("0")).unwrap();
        assert_eq!(page, "penalty:media:photo");
        let (cfg, _) = change(&cfg, "period:media:photo:silent", None).unwrap();
        let (cfg, _) = change(&cfg, "period:media:photo:reason", Some("<фото>")).unwrap();
        let notice = |cfg: &Value, kind: &str, action: &str| {
            let mut hit = json!({"rule":"media","action":action,"reason":"Обычная причина"});
            apply(cfg, &mut hit, kind);
            hit
        };
        let photo = notice(&cfg, "photo", "mute");
        assert_eq!(photo["seconds"], 0);
        assert_eq!(photo["silent"], false);
        assert_eq!(photo["reason"], "<фото>");
        assert_eq!(notice(&cfg, "video", "mute")["seconds"], 120);
        assert_eq!(notice(&cfg, "photo", "ban")["seconds"], 300);
        assert_eq!(notice(&cfg, "photo", "warn")["seconds"], 7200);
        let view = render(-1001, &cfg, &page).unwrap();
        assert!(view["text"].as_str().unwrap().contains("&lt;фото&gt;"));
        let (cfg, _) = change(&cfg, "period:media:photo:reset", None).unwrap();
        assert_eq!(notice(&cfg, "photo", "mute"), notice(&cfg, "video", "mute"));
        assert_eq!(notice(&cfg, "photo", "mute")["reason"], "Все медиа");
        assert_eq!(notice(&cfg, "photo", "mute")["silent"], true);
        assert!(change(&cfg, "period:media:missing:mute", Some("10m")).is_err());
        assert!(change(&cfg, "period:links:warn", Some("10s")).is_err());
        assert!(change(&cfg, "period:links:reason", Some(&"я".repeat(251))).is_err());
    }

    #[test]
    fn winning_filter_selects_its_own_policy_even_if_another_rule_deletes() {
        let cfg = json!({"links":"warn","linksDelete":true,
            "mediaRules":{"photo":{"action":"mute","delete":false}},
            "penalties":{"links":{"warn":600},"media":{"mute":900},"media:photo":{"mute":180}}});
        let hit = crate::engine::evaluate(&json!({"config":cfg,
            "message":{"caption":"https://example.org","photo":[{"file_id":"x"}]}}));
        assert_eq!(hit["rule"], "media");
        assert_eq!(hit["action"], "mute");
        assert_eq!(hit["seconds"], 180);
        assert_eq!(hit["delete"], true);
    }
}
