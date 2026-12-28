//! Optional day-of-month filter. The high bit denotes the last day,
//! including February 28/29. Other bits refer to actual calendar dates.
use super::{button, screen};
use chrono::{DateTime, Datelike, NaiveDate};
use serde_json::{Value, json};
use tgmoderator::night::Window;

pub(super) const ALL: u32 = 0x7fff_ffff;
const LAST: u32 = 1 << 31;
const DAY: i64 = 86_400;
// A particular weekday and the 31st may not coincide for more than a
// year. Bound the search even if the group imported a broken schedule.
const SEARCH: i64 = 8 * 366;

pub(super) fn mask(cfg: &Value, n: usize) -> u32 {
    let v = &cfg[format!("repeatMonthDays{n}")];
    if v.is_null() {
        return ALL;
    }
    v.as_u64().and_then(|v| u32::try_from(v).ok()).unwrap_or(0)
}

fn bit(s: &str) -> Option<u32> {
    match s {
        "последний" | "last" => Some(LAST),
        raw => {
            let n = raw.parse::<u32>().ok()?;
            (1..=31).contains(&n).then(|| 1 << (n - 1))
        }
    }
}

fn parse(raw: &str) -> Option<u32> {
    let raw = raw.to_lowercase().replace(['–', '—'], "-");
    if matches!(raw.as_str(), "-" | "все" | "all") {
        return Some(ALL);
    }
    let mut mask = 0;
    for part in raw
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
    {
        if let Some((a, b)) = part.split_once('-') {
            let (a, b) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
            if a == 0 || a > b || b > 31 {
                return None;
            }
            for d in a..=b {
                mask |= 1 << (d - 1);
            }
        } else {
            mask |= bit(part)?;
        }
    }
    (mask != 0).then_some(mask)
}

pub(super) fn update(current: u32, arg: &str, value: Option<&str>) -> Result<u32, String> {
    let next = match (arg, value) {
        ("", Some(raw)) => {
            parse(raw).ok_or("Укажите числа от 1 до 31, например «1, 10–15, последний».")?
        }
        ("all", None) => ALL,
        (input, None) => {
            let b = bit(input).ok_or("Такого числа нет в календаре.")?;
            if current == ALL { b } else { current ^ b }
        }
        _ => return Err("Откройте календарь заново.".into()),
    };
    if next == 0 {
        return Err("Выберите другое число или нажмите «Все числа».".into());
    }
    Ok(if next & ALL == ALL { ALL } else { next })
}

pub(super) fn label(mask: u32) -> String {
    if mask == ALL {
        return "все числа".into();
    }
    if mask == 0 {
        return "выберите заново".into();
    }
    let mut labels = vec![];
    let mut d = 1;
    while d <= 31 {
        if mask & (1 << (d - 1)) == 0 {
            d += 1;
            continue;
        }
        let start = d;
        while d < 31 && mask & (1 << d) != 0 {
            d += 1;
        }
        labels.push(if start == d {
            d.to_string()
        } else {
            format!("{start}–{d}")
        });
        d += 1;
    }
    if mask & LAST != 0 {
        labels.push("последний день".into());
    }
    labels.join(", ")
}

fn selected(mask: u32, date: NaiveDate) -> bool {
    mask & (1 << (date.day() - 1)) != 0
        || (mask & LAST != 0 && date.succ_opt().is_some_and(|next| next.day() == 1))
}

fn allowed(mask: u32, day: i64) -> bool {
    mask == ALL
        || day
            .checked_mul(DAY)
            .and_then(|t| DateTime::from_timestamp(t, 0))
            .is_some_and(|t| selected(mask, t.date_naive()))
}

// Membership is on the hot path for message-count rules. Only today's
// interval and the one starting the previous evening can contain an instant.
pub(super) fn contains(times: &Window, mask: u32, at: i64) -> bool {
    let day = times.zone.local(at).div_euclid(DAY);
    [day - 1, day]
        .into_iter()
        .any(|d| allowed(mask, d) && times.interval(d).is_some_and(|(a, b)| a <= at && at < b))
}

pub(super) fn opening(times: &Window, mask: u32, at: i64, until: i64) -> Option<i64> {
    if mask == ALL {
        return times.opening(at).filter(|t| until == 0 || *t < until);
    }
    if mask == 0 {
        return None;
    }
    let day = times.zone.local(at).div_euclid(DAY);
    let last = if until > 0 {
        day.saturating_add(SEARCH)
            .min(times.zone.local(until).div_euclid(DAY) + 1)
    } else {
        day.saturating_add(SEARCH)
    };
    (day - 1..=last)
        .filter(|d| allowed(mask, *d))
        .filter_map(|d| times.interval(d))
        .find(|&(_, end)| end > at)
        .map(|(start, _)| at.max(start))
        .filter(|t| until == 0 || *t < until)
}

pub(super) fn render(group: i64, cfg: &Value, n: usize) -> Value {
    let selected = mask(cfg, n);
    let pick = |label: &str, value: &str, active: bool| {
        let mut b = button(label, format!("t:{group}:repeatMonthDays{n}.{value}"));
        if active {
            b["style"] = json!("success");
        }
        b
    };
    let mut rows = vec![];
    for week in (1..=31).collect::<Vec<_>>().chunks(7) {
        rows.push(
            week.iter()
                .map(|d| {
                    let s = d.to_string();
                    pick(&s, &s, selected != ALL && selected & (1 << (d - 1)) != 0)
                })
                .collect(),
        );
    }
    rows.push(vec![
        pick("Последний день", "last", selected & LAST != 0),
        pick("Все числа", "all", selected == ALL),
    ]);
    rows.push(vec![button(
        "✏️ Ввести числа",
        format!("e:{group}:repeatMonthDays{n}"),
    )]);
    rows.push(vec![button(
        "🔙 Назад",
        format!("s:{group}:repeat_calendar_{n}"),
    )]);
    screen(
        &format!(
            "📅 <b>Числа месяца · сообщение №{n}</b>\n\nВыбраны — <b>{}</b>.\n\nВыберите одно или несколько чисел. Бот учтёт и дни недели. Если такого числа в месяце нет, бот пропустит эту отправку. «Последний день» подойдёт и для февраля.\n\nДля ночного интервала важна дата его начала.",
            label(selected)
        ),
        rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repeat::{
        calendar::{active_at, next, opening, signature},
        change, render,
    };
    fn at(s: &str) -> i64 {
        DateTime::parse_from_rfc3339(s).unwrap().timestamp()
    }

    #[test]
    fn month_filter_handles_short_months_leap_days_and_inclusive_local_starts() {
        let mut cfg = json!({"repeatMonthDays1":1<<30,"timezone":3,"repeatWindow1":"22:00–02:00"});
        let end_jan = at("2027-01-31T23:00:00+03:00");
        assert!(active_at(&cfg, 1, end_jan + 7200));
        assert!(!active_at(&cfg, 1, end_jan + 10800));
        assert_eq!(
            opening(&cfg, 1, end_jan + 10800),
            Some(at("2027-03-31T22:00:00+03:00"))
        );
        cfg["repeatMonthDays1"] = json!(LAST);
        assert_eq!(
            next(&cfg, 1, end_jan + 10800, 86400),
            at("2027-02-28T22:00:00+03:00")
        );
        let feb = at("2028-02-29T22:00:00+03:00");
        assert_eq!(opening(&cfg, 1, at("2028-02-01T04:00:00+03:00")), Some(feb));
        assert!(active_at(&cfg, 1, feb));
        assert!(active_at(&cfg, 1, feb + 3 * 3600));
        cfg["repeatUntil1"] = json!(feb);
        assert_eq!(opening(&cfg, 1, feb - 1), None);
        assert!(!active_at(&cfg, 1, feb));
    }

    #[test]
    fn weekday_and_month_day_are_intersected_even_when_first_match_is_far_away() {
        let cfg = json!({"repeatMonthDays1":1<<30,"timezone":0,"repeatDays1":1});
        let start = at("2026-09-01T00:00:00Z");
        let later = at("2027-05-31T00:00:00Z");
        assert_eq!(opening(&cfg, 1, start), Some(later));
        assert!(active_at(&cfg, 1, later));
        assert_eq!(opening(&json!({"repeatMonthDays1":0}), 1, start), None);
    }

    #[test]
    fn picker_is_bounded_reversible_and_cleared_with_the_post() {
        let original = json!({"repeatText50":"Тест","repeatEnabled50":false});
        let (cfg, page) = change(&original, "repeatMonthDays50.1", None).unwrap();
        assert_eq!(page, "repeat_dates_50");
        assert_eq!(mask(&cfg, 50), 1);
        assert_ne!(signature(&original, 50), signature(&cfg, 50));
        assert!(change(&cfg, "repeatMonthDays50.1", None).is_err());
        let (cfg, _) = change(&cfg, "repeatMonthDays50.last", None).unwrap();
        assert_eq!(mask(&cfg, 50), LAST | 1);
        assert_eq!(mask(&cfg, 1), ALL);
        let screen = render(-123, &cfg, &page).unwrap();
        assert!(
            screen["text"]
                .as_str()
                .unwrap()
                .contains("1, последний день")
        );
        let (cfg, _) = change(&cfg, "repeatMonthDays50", Some("1, 3–5, 28, последний")).unwrap();
        assert_eq!(label(mask(&cfg, 50)), "1, 3–5, 28, последний день");
        for bad in [
            "0",
            "32",
            "0–1",
            "1–32",
            "3–1",
            "1,,99",
            "не число",
            "",
            ",,",
        ] {
            assert!(
                change(&cfg, "repeatMonthDays50", Some(bad)).is_err(),
                "{bad}"
            );
        }
        let (clear, _) = change(&cfg, "repeatMonthDays50.all", None).unwrap();
        assert_eq!(signature(&clear, 50), signature(&original, 50));
        let (removed, _) = change(&cfg, "repeatRemove50", None).unwrap();
        assert!(removed["repeatMonthDays50"].is_null());
        for key in [
            "repeatMonthDays50.0",
            "repeatMonthDays50.32",
            "repeatMonthDays1.last",
        ] {
            assert!(change(&cfg, key, None).is_err());
        }
    }
}

#[cfg(test)]
mod scheduling {
    use crate::{api::Api, app::App};
    use serde_json::json;
    use tgmoderator::storage::Store;

    #[test]
    fn only_messages_inside_selected_dates_count_and_changing_dates_resets_the_job()
    -> anyhow::Result<()> {
        let app = App {
            api: Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?,
            store: Store::open(":memory:")?,
            models: None,
            bot: json!({"id":999}),
        };
        let mut cfg = json!({"repeatText":"Hi","repeatMode1":"messages","repeatInterval1":2,
            "timezone":0,"repeatMonthDays1":1});
        app.schedule_repeats(-7, &cfg, 10)?;
        app.repeat_message(-7, &cfg, 50)?;
        app.repeat_message(-7, &cfg, 86400)?;
        let key = "repeat:-7:1";
        assert_eq!(app.store.get(key, 0)?["count"], 1);
        assert!(app.store.due("repeat:", 86400)?.is_empty());
        cfg["repeatMonthDays1"] = json!(2);
        app.schedule_repeats(-7, &cfg, 86400)?;
        assert_eq!(app.store.get(key, 0)?["count"], 0);
        app.repeat_message(-7, &cfg, 86401)?;
        app.repeat_message(-7, &cfg, 86403)?;
        assert_eq!(app.store.due("repeat:", 86403)?[0].1["next"], 86403);
        Ok(())
    }
}
