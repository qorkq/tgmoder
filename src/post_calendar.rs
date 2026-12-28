//! A recurring post uses the group's time zone. For an overnight
//! interval, the day of the week is the day on which the interval starts.
use super::{button, dates, exists, screen, slot};
use crate::app::{num, text};
use chrono::{DateTime, NaiveDateTime, NaiveTime, Timelike, Utc};
use serde_json::{Value, json};
use tgmoderator::{
    night::Window,
    zone::{Edge, Zone},
};

const DAY: i64 = 86400;
const DAYS: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
pub(super) const KEYS: [&str; 11] = [
    "repeatTimes",
    "repeatPin",
    "repeatDeleteAfter",
    "repeatMonthDays",
    "repeatDays",
    "repeatWindow",
    "repeatStart",
    "repeatUntil",
    "repeatSilent",
    "repeatReplace",
    "repeatTopic",
];

fn field(key: &str) -> Option<(&'static str, usize)> {
    KEYS.into_iter()
        .find_map(|p| key.strip_prefix(p).and_then(slot).map(|id| (p, id)))
}

pub(super) fn handles(key: &str) -> bool {
    field(key.split('.').next().unwrap_or_default()).is_some()
}

pub(super) fn prompt(key: &str) -> Option<String> {
    if field(key)?.0 == "repeatTimes" {
        return Some("Пришлите время отправки в часовом поясе группы, например «09:30, 13:15, 21:00». Можно указать до 12 отметок. Новый список заменит старый и включит отправку по часам. Состояние самой публикации не изменится. Для отмены — /cancel.".into());
    }
    let instruction = match field(key)?.0 {
        "repeatDeleteAfter" => {
            "Через сколько удалить каждую новую публикацию? Укажите от 1 секунды до 47 часов 59 минут, например «10м» или «2ч 15м». Таймер касается всех частей сообщения, даже если бот его закрепил. Чтобы отменить и уже запущенные таймеры этой публикации, отправьте «0»."
        }
        "repeatMonthDays" => {
            "Пришлите числа месяца через запятую. Подойдут и диапазоны, например «1, 10–15, последний»."
        }
        "repeatWindow" => {
            "Задайте ежедневное время публикаций, например 09:00–18:00 или 22:00–02:00. Ночной интервал относится к дню его начала."
        }
        "repeatStart" => {
            "Пришлите время первой публикации в часовом поясе группы. Укажите ближайшее время в формате ЧЧ:ММ или дату и время в формате ДД.ММ.ГГГГ ЧЧ:ММ."
        }
        "repeatUntil" => {
            "Пришлите дату и время окончания публикаций в часовом поясе группы в формате ДД.ММ.ГГГГ ЧЧ:ММ."
        }
        "repeatTopic" => {
            "Пришлите номер темы форума. Его можно взять из ссылки на сообщение в этой теме. Без настройки используется общая тема уведомлений."
        }
        _ => return None,
    };
    Some(format!(
        "{instruction}\n\nЧтобы убрать ограничение, отправьте «-». Для отмены — /cancel."
    ))
}

fn clock(s: &str) -> Option<i64> {
    let t = NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()?;
    Some(i64::from(t.num_seconds_from_midnight()))
}

fn time(s: &str, zone: &Zone, now: i64, allow_clock: bool) -> Option<i64> {
    if allow_clock && let Some(seconds) = clock(s) {
        let wall = zone.local(now).div_euclid(DAY) * DAY + seconds;
        // A repeated time may still be ahead in today's second occurrence.
        for candidate in [wall, wall + DAY] {
            for edge in [Edge::Start, Edge::End] {
                if let Some(at) = zone.resolve(candidate, edge)
                    && at > now
                {
                    return Some(at);
                }
            }
        }
        return None;
    }
    let wall = NaiveDateTime::parse_from_str(s, "%d.%m.%Y %H:%M")
        .ok()?
        .and_utc()
        .timestamp();
    let edge = if allow_clock { Edge::Start } else { Edge::End };
    let raw = zone.resolve(wall, edge)?;
    // Reject a skipped explicit date rather than silently publishing at another time.
    (raw > now && zone.local(raw) == wall).then_some(raw)
}

fn window(raw: &str) -> Option<(i64, i64)> {
    let (a, b) = raw.split_once(['-', '–', '—'])?;
    let (start, end) = (clock(a)?, clock(b)?);
    (start != end).then_some((start, end))
}

fn hhmm(value: i64) -> String {
    format!("{:02}:{:02}", value / 3600, (value % 3600) / 60)
}

fn day_mask(cfg: &Value, n: usize) -> i64 {
    cfg[format!("repeatDays{n}")]
        .as_i64()
        .filter(|i| (1..=127).contains(i))
        .unwrap_or(127)
}

pub(super) fn change(
    cfg: &Value,
    key: &str,
    value: Option<&str>,
    now: i64,
) -> Result<(Value, String), String> {
    let stale = "Откройте расписание заново.";
    let (base, arg) = key.split_once('.').unwrap_or((key, ""));
    let (prefix, n) = field(base).filter(|(_, n)| exists(cfg, *n)).ok_or(stale)?;
    let mut next = cfg.clone();
    match (prefix, arg, value.map(str::trim)) {
        ("repeatTimes", action, raw) => return super::times::change(cfg, n, action, raw),
        ("repeatMonthDays", action, raw) => {
            let mask = dates::update(dates::mask(cfg, n), action, raw)?;
            if mask == dates::ALL {
                next.as_object_mut().ok_or(stale)?.remove(base);
            } else {
                next[base] = json!(mask);
            }
            return Ok((next, format!("repeat_dates_{n}")));
        }
        ("repeatDays", action, None) => {
            let days = day_mask(cfg, n);
            let mask = match action {
                "all" => 127,
                "weekdays" => 31,
                "weekend" => 96,
                a => days ^ (1 << a.parse::<u32>().ok().filter(|d| *d < 7).ok_or(stale)?),
            };
            if mask == 0 {
                return Err("Выберите хотя бы один день недели.".into());
            }
            next[base] = json!(mask);
        }
        ("repeatDeleteAfter", "", Some(raw)) => {
            let time = if raw == "-" {
                0
            } else {
                tgmoderator::commands::timer_seconds(raw)
                    .filter(|t| *t <= 172740)
                    .ok_or(
                        "Укажите задержку до 47 ч 59 мин, например «30м», или «0» для отключения.",
                    )?
            };
            next[base] = json!(time);
        }
        ("repeatSilent" | "repeatReplace" | "repeatPin", "", None) => {
            next[base] = json!(cfg[base] != true)
        }
        ("repeatStart" | "repeatUntil" | "repeatWindow" | "repeatTopic", "", Some("-")) => {
            next.as_object_mut().ok_or(stale)?.remove(base);
        }
        ("repeatWindow", "", Some(raw)) => {
            let (start, end) =
                window(raw).ok_or("Укажите две разные границы, например 09:00–18:00.")?;
            next[base] = json!(format!("{}–{}", hhmm(start), hhmm(end)));
        }
        ("repeatTopic", "", Some(raw)) => {
            let id = raw
                .parse::<i32>()
                .ok()
                .filter(|i| *i > 0)
                .ok_or("Укажите положительный номер темы или «-».")?;
            next[base] = json!(id);
        }
        ("repeatStart" | "repeatUntil", "", Some(raw)) => {
            let at = time(raw, &Zone::from(cfg), now, prefix == "repeatStart")
                .ok_or("Укажите дату в будущем в формате ДД.ММ.ГГГГ ЧЧ:ММ. Время должно существовать в часовом поясе группы.")?;
            next[base] = json!(at);
            let start = num(&next[format!("repeatStart{n}")]);
            let until = num(&next[format!("repeatUntil{n}")]);
            if until > 0 && start >= until {
                return Err("Начало должно быть раньше окончания.".into());
            }
        }
        _ => return Err(stale.into()),
    }
    Ok((next, format!("repeat_calendar_{n}")))
}

pub(super) fn signature(cfg: &Value, n: usize) -> Value {
    let days = day_mask(cfg, n);
    let window = &cfg[format!("repeatWindow{n}")];
    let start = &cfg[format!("repeatStart{n}")];
    let until = &cfg[format!("repeatUntil{n}")];
    let dates = dates::mask(cfg, n);
    if super::mode(cfg, n) == "clock" {
        return json!([
            days,
            window,
            start,
            until,
            Zone::from(cfg).signature(),
            dates,
            cfg[format!("repeatTimes{n}")]
        ]);
    }
    if dates != dates::ALL {
        return json!([
            days,
            window,
            start,
            until,
            Zone::from(cfg).signature(),
            dates
        ]);
    }
    if days == 127 && window.is_null() && start.is_null() && until.is_null() {
        return Value::Null;
    }
    json!([days, window, start, until, Zone::from(cfg).signature()])
}

pub(super) fn hours(cfg: &Value, n: usize) -> Window {
    let (start, end) = window(text(&cfg[format!("repeatWindow{n}")])).unwrap_or((0, DAY));
    Window {
        start,
        end,
        days: day_mask(cfg, n),
        zone: Zone::from(cfg),
    }
}

pub(super) fn active_at(cfg: &Value, n: usize, at: i64) -> bool {
    let until = num(&cfg[format!("repeatUntil{n}")]);
    at >= num(&cfg[format!("repeatStart{n}")])
        && (until == 0 || at < until)
        && dates::contains(&hours(cfg, n), dates::mask(cfg, n), at)
}

/// First permitted second at or after the proposed instant.
pub(super) fn opening(cfg: &Value, n: usize, at: i64) -> Option<i64> {
    let at = at.max(num(&cfg[format!("repeatStart{n}")]));
    let until = num(&cfg[format!("repeatUntil{n}")]);
    if until > 0 && at >= until {
        return None;
    }
    dates::opening(&hours(cfg, n), dates::mask(cfg, n), at, until)
}

pub(super) fn next(cfg: &Value, n: usize, now: i64, step: i64) -> i64 {
    let start = num(&cfg[format!("repeatStart{n}")]);
    let due = if start > now {
        start
    } else if start > 0 {
        start + ((now - start) / step + 1) * step
    } else {
        now + step
    };
    opening(cfg, n, due).unwrap_or(0)
}

pub(super) fn timer_label(cfg: &Value, n: usize) -> String {
    let delay = num(&cfg[format!("repeatDeleteAfter{n}")]);
    if delay > 0 {
        format!(
            "через {}",
            tgmoderator::settings::human_duration(delay, false)
        )
    } else {
        "выкл.".into()
    }
}

pub(super) fn render(group: i64, cfg: &Value, n: usize) -> Value {
    let set = |title: &str, key: &str| button(title, format!("t:{group}:{key}"));
    let edit = |title: &str, key: &str| button(title, format!("e:{group}:{key}{n}"));
    let zone = Zone::from(cfg);
    let date = |key: &str, default: &str| {
        cfg[format!("{key}{n}")]
            .as_i64()
            .and_then(|v| DateTime::from_timestamp(zone.local(v), 0))
            .map(|v| v.format("%d.%m.%Y %H:%M").to_string())
            .unwrap_or_else(|| default.into())
    };
    let start = date("repeatStart", "по интервалу");
    let end = date("repeatUntil", "без ограничения");
    let period = cfg[format!("repeatWindow{n}")]
        .as_str()
        .unwrap_or("круглосуточно");
    let topic = cfg[format!("repeatTopic{n}")]
        .as_i64()
        .map(|id| id.to_string())
        .unwrap_or_else(|| "по умолчанию".into());
    let mark = |key: &str| {
        if cfg[format!("{key}{n}")] == true {
            "✅"
        } else {
            "❌"
        }
    };
    let toggle =
        |title: &str, key: &str| set(&format!("{} {title}", mark(key)), &format!("{key}{n}"));
    let after = timer_label(cfg, n);
    let month_days = dates::label(dates::mask(cfg, n));
    let mask = day_mask(cfg, n);
    let weekday = |i: usize| {
        let mut b = set(DAYS[i], &format!("repeatDays{n}.{i}"));
        if mask & (1 << i) != 0 {
            b["style"] = json!("success");
        }
        b
    };
    let mut body = format!(
        "🗓 <b>Расписание сообщения №{n}</b>\n\nЧасовой пояс группы — {}\nНачало — {start}\nОкончание — {end}\nВремя публикаций — {period}\nЧисла месяца — {month_days}\nУдаление по таймеру — {after}\nТема — {topic}\n\nЗелёным отмечены дни публикаций. Ночной интервал относится к дню его начала.",
        zone.label(Utc::now().timestamp())
    );
    if super::mode(cfg, n) == "messages" {
        body.push_str("\n\nСообщения участников учитываются только в разрешённое время.");
    }
    if opening(cfg, n, Utc::now().timestamp()).is_none() {
        body.push_str("\n\n⏸ В указанном диапазоне больше нет времени для публикаций.");
    }
    screen(
        &body,
        vec![
            (0..4).map(weekday).collect(),
            (4..7).map(weekday).collect(),
            vec![
                set("Будни", &format!("repeatDays{n}.weekdays")),
                set("Выходные", &format!("repeatDays{n}.weekend")),
                set("Все дни", &format!("repeatDays{n}.all")),
            ],
            vec![button(
                "📅 Числа месяца",
                format!("s:{group}:repeat_dates_{n}"),
            )],
            vec![edit("🕒 Время публикаций", "repeatWindow")],
            vec![
                edit("Начало", "repeatStart"),
                edit("Окончание", "repeatUntil"),
            ],
            vec![edit("💬 Выбрать тему", "repeatTopic")],
            vec![toggle("Без звука", "repeatSilent")],
            vec![toggle("Закреплять публикацию", "repeatPin")],
            vec![edit("⏱ Удаление по таймеру", "repeatDeleteAfter")],
            vec![toggle("Удалять предыдущую публикацию", "repeatReplace")],
            vec![button("🔙 Назад", format!("s:{group}:repeat_{n}"))],
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(s: &str) -> i64 {
        DateTime::parse_from_rfc3339(s).unwrap().timestamp()
    }

    #[test]
    fn weekly_windows_survive_skipped_and_repeated_hours() {
        let cfg = json!({"timezoneName":"Europe/Berlin","repeatDays2":64,"repeatWindow2":"02:15–02:45",
            "nightDays":64,"nightStart":"02:15","nightEnd":"02:45","repeatText":"News"});
        let spring = at("2026-03-29T01:00:00+00:00");
        let next = at("2026-04-05T00:15:00+00:00");
        let n = Window::new(&cfg);
        assert_eq!(n.next_change(spring - 120), Some((next, true)));
        assert_eq!(opening(&cfg, 2, spring - 120), Some(next));
        assert!(
            change(
                &cfg,
                "repeatStart1",
                Some("29.03.2026 02:32"),
                spring - 3600
            )
            .is_err()
        );
        let before = at("2026-10-25T00:15:00+00:00");
        let after = at("2026-10-25T01:45:00+00:00");
        for t in (before..after).step_by(60) {
            assert!(n.active(t));
            assert_eq!(n.next_change(t), Some((after, false)));
            assert_eq!(opening(&cfg, 2, t), Some(t));
        }
        assert!(!n.active(after));
        assert_ne!(opening(&cfg, 2, after), Some(after));
        assert_eq!(
            time("02:25", &Zone::from(&cfg), before + 30 * 60, true),
            Some(before + 70 * 60)
        );
        let full = Window::new(
            &json!({"timezoneName":"Europe/Berlin","nightStart":"02:30","nightEnd":"02:00"}),
        );
        assert!(full.active(before));
        assert_eq!(
            full.next_change(before),
            Some((at("2026-10-26T01:00:00+00:00"), false))
        );
        for (day, expected) in [
            ("2026-07-07T10:00:00Z", "12:00"),
            ("2026-12-07T10:00:00Z", "11:00"),
        ] {
            assert!(crate::moderation::timestamp(at(day), &cfg).contains(expected));
        }
    }

    #[test]
    fn overnight_interval_is_owned_by_its_start_day_and_respects_the_group_zone() {
        let cfg = json!({"timezone":3,"repeatWindow2":"22:00–02:00","repeatDays2":1});
        let before = at("2026-12-28T21:59:49+03:00");
        let start = at("2026-12-28T22:00:00+03:00");
        let middle = at("2026-12-29T01:58:02+03:00");
        let end = at("2026-12-29T02:00:00+03:00");
        assert_eq!(opening(&cfg, 2, before), Some(start));
        assert_eq!(opening(&cfg, 2, start), Some(start));
        assert_eq!(opening(&cfg, 2, middle), Some(middle));
        assert_eq!(opening(&cfg, 2, end), Some(start + 7 * DAY));
        assert_eq!(opening(&cfg, 1, end), Some(end));
        assert_eq!(next(&cfg, 2, middle, 3600), start + 7 * DAY);
    }

    #[test]
    fn start_is_aligned_to_the_next_local_time_and_stop_is_exclusive() {
        let now = at("2026-12-27T23:45:00-11:00");
        let next_day = now + 3600;
        let base = json!({"timezone":-11,"repeatText":"News"});
        let (cfg, _) = change(&base, "repeatStart1", Some("00:45"), now).unwrap();
        assert_eq!(cfg["repeatStart1"], next_day);
        assert!(change(&cfg, "repeatUntil1", Some("28.12.2026 00:45"), now).is_err());
        let (cfg, _) = change(&cfg, "repeatUntil1", Some("28.12.2026 01:45"), now).unwrap();
        assert_eq!(next(&cfg, 1, now, 900), next_day);
        assert_eq!(next(&cfg, 1, next_day + 3, 900), next_day + 900);
        assert_eq!(next(&cfg, 1, next_day + 2700, 900), 0);
        assert_eq!(opening(&cfg, 1, next_day + 3600), None);
        assert_eq!(opening(&cfg, 1, next_day + 3599), Some(next_day + 3599));
    }

    #[test]
    fn calendar_rejects_bad_intervals_missing_posts_and_empty_weeks() {
        let cfg = json!({"repeatText50":"Пятьдесят","repeatDays50":4});
        for (key, value) in [
            ("repeatDays50.2", None),
            ("repeatDays50.9", None),
            ("repeatWindow50", Some("22:30–22:30")),
            ("repeatWindow50", Some("23:99–02:00")),
            ("repeatTopic50", Some("-123")),
            ("repeatSilent49", None),
            ("repeatUntil50", Some("завтра")),
        ] {
            assert!(change(&cfg, key, value, 100).is_err(), "{key}");
        }
        let (cfg, page) = change(&cfg, "repeatWindow50", Some("08:00 - 12:00"), 100).unwrap();
        assert_eq!(cfg["repeatWindow50"], "08:00–12:00");
        assert_eq!(page, "repeat_calendar_50");
        let (cfg, _) = change(&cfg, "repeatDays50.weekdays", None, 100).unwrap();
        assert_eq!(cfg["repeatDays50"], 31);
        let (cfg, _) = change(&cfg, "repeatWindow50", Some("-"), 100).unwrap();
        assert!(cfg["repeatWindow50"].is_null());
        let screen = render(-1001234567890, &cfg, 50);
        for button in screen["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|x| x.as_array().unwrap())
        {
            assert!(text(&button["callback_data"]).len() <= 64);
        }
    }
}
