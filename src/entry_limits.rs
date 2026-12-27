//! A join burst uses Telegram's event times, not the time spent waiting on
//! the network. A single user never contributes twice via a service message.
use crate::app::{App, Context, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::{commands, settings::human_duration};

const COUNTS: [i64; 12] = [2, 3, 4, 5, 6, 7, 8, 10, 12, 15, 20, 25];
const SECONDS: [i64; 12] = [1, 2, 3, 4, 5, 6, 8, 10, 15, 20, 25, 30];

pub(crate) fn mass_action(cfg: &Value) -> &'static str {
    if cfg["lockMass"] != true {
        return "off";
    }
    match text(&cfg["massAction"]) {
        "mute" => "mute",
        "ban" => "ban",
        _ => "kick",
    }
}

fn count(cfg: &Value) -> i64 {
    cfg["massLimit"].as_i64().unwrap_or(10).clamp(2, 1000)
}
fn window(cfg: &Value) -> i64 {
    cfg["massWindow"].as_i64().unwrap_or(60).clamp(1, 60)
}
fn duration(cfg: &Value) -> i64 {
    cfg["massDuration"]
        .as_i64()
        .filter(|s| *s == 0 || (30..=31_536_000).contains(s))
        .unwrap_or(3600)
}

impl Context<'_> {
    pub(crate) fn mass_sanction(&self) -> Result<Option<(&'static str, i64, &'static str)>> {
        let cfg = self.config;
        let action = mass_action(cfg);
        if action == "off"
            || self.role != "user"
            || self.user["is_bot"] == true
            || self
                .store
                .arrivals_between(self.group(), self.event_time(), window(cfg))?
                < count(cfg)
        {
            return Ok(None);
        }
        if action == "mute" {
            // If the group has a captcha, apply the mute only after the user
            // has passed. A private application alone never triggers it.
            self.store.put(
                &format!("mass-mute:{}:{}", self.group(), self.actor()),
                &json!(duration(cfg)),
                self.now + 3600,
            )?;
            return Ok(None);
        }
        Ok(Some((
            action,
            if action == "ban" { duration(cfg) } else { 0 },
            "Массовое вступление",
        )))
    }
    pub(crate) fn pending_mass_mute(&self) -> Result<Option<i64>> {
        if mass_action(self.config) != "mute" {
            return Ok(None);
        }
        Ok(self
            .store
            .get(
                &format!("mass-mute:{}:{}", self.group(), self.actor()),
                self.now,
            )?
            .as_i64()
            .filter(|s| *s == 0 || (30..=31_536_000).contains(s)))
    }
}

impl App {
    pub(crate) async fn entry_rights(
        &self,
        chat: &Value,
        live: &Value,
        action: &str,
    ) -> Result<()> {
        ensure!(
            live["status"] != "administrator" || live["can_restrict_members"] == true,
            "Для этого правила нужно право ограничивать участников."
        );
        ensure!(
            action != "mute" || chat["type"] == "supergroup",
            "Мут доступен только в супергруппах."
        );
        let bot = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":chat["id"],"user_id":self.bot["id"]}),
            )
            .await?;
        ensure!(
            bot["user"]["id"] == self.bot["id"]
                && bot["status"] == "administrator"
                && bot["can_restrict_members"] == true,
            "Дайте боту право ограничивать участников."
        );
        Ok(())
    }
}

pub(crate) fn handles(key: &str) -> bool {
    matches!(
        key.split('.').next(),
        Some("massAction" | "massWindow" | "massLimit" | "massDuration")
    )
}
pub(crate) fn change(
    cfg: &Value,
    key: &str,
    input: Option<&str>,
) -> Result<(Value, String), String> {
    let (key, op) = key.split_once('.').unwrap_or((key, ""));
    let mut next = cfg.clone();
    let error = "Выберите действие заново в разделе «Массовый вход».";
    if key == "massAction" {
        if input.is_some() || !matches!(op, "off" | "kick" | "ban" | "mute") {
            return Err(error.into());
        }
        next["lockMass"] = json!(op != "off");
        next[key] = json!(op);
    } else {
        let raw = match (input, op) {
            (Some(value), "") => value.trim(),
            (None, v) if !v.is_empty() => v,
            _ => return Err(error.into()),
        };
        let n = match key {
            "massLimit" => raw
                .parse::<i64>()
                .ok()
                .filter(|v| (2..=1000).contains(v))
                .ok_or("Укажите от 2 до 1000 вступлений.")?,
            "massWindow" => raw
                .parse::<i64>()
                .ok()
                .filter(|v| (1..=60).contains(v))
                .ok_or("Укажите от 1 до 60 секунд.")?,
            "massDuration" => commands::duration_seconds(raw)
                .ok_or("Укажите срок от 30 секунд до года или 0 для бессрочного наказания.")?,
            _ => return Err(error.into()),
        };
        next[key] = json!(n);
    }
    Ok((next, "mass".into()))
}

pub(crate) fn prompt(field: &str, cfg: &Value) -> Option<String> {
    let en = cfg["lang"] == "en";
    let (ru, eng, current) = match field {
        "massLimit" => (
            "Сколько вступлений считать массовым входом? Укажите число от 2 до 1000.",
            "How many joins should trigger the rule? Send a number from 2 to 1000.",
            count(cfg).to_string(),
        ),
        "massWindow" => (
            "За сколько секунд считать вступления? Укажите число от 1 до 60.",
            "How many seconds should I look back? Send a number from 1 to 60.",
            window(cfg).to_string(),
        ),
        "massDuration" => (
            "Укажите срок от 30 секунд до года, например 3ч 20м. Для бессрочного действия отправьте 0.",
            "Send a duration between 30 seconds and one year, such as 3h 20m. Send 0 for no expiry.",
            human_duration(duration(cfg), en),
        ),
        _ => return None,
    };
    Some(if en {
        format!("{eng}\n\nCurrent value · {current}\n/cancel to go back.")
    } else {
        format!("{ru}\n\nСейчас · {current}\nДля отмены — /cancel.")
    })
}

pub(crate) fn decorate(rows: &mut Vec<Value>, group: i64, cfg: &Value) {
    let en = cfg["lang"] == "en";
    let lang = |ru, eng| if en { eng } else { ru };
    rows.retain(|row| row[0]["callback_data"] != format!("e:{group}:massLimit"));
    for row in rows {
        if row[0]["callback_data"] == format!("t:{group}:blockBots") {
            let status = if cfg["blockBots"] == true {
                "✅"
            } else {
                "❌"
            };
            let title = lang("Добавление ботов", "Adding bots");
            *row = json!([{"text":format!("🤖 {title} · {status}"),"callback_data":format!("s:{group}:botGate")}]);
        }
        if row[0]["callback_data"] == format!("t:{group}:lockMass") {
            let status = match mass_action(cfg) {
                "kick" => "👞",
                "mute" => "🔇",
                "ban" => "🚫",
                _ => "❌",
            };
            let title = lang("Массовый вход", "Mass joins");
            *row = json!([{"text":format!("👥 {title} · {status}"),"callback_data":format!("s:{group}:mass")}]);
        }
    }
}

pub(crate) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    let en = cfg["lang"] == "en";
    let tr = |ru: &'static str, eng: &'static str| if en { eng } else { ru };
    let btn = |op: &str, key: &str, label: &str| json!({"text":label,"callback_data":format!("{op}:{group}:{key}")});
    let pick = |name: &str, label: &str, current: bool| {
        let mut b = btn("t", name, label);
        if current {
            b["style"] = json!("success");
        }
        b
    };
    let mut rows = Vec::<Vec<Value>>::new();
    let limit = count(cfg);
    let seconds = window(cfg);
    let summary = if en {
        format!("Join threshold · <b>{limit}</b>\nTime window · <b>{seconds} s</b>")
    } else {
        format!("Порог вступлений · <b>{limit}</b>\nИнтервал · <b>{seconds} с</b>")
    };
    let mut back = "block";
    let body = match page {
        "mass" => {
            let active = mass_action(cfg);
            let title = tr("Массовый вход", "Mass joins");
            for pair in [
                [
                    ("off", tr("Выключить", "Off")),
                    ("kick", tr("Исключить", "Kick")),
                ],
                [
                    ("mute", tr("🔇 Мут", "🔇 Mute")),
                    ("ban", tr("🚫 Бан", "🚫 Ban")),
                ],
            ] {
                rows.push(
                    pair.iter()
                        .map(|(key, label)| {
                            pick(&format!("massAction.{key}"), label, active == *key)
                        })
                        .collect(),
                );
            }
            if matches!(active, "mute" | "ban") {
                rows.push(vec![btn(
                    "e",
                    "massDuration",
                    &format!(
                        "{} · {}",
                        tr("Срок", "Duration"),
                        human_duration(duration(cfg), en)
                    ),
                )]);
            }
            rows.push(vec![
                btn(
                    "s",
                    "massLimit",
                    &format!("{} · {limit}", tr("Вступления", "Joins")),
                ),
                btn(
                    "s",
                    "massWindow",
                    &format!("{} · {seconds} {}", tr("Интервал", "Window"), tr("с", "s")),
                ),
            ]);
            let explanation = tr(
                "Проверяю время каждого входа. Начиная с порогового вступления применяю выбранное действие к новым участникам, пока поток не замедлится. Тех, кто вошёл раньше, это не затронет.",
                "I check each arrival. From the join that reaches the threshold, the action applies to new arrivals until the pace slows down. Earlier arrivals are unaffected.",
            );
            let mut s = format!("<b>👥 {title}</b>\n\n{summary}\n\n{explanation}");
            if active == "mute" {
                s.push_str(tr(
                    "\n\nЕсли включена капча, мут начнётся после проверки.",
                    "\n\nIf a captcha is enabled the mute starts after verification.",
                ));
            }
            s
        }
        "massLimit" | "massWindow" => {
            back = "mass";
            let (options, current, heading) = if page == "massLimit" {
                (
                    &COUNTS,
                    limit,
                    tr(
                        "Сколько вступлений считать массовым входом?",
                        "How many joins should trigger the rule?",
                    ),
                )
            } else {
                (
                    &SECONDS,
                    seconds,
                    tr(
                        "За сколько секунд считать вступления?",
                        "How many seconds should I look back?",
                    ),
                )
            };
            for part in options.chunks(4) {
                rows.push(
                    part.iter()
                        .map(|n| pick(&format!("{page}.{n}"), &n.to_string(), current == *n))
                        .collect(),
                );
            }
            rows.push(vec![btn(
                "e",
                page,
                tr("Указать своё значение", "Custom value"),
            )]);
            format!("<b>{heading}</b>\n\n{summary}")
        }
        _ => return None,
    };
    rows.push(vec![btn("s", back, tr("‹ Назад", "‹ Back"))]);
    Some(json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}}))
}
