//! Wall-clock times are resolved in the group's zone on every date. A skipped
//! minute has no occurrence. A repeated minute triggers only at its first UTC instant.
use super::{button, calendar, dates, exists, interval, mode, screen, slot};
use crate::app::num;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tgmoderator::zone::{Edge, Zone};

const LIMIT: usize = 12;
const DAY: i64 = 86400;
const HOURS: [i64; 8] = [1, 2, 3, 4, 6, 8, 12, 24];
const MINUTES: [i64; 8] = [1, 2, 3, 5, 10, 15, 20, 30];
const COUNTS: [i64; 8] = [5, 10, 20, 25, 50, 100, 200, 500];
const BAD: &str = "Укажите до 12 значений в формате ЧЧ:ММ, например «09:30, 13:15, 21:00».";
const STALE: &str = "Откройте настройки публикации заново.";

fn parse(raw: &str) -> Option<i64> {
    let (h, m) = raw.split_once(':')?;
    if !(1..=2).contains(&h.len())
        || m.len() != 2
        || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let h = h.parse::<i64>().ok()?;
    let m = m.parse::<i64>().ok()?;
    (h < 24 && m < 60).then_some((h * 60 + m) * 60)
}

fn list(cfg: &Value, n: usize) -> BTreeSet<i64> {
    let mut result = BTreeSet::new();
    if let Some(times) = cfg[format!("repeatTimes{n}")].as_array()
        && times.len() <= LIMIT
    {
        for v in times {
            if let Some(s) = v.as_i64().filter(|s| (0..DAY).contains(s) && s % 60 == 0) {
                result.insert(s);
            }
        }
    }
    result
}

fn label(times: &BTreeSet<i64>) -> String {
    if times.is_empty() {
        return "время не выбрано".into();
    }
    times
        .iter()
        .map(|t| format!("{:02}:{:02}", t / 3600, t % 3600 / 60))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn description(cfg: &Value, n: usize) -> String {
    let k = interval(cfg, n);
    match mode(cfg, n) {
        "clock" => format!("в {}", label(&list(cfg, n))),
        "messages" => format!("после {k} сообщ."),
        "hours" => format!("раз в {k} ч"),
        _ => format!("раз в {k} мин"),
    }
}

pub(super) fn presets(group: i64, cfg: &Value, n: usize) -> Value {
    let mut rows = vec![];
    for (unit, values, suffix) in [
        ("hours", HOURS, "ч"),
        ("minutes", MINUTES, "мин"),
        ("messages", COUNTS, "сообщ."),
    ] {
        for row in values.chunks(4) {
            rows.push(
                row.iter()
                    .map(|&v| {
                        let mut b = button(
                            &format!("{v} {suffix}"),
                            format!("t:{group}:repeatPreset{n}.{unit}.{v}"),
                        );
                        if mode(cfg, n) == unit && interval(cfg, n) == v {
                            b["style"] = json!("success");
                        }
                        b
                    })
                    .collect(),
            );
        }
    }
    rows.push(vec![button("🔙 Назад", format!("s:{group}:repeat_{n}"))]);
    screen(
        &format!(
            "🔁 <b>Интервал публикации №{n}</b>\n\nСейчас — {}.\n\nВыберите интервал или число сообщений в группе. Своё значение можно задать в карточке публикации.",
            description(cfg, n)
        ),
        rows,
    )
}

pub(super) fn preset(cfg: &Value, n: usize, arg: &str) -> Result<Value, String> {
    let (unit, raw) = arg.split_once('.').ok_or(STALE)?;
    let v = raw.parse::<i64>().map_err(|_| STALE)?;
    let choices = match unit {
        "minutes" => MINUTES,
        "hours" => HOURS,
        "messages" => COUNTS,
        _ => return Err(STALE.into()),
    };
    if !choices.contains(&v) || !exists(cfg, n) {
        return Err(STALE.into());
    }
    let mut next = cfg.clone();
    next[format!("repeatMode{n}")] = json!(unit);
    next[format!("repeatInterval{n}")] = json!(v);
    if n == 1 && unit == "minutes" {
        next["repeatMinutes"] = json!(v);
    }
    Ok(next)
}

pub(super) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    if let Some(n) = page
        .strip_prefix("repeat_presets_")
        .and_then(slot)
        .filter(|n| exists(cfg, *n))
    {
        return Some(presets(group, cfg, n));
    }
    let raw = page.strip_prefix("repeat_clock_")?;
    let (idx, hour) = raw
        .split_once('.')
        .map_or((raw, None), |(n, h)| (n, Some(h)));
    let n = slot(idx).filter(|n| exists(cfg, *n))?;
    let times = list(cfg, n);
    let mut rows = vec![];
    let zone = Zone::from(cfg);
    let now = chrono::Utc::now().timestamp();
    let mut body = format!(
        "🕒 <b>Точное время · сообщение №{n}</b>\n\nВ группе сейчас {} · {}\nРасписание — {}.\n\nВыберите час, затем минуты. Нажмите на выбранное время ещё раз, чтобы убрать его. Можно задать до {LIMIT} отправок в день.",
        zone.format(now, "%H:%M"),
        zone.label(now),
        description(cfg, n)
    );
    if mode(cfg, n) != "clock" && !times.is_empty() {
        body.push_str(&format!(
            "\n\nСохранённые часы — {}. Для возврата к ним нажмите «Использовать это время».",
            label(&times)
        ));
        rows.push(vec![button(
            "Использовать это время",
            format!("t:{group}:repeatTimes{n}.use"),
        )]);
    }
    let go = |title: &str, tail: &str| button(title, format!("s:{group}:repeat_clock_{n}{tail}"));
    if let Some(h) = hour {
        let hour = h.parse::<i64>().ok().filter(|v| (0..24).contains(v))?;
        for i in 0..3 {
            rows.push(
                (0..4)
                    .map(|j| {
                        let minute = (4 * i + j) * 5;
                        let seconds = hour * 3600 + minute * 60;
                        let mut b = button(
                            &format!("{hour:02}:{minute:02}"),
                            format!("t:{group}:repeatTimes{n}.{seconds}"),
                        );
                        if times.contains(&seconds) {
                            b["style"] = json!("success");
                        }
                        b
                    })
                    .collect(),
            );
        }
        rows.push(vec![go("🔙 К выбору часа", "")]);
    } else {
        for i in 0..4 {
            rows.push(
                (0..6)
                    .map(|j| {
                        let h = 6 * i + j;
                        let mut b = go(&format!("{h:02}"), &format!(".{h}"));
                        if times.iter().any(|t| t / 3600 == h) {
                            b["style"] = json!("success");
                        }
                        b
                    })
                    .collect(),
            );
        }
    }
    rows.push(vec![button(
        "✏️ Ввести время списком",
        format!("e:{group}:repeatTimes{n}"),
    )]);
    if mode(cfg, n) == "clock" {
        if next(cfg, n, now).is_none() {
            body.push_str(
                "\n\n⏸ Нет подходящего времени. Проверьте числа, дни недели и границы публикации.",
            );
        }
        rows.push(vec![button(
            "🔁 Перейти на интервал",
            format!("s:{group}:repeat_presets_{n}"),
        )]);
    }
    rows.push(vec![button(
        "🔙 К сообщению",
        format!("s:{group}:repeat_{n}"),
    )]);
    Some(screen(&body, rows))
}

pub(super) fn change(
    cfg: &Value,
    n: usize,
    arg: &str,
    value: Option<&str>,
) -> Result<(Value, String), String> {
    let mut times = list(cfg, n);
    match (arg, value) {
        ("", Some(raw)) => {
            times.clear();
            for s in raw
                .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                .filter(|s| !s.is_empty())
            {
                times.insert(parse(s).ok_or(BAD)?);
            }
        }
        ("use", None) if !times.is_empty() => {}
        (s, None) => {
            let t = s
                .parse::<i64>()
                .ok()
                .filter(|v| (0..DAY).contains(v) && v % 300 == 0)
                .ok_or(STALE)?;
            if !times.insert(t) && mode(cfg, n) == "clock" {
                times.remove(&t);
                if times.is_empty() {
                    return Err(
                        "Для последнего времени выберите замену или перейдите на интервал.".into(),
                    );
                }
            }
        }
        _ => return Err(STALE.into()),
    }
    if times.is_empty() || times.len() > LIMIT {
        return Err(BAD.into());
    }
    let mut next = cfg.clone();
    next[format!("repeatMode{n}")] = json!("clock");
    next[format!("repeatTimes{n}")] = json!(times);
    Ok((next, format!("repeat_clock_{n}")))
}

pub(super) fn next(cfg: &Value, n: usize, now: i64) -> Option<i64> {
    let window = calendar::hours(cfg, n);
    let zone = &window.zone;
    let mask = dates::mask(cfg, n);
    let mut times = list(cfg, n);
    times.retain(|t| {
        if window.start < window.end {
            window.start <= *t && *t < window.end
        } else {
            window.start <= *t || *t < window.end
        }
    });
    if times.is_empty() {
        return None;
    }
    let until = num(&cfg[format!("repeatUntil{n}")]);
    let mut from = now
        .checked_add(1)?
        .max(num(&cfg[format!("repeatStart{n}")]));
    // Jump to allowed windows rather than iterating through every minute.
    // A window can cross midnight or omit a clock time during a DST jump.
    for _ in 0..64 {
        let instant = dates::opening(&window, mask, from, until)?;
        let local = zone.local(instant).div_euclid(DAY).checked_mul(DAY)?;
        for &t in &times {
            let at = local.checked_add(t)?;
            let Some(utc) = zone.resolve(at, Edge::Start) else {
                continue;
            };
            if utc >= from && zone.local(utc) == at && dates::contains(&window, mask, utc) {
                return (until == 0 || utc < until).then_some(utc);
            }
        }
        from = zone
            .resolve(local.checked_add(DAY)?, Edge::Start)?
            .max(instant.checked_add(1)?);
        if until > 0 && from >= until {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repeat;
    fn at(s: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp()
    }

    #[test]
    fn exact_times_are_sorted_deduplicated_and_checked_before_switching_modes() {
        let cfg = json!({"repeatText":"Привет","repeatEnabled1":false,"timezone":0});
        let (cfg, page) =
            repeat::change(&cfg, "repeatTimes1", Some("18:19, 9:17\n00:00 09:17")).unwrap();
        assert_eq!(cfg["repeatEnabled1"], false);
        assert_eq!(page, "repeat_clock_1");
        assert_eq!(cfg["repeatTimes1"], json!([0, 33420, 65940]));
        assert_eq!(mode(&cfg, 1), "clock");
        let p = render(-1001, &cfg, "repeat_clock_1.17").unwrap();
        assert!(p["reply_markup"].to_string().contains("17:55"));
        assert!(p["text"].as_str().unwrap().contains("00:00, 09:17, 18:19"));
        let (cfg, _) = repeat::change(&cfg, "repeatTimes1.0", None).unwrap();
        assert_eq!(cfg["repeatTimes1"], json!([33420, 65940]));
        let (cfg, _) = repeat::change(&cfg, "repeatTimes1.85500", None).unwrap();
        assert_eq!(next(&cfg, 1, 65940), Some(85500));
        for raw in [
            "",
            "13",
            "24:00",
            "13:61",
            "--:00",
            "15:0",
            "14:03:00",
            "13:40,все",
            "00:00 01:00 02:00 03:00 04:00 05:00 06:00 07:00 08:00 09:00 10:00 11:00 12:00",
        ] {
            assert!(
                repeat::change(&cfg, "repeatTimes1", Some(raw)).is_err(),
                "{raw}"
            );
        }
        for key in [
            "repeatTimes1.86400",
            "repeatTimes1.1",
            "repeatTimes2.300",
            "repeatPreset1.hours.48",
            "repeatPreset1.any.1",
        ] {
            assert!(repeat::change(&cfg, key, None).is_err(), "{key}");
        }
        let (cfg, _) = repeat::change(&cfg, "repeatPreset1.hours.12", None).unwrap();
        assert_eq!(mode(&cfg, 1), "hours");
        assert_eq!(interval(&cfg, 1), 12);
        let (cfg, _) = repeat::change(&cfg, "repeatTimes1.use", None).unwrap();
        assert_eq!(mode(&cfg, 1), "clock");
        assert_eq!(next(&cfg, 1, 65940), Some(85500));
        assert!(repeat::change(&cfg, "repeatInterval1", Some("2")).is_err());
    }

    #[test]
    fn every_preset_roundtrips_and_is_bounded_even_for_long_chat_ids() {
        let cfg = json!({"repeatEnabled50":false});
        let screen = presets(-1001122334455667, &cfg, 50);
        let mut count = 0;
        for b in screen["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| r.as_array().unwrap())
        {
            let code = b["callback_data"].as_str().unwrap();
            assert!(code.len() <= 64);
            let Some(key) = code.strip_prefix("t:-1001122334455667:") else {
                continue;
            };
            let (cfg, _) = repeat::change(&cfg, key, None).unwrap();
            let parts = key.split('.').collect::<Vec<_>>();
            assert_eq!(mode(&cfg, 50), parts[1]);
            assert_eq!(interval(&cfg, 50), parts[2].parse::<i64>().unwrap());
            assert_eq!(cfg["repeatEnabled50"], false);
            count += 1;
        }
        assert_eq!(count, 24);
    }

    #[test]
    fn exact_time_does_not_drift_duplicate_or_replace_a_skipped_dst_minute() {
        let cfg = json!({"repeatText":"Hello","repeatTimes1":[9000],"repeatMode1":"clock","timezoneName":"Europe/Berlin"});
        let before = at("2026-03-28T02:30:00+01:00");
        assert_eq!(next(&cfg, 1, before), Some(at("2026-03-30T02:30:00+02:00")));
        let first = at("2026-10-25T02:30:00+02:00");
        assert_eq!(next(&cfg, 1, first - 1), Some(first));
        assert_eq!(next(&cfg, 1, first), Some(at("2026-10-26T02:30:00+01:00")));
        assert_eq!(
            next(&cfg, 1, first + 2500),
            Some(at("2026-10-26T02:30:00+01:00"))
        );
    }

    #[test]
    fn overnight_clock_uses_the_starting_day_and_an_exclusive_end() {
        let mut cfg = json!({"repeatWindow2":"22:00–02:00","repeatMode2":"clock","repeatMonthDays2":1<<30,
            "repeatTimes2":[3600,7200,10*3600,23*3600],"timezone":3});
        let evening = at("2027-01-31T23:00:00+03:00");
        assert_eq!(next(&cfg, 2, evening - 60), Some(evening));
        assert_eq!(next(&cfg, 2, evening), Some(evening + 7200));
        assert_eq!(
            next(&cfg, 2, evening + 7200),
            Some(at("2027-03-31T23:00:00+03:00"))
        );
        cfg["repeatUntil2"] = json!(evening + 7200);
        assert_eq!(next(&cfg, 2, evening), None);
        cfg["repeatTimes2"] = json!([7200]);
        assert_eq!(next(&cfg, 2, evening - 60), None);
    }
}
