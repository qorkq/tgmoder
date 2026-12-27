//! Night schedule editor. Only an explicit end time commits a new range.
use super::{Lang, Rows, button, content_panels::mark, screen};
use crate::night::{self, Window};
use serde_json::{Value, json};

const WEEK: [(&str, &str); 7] = [
    ("Пн", "Mon"),
    ("Вт", "Tue"),
    ("Ср", "Wed"),
    ("Чт", "Thu"),
    ("Пт", "Fri"),
    ("Сб", "Sat"),
    ("Вс", "Sun"),
];

fn days_label(mask: i64, l: Lang) -> String {
    match mask {
        night::ALL => l.pick("Ежедневно", "Every day").into(),
        31 => l.pick("По будням", "Weekdays").into(),
        96 => l.pick("По выходным", "Weekends").into(),
        _ => WEEK
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, &(ru, en))| l.pick(ru, en))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn hour(second: i64) -> String {
    format!("{:02}:{:02}", second / 3600, second / 60 % 60)
}

fn days(chat: i64, cfg: &Value, l: Lang) -> Value {
    let mask = night::days(cfg);
    let mut rows: Rows = WEEK
        .iter()
        .enumerate()
        .map(|(i, &(ru, en))| {
            let bit = 1 << i;
            let selected = mask & bit != 0;
            let text = format!("{}{}", if selected { "✓ " } else { "" }, l.pick(ru, en));
            mark(button(&text, format!("t:{chat}:nightDay.{bit}")), selected)
        })
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|r| r.to_vec())
        .collect();
    rows.push(
        [31, 96]
            .into_iter()
            .map(|n| {
                mark(
                    button(&days_label(n, l), format!("t:{chat}:nightSet.{n}")),
                    mask == n,
                )
            })
            .collect(),
    );
    rows.push(vec![mark(
        button(&days_label(night::ALL, l), format!("t:{chat}:nightSet.127")),
        mask == night::ALL,
    )]);
    rows.push(vec![button(
        l.pick("← К ночному режиму", "← Night mode"),
        format!("s:{chat}:night"),
    )]);
    let info=l.pick("Выберите дни, когда начнут действовать ограничения. Например, пятница с 23:00 до 09:00 включает и утро субботы.", "Choose the days when restrictions start. Friday from 23:00 to 09:00 includes Saturday morning.");
    screen(
        &format!("📅 <b>{}</b>\n\n{info}", days_label(mask, l)),
        rows,
    )
}

fn chooser(chat: i64, cfg: &Value, l: Lang, from: Option<u8>) -> Value {
    let n = Window::new(cfg);
    let (head, current, back) = if let Some(h) = from {
        (
            format!(
                "{} {h:02}:00. {}",
                l.pick("Начинаем в", "Starting at"),
                l.pick("Во сколько закончить?", "When should restrictions end?")
            ),
            n.end,
            "night_hours",
        )
    } else {
        (
            l.pick(
                "Во сколько включать ночной режим?",
                "When should night mode begin?",
            )
            .into(),
            n.start,
            "night",
        )
    };
    let mut rows = Vec::new();
    for row in 0..5 {
        let mut buttons = vec![];
        for h in (5 * row)..(5 * row + 5).min(24u8) {
            let data = match from {
                Some(start) if start == h => continue,
                Some(start) => format!("t:{chat}:nightPair.{start}_{h}"),
                None => format!("s:{chat}:night_end_{h}"),
            };
            buttons.push(mark(
                button(&format!("{h:02}:00"), data),
                i64::from(h) * 3600 == current,
            ));
        }
        rows.push(buttons);
    }
    rows.push(vec![button(
        l.pick("← Назад", "← Back"),
        format!("s:{chat}:{back}"),
    )]);
    let info=l.pick("Сохраню расписание, когда вы выберете оба часа. Для точного времени вернитесь к кнопкам начала и конца.","Both hours must be selected to save. Use the separate start and end buttons to set minutes.");
    screen(&format!("🕒 <b>{head}</b>\n\n{info}"), rows)
}

fn overview(chat: i64, cfg: &Value, l: Lang) -> Value {
    let mode = cfg["night"].as_str().unwrap_or("off");
    let n = Window::new(cfg);
    let start = hour(n.start);
    let end = hour(n.end);
    let now = chrono::Utc::now().timestamp();
    let tz = n.zone.label(now);
    let clock = n.zone.format(now, "%d.%m.%Y, %H:%M");
    let status = if !matches!(mode, "off") && n.active(now) {
        l.pick("Ограничения действуют", "Restrictions are active")
    } else {
        l.pick(
            "Сейчас без ночных ограничений",
            "No night restrictions right now",
        )
    };
    let notices = cfg["nightNotices"] == true;
    let media = l.pick("Только текст", "Text only");
    let silent = l.pick("Тишина", "Quiet hours");
    let label = match mode {
        "media" => media,
        "delete" => silent,
        "off" => l.pick("Выключен", "Off"),
        "ban" => l.pick("Бан", "Ban"),
        "mute" => l.pick("Мут", "Mute"),
        "kick" => l.pick("Исключение", "Kick"),
        _ => l.pick("Предупреждение", "Warning"),
    };
    let note=l.pick("В режиме «Только текст» я удаляю вложения и стикеры. В режиме «Тишина» удаляю и обычные сообщения. Чтобы выключить ограничения, нажмите выбранный режим ещё раз.",
        "Text only removes attachments and stickers. Quiet hours also removes regular messages. Tap the selected mode again to turn it off.");
    let schedule = days_label(n.days, l);
    let body = format!(
        "🌙 <b>{}</b> · {label}\n\n{schedule} · {start}–{end}\n{tz} · {clock}\n{status}\n\n{note}",
        l.pick("Ночной режим", "Night mode")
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
            toggle(&format!("📝 {media}"), "media"),
            toggle(&format!("🤫 {silent}"), "delete"),
        ],
        vec![
            button(
                &format!("{} · {start}", l.pick("Начало", "Start")),
                format!("e:{chat}:nightStart"),
            ),
            button(
                &format!("{} · {end}", l.pick("Конец", "End")),
                format!("e:{chat}:nightEnd"),
            ),
        ],
        vec![button(
            l.pick("🌍 Часовой пояс", "🌍 Time zone"),
            format!("s:{chat}:timezone"),
        )],
        vec![
            button(
                l.pick("🕒 Выбрать часы", "🕒 Set hours"),
                format!("s:{chat}:night_hours"),
            ),
            button(
                l.pick("📅 Дни недели", "📅 Weekdays"),
                format!("s:{chat}:night_days"),
            ),
        ],
        vec![mark(
            button(
                &format!(
                    "{} {}",
                    if notices { "🔔" } else { "🔕" },
                    l.pick("Сообщать о начале и конце", "Announce start and end")
                ),
                format!("t:{chat}:nightNotices"),
            ),
            notices,
        )],
    ];
    if !matches!(mode, "off" | "media" | "delete") {
        rows.push(vec![button(
            l.pick("Отключить", "Turn off"),
            format!("t:{chat}:night.off"),
        )]);
    }
    rows.push(vec![button(
        l.pick("← Назад", "← Back"),
        format!("s:{chat}:main"),
    )]);
    screen(&body, rows)
}

fn hour_number(s: &str) -> Option<u8> {
    s.parse::<u8>().ok().filter(|n| *n < 24)
}

pub(super) fn clock_page(chat: i64, cfg: &Value) -> Value {
    let l = Lang(cfg["lang"] == "en");
    let zone = crate::zone::Zone::from(cfg);
    let at = chrono::Utc::now().timestamp();
    let name = zone.label(at);
    let time = zone.format(at, "%d.%m.%Y, %H:%M");
    let how = if zone.id().is_some() {
        l.pick(
            "При сезонном переводе часов расписание останется привязано к местному времени.",
            "The schedule follows changes to the local clock, including daylight saving time.",
        )
    } else {
        l.pick(
            "Смещение от UTC постоянно. Выберите город, чтобы учитывать сезонный перевод часов.",
            "This UTC offset stays fixed. Choose a city to follow daylight saving time.",
        )
    };
    let body = format!(
        "🌍 <b>{}</b>

<b>{time}</b>
{name}

{} {how}",
        l.pick("Время в группе", "Group time"),
        l.pick(
            "В этом часовом поясе работают ночной режим и расписание публикаций.",
            "Night mode and scheduled posts use this time zone."
        )
    );
    screen(
        &body,
        vec![
            vec![button(
                l.pick("📍 Выбрать часовой пояс", "📍 Set time zone"),
                format!("e:{chat}:timezone"),
            )],
            vec![
                button(
                    l.pick("🌙 Ночной режим", "🌙 Night mode"),
                    format!("s:{chat}:night"),
                ),
                button(
                    l.pick("🌐 Язык группы", "🌐 Language"),
                    format!("s:{chat}:lang"),
                ),
            ],
            vec![button(
                l.pick("← К настройкам", "← Settings"),
                format!("s:{chat}:main"),
            )],
        ],
    )
}

pub(super) fn render(chat: i64, cfg: &Value, page: &str) -> Option<Value> {
    let l = Lang(cfg["lang"] == "en");
    Some(match page {
        "timezone" => clock_page(chat, cfg),
        "night" => overview(chat, cfg, l),
        "night_days" => days(chat, cfg, l),
        "night_hours" => chooser(chat, cfg, l, None),
        _ => chooser(
            chat,
            cfg,
            l,
            Some(hour_number(page.strip_prefix("night_end_")?)?),
        ),
    })
}

pub(super) fn change(cfg: &Value, key: &str) -> Option<Result<(Value, String), String>> {
    let (op, arg) = key.split_once('.')?;
    let l = Lang(cfg["lang"] == "en");
    let mut next = match op {
        "nightPair" | "nightDay" | "nightSet" => cfg.clone(),
        _ => return None,
    };
    if op == "nightPair" {
        let (a, b) = arg.split_once('_')?;
        let (a, b) = (hour_number(a)?, hour_number(b)?);
        if a == b {
            return Some(Err(l
                .pick("Выберите два разных часа.", "Choose two different hours.")
                .into()));
        }
        next["nightStart"] = json!(format!("{a:02}:00"));
        next["nightEnd"] = json!(format!("{b:02}:00"));
        return Some(Ok((next, "night".into())));
    }
    let n = arg.parse::<u8>().ok().map(i64::from)?;
    let mask = match op {
        "nightSet" if matches!(n, 31 | 96 | night::ALL) => n,
        "nightDay" if matches!(n, 1 | 2 | 4 | 8 | 16 | 32 | 64) => night::days(cfg) ^ n,
        _ => return None,
    };
    if mask == 0 {
        return Some(Err(l
            .pick(
                "Оставьте хотя бы один день или выключите ночной режим.",
                "Keep at least one day or turn off night mode.",
            )
            .into()));
    }
    next["nightDays"] = json!(mask);
    Some(Ok((next, "night_days".into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_tap_to_choose_a_start_never_changes_a_live_window() {
        let cfg = super::super::defaults();
        let page = render(-1, &cfg, "night_end_23").unwrap();
        let page = page.to_string();
        assert!(!page.contains("nightPair.23_23\""));
        assert!(page.contains("nightPair.23_0\""));
        let (next, screen) = super::super::change(&cfg, "nightPair.23_0", None).unwrap();
        assert_eq!(screen, "night");
        assert_eq!(next["nightStart"], "23:00");
        assert_eq!(next["nightEnd"], "00:00");
        for key in [
            "nightPair.24_1",
            "nightPair.0_0",
            "nightSet.0",
            "nightDay.128",
            "nightDay.3",
        ] {
            assert!(super::super::change(&next, key, None).is_err(), "{key}");
        }
        assert!(super::super::change(&next, "nightStart", Some("00:00")).is_err());
        let mut friday = next;
        friday["nightDays"] = json!(16);
        assert!(super::super::change(&friday, "nightDay.16", None).is_err());
    }
}
