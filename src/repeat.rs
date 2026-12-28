//! Independent recurring posts. A slot keeps its identity when another is removed.
use crate::{
    app::{App, num, text},
    templates,
};
use anyhow::Result;
use serde_json::{Value, json};

#[path = "post_calendar.rs"]
mod calendar;
#[path = "post_dates.rs"]
mod dates;
#[path = "post_delivery.rs"]
mod delivery;
#[path = "recurring_poll.rs"]
pub(crate) mod poll;
#[path = "post_times.rs"]
mod times;
pub(crate) const SLOTS: std::ops::RangeInclusive<usize> = 1..=50;
const PAGE: usize = 8;
// Fifty posts spaced at least four seconds apart must fit in one queue.
// Only an observed delay can extend a clock slot beyond its original minute.
const CLOCK_QUEUE_SECS: i64 = 300;

fn slot(s: &str) -> Option<usize> {
    s.parse::<usize>()
        .ok()
        .filter(|n| SLOTS.contains(n) && s == n.to_string())
}

fn field(n: usize) -> String {
    if n == 1 {
        "repeatText".into()
    } else {
        format!("repeatText{n}")
    }
}

pub fn is_text_key(key: &str) -> bool {
    poll::index(key).is_some()
}

pub fn handles(key: &str) -> bool {
    is_text_key(key)
        || calendar::handles(key)
        || key == "repeatAdd"
        || key.starts_with("repeatPreset")
        || [
            "repeatEnabled",
            "repeatMode",
            "repeatInterval",
            "repeatRemove",
        ]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

pub fn prompt(key: &str) -> Option<String> {
    if let Some(prompt) = calendar::prompt(key) {
        return Some(prompt);
    }
    if is_text_key(key) {
        Some(
            "Пришлите текст сообщения или статью Telegram. Чтобы убрать текст, отправьте «-». Для отмены — /cancel."
                .into(),
        )
    } else {
        key.strip_prefix("repeatInterval").and_then(slot).map(|_| "Пришлите целое число в выбранных единицах. Допустимо до 43 200 минут, 720 часов или 100 000 сообщений. Для отмены — /cancel.".into())
    }
}

fn content(cfg: &Value, n: usize) -> bool {
    poll::source(cfg, n).is_object() || template_content(cfg, n)
}

fn template_content(cfg: &Value, n: usize) -> bool {
    let key = field(n);
    !text(&cfg[&key]).trim().is_empty()
        || !text(&cfg["attachments"][&key]["file_id"]).trim().is_empty()
        || cfg["buttons"][&key]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
}

fn exists(cfg: &Value, n: usize) -> bool {
    cfg[format!("repeatEnabled{n}")].is_boolean() || content(cfg, n)
}

fn active(cfg: &Value, n: usize) -> bool {
    content(cfg, n) && cfg[format!("repeatEnabled{n}")].as_bool().unwrap_or(n == 1)
}

fn mode(cfg: &Value, n: usize) -> &'static str {
    match text(&cfg[format!("repeatMode{n}")]) {
        "clock" => "clock",
        "hours" => "hours",
        "messages" => "messages",
        _ => "minutes",
    }
}

fn maximum(unit: &str) -> i64 {
    match unit {
        "hours" => 720,
        "messages" => 100_000,
        _ => 43_200,
    }
}

fn interval(cfg: &Value, n: usize) -> i64 {
    cfg[format!("repeatInterval{n}")]
        .as_i64()
        .or_else(|| (n == 1).then(|| cfg["repeatMinutes"].as_i64()).flatten())
        .unwrap_or(60)
        .clamp(1, maximum(mode(cfg, n)))
}

fn clear(cfg: &mut Value, n: usize) {
    let key = field(n);
    for map in ["attachments", "buttons", "formatting"] {
        if let Some(values) = cfg[map].as_object_mut() {
            values.remove(&key);
        }
    }
    if let Some(map) = cfg.as_object_mut() {
        for prefix in [
            "repeatEnabled",
            "repeatInterval",
            "repeatMode",
            "repeatPoll",
            "repeatPinBy",
        ]
        .into_iter()
        .chain(calendar::KEYS)
        {
            map.remove(&format!("{prefix}{n}"));
        }
        map.remove(&key);
    }
    if n == 1 {
        cfg["repeatText"] = json!("");
        cfg["repeatMinutes"] = json!(60);
    }
}

pub fn change(config: &Value, key: &str, value: Option<&str>) -> Result<(Value, String), String> {
    if calendar::handles(key) {
        return calendar::change(config, key, value, chrono::Utc::now().timestamp());
    }
    let mut cfg = config.clone();
    let stale = "Откройте список сообщений заново.";
    if key == "repeatAdd" && value.is_none() {
        let n = SLOTS
            .into_iter()
            .find(|&i| !exists(&cfg, i))
            .ok_or("Можно добавить до 50 сообщений.")?;
        clear(&mut cfg, n);
        cfg[format!("repeatEnabled{n}")] = json!(false);
        cfg[format!("repeatMode{n}")] = json!("hours");
        cfg[format!("repeatInterval{n}")] = json!(24);
        return Ok((cfg, format!("repeat_{n}")));
    }
    if is_text_key(key) {
        let n = poll::index(key).ok_or(stale)?;
        if poll::source(config, n).is_object() {
            return Err(stale.into());
        }
        let input = value.ok_or(stale)?.trim();
        if input.is_empty() || input.encode_utf16().count() > 4096 {
            return Err("Пришлите текст длиной от 1 до 4096 символов.".into());
        }
        if !exists(config, n) && n != 1 {
            return Err(stale.into());
        }
        cfg[key] = json!(if input == "-" { "" } else { input });
        if !content(&cfg, n) {
            cfg[format!("repeatEnabled{n}")] = json!(false);
        }
        return Ok((cfg, format!("edit_{key}")));
    }
    let (base, param) = key.split_once('.').unwrap_or((key, ""));
    let (prefix, n) = [
        "repeatEnabled",
        "repeatPreset",
        "repeatInterval",
        "repeatMode",
        "repeatRemove",
    ]
    .iter()
    .find_map(|&p| base.strip_prefix(p).and_then(slot).map(|i| (p, i)))
    .ok_or(stale)?;
    if !exists(config, n) {
        return Err(stale.into());
    }
    match (prefix, param, value) {
        ("repeatEnabled", "", None) => {
            if !content(config, n) {
                return Err("Сначала добавьте текст, медиа, кнопки или опрос.".into());
            }
            cfg[base] = json!(!active(config, n));
            if cfg[base] == true && poll::source(config, n).is_object() {
                cfg[format!("repeatPoll{n}")]["pause"] = Value::Null;
            }
        }
        ("repeatPreset", arg, None) => cfg = times::preset(config, n, arg)?,
        ("repeatInterval", "", Some(_)) if mode(config, n) == "clock" => {
            return Err("Сначала выберите единицу интервала или измените точное время.".into());
        }
        ("repeatInterval", "", Some(raw)) => {
            let max = maximum(mode(config, n));
            let v = raw
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|v| (1..=max).contains(v))
                .ok_or_else(|| format!("Пришлите целое число от 1 до {max}."))?;
            cfg[base] = json!(v);
            if n == 1 && mode(config, n) == "minutes" {
                cfg["repeatMinutes"] = json!(v);
            }
        }
        ("repeatMode", "minutes" | "hours" | "messages", None) => {
            if mode(config, n) != param {
                cfg[base] = json!(param);
                let old = interval(config, n);
                let next = match (mode(config, n), param) {
                    ("clock", "hours") => 24,
                    ("clock", "minutes") => 60,
                    ("clock", "messages") => 50,
                    ("minutes", "hours") => (old + 59) / 60,
                    ("hours", "minutes") => old * 60,
                    _ => old,
                };
                cfg[format!("repeatInterval{n}")] = json!(next.clamp(1, maximum(param)));
            }
        }
        ("repeatRemove", "", None) => {
            clear(&mut cfg, n);
            return Ok((cfg, "repeat".into()));
        }
        _ => return Err(stale.into()),
    }
    Ok((cfg, format!("repeat_{n}")))
}

fn button(label: &str, data: String) -> Value {
    json!({"text":label, "callback_data":data})
}

fn screen(body: &str, rows: Vec<Vec<Value>>) -> Value {
    json!({"text":body, "parse_mode":"HTML", "reply_markup":{"inline_keyboard":rows}})
}

pub fn render(chat: i64, cfg: &Value, page: &str) -> Option<Value> {
    if let Some(key) = page.strip_prefix("edit_")
        && let Some(n) = poll::index(key)
        && poll::attached(cfg, key)
    {
        return render(chat, cfg, &format!("repeat_{n}"));
    }
    let go = |name: &str, dest: &str| vec![button(name, format!("s:{chat}:{dest}"))];
    let set = |name: &str, key: &str| button(name, format!("t:{chat}:{key}"));
    let back = |dest: &str| go("🔙 Назад", dest);
    if let Some(view) = times::render(chat, cfg, page) {
        return Some(view);
    }
    if let Some(n) = page.strip_prefix("repeat_dates_").and_then(slot) {
        if !exists(cfg, n) {
            return render(chat, cfg, "repeat");
        }
        return Some(dates::render(chat, cfg, n));
    }
    if let Some(n) = page.strip_prefix("repeat_calendar_").and_then(slot) {
        if !exists(cfg, n) {
            return render(chat, cfg, "repeat");
        }
        return Some(calendar::render(chat, cfg, n));
    }
    if page == "repeat" || page.starts_with("repeat_list_") {
        let entries = SLOTS.filter(|&n| exists(cfg, n)).collect::<Vec<_>>();
        let pages = entries.len().div_ceil(PAGE).max(1);
        let index = page
            .strip_prefix("repeat_list_")
            .and_then(|i| i.parse::<usize>().ok())
            .unwrap_or(0)
            .min(pages - 1);
        let mut rows = vec![];
        for &n in entries.iter().skip(index * PAGE).take(PAGE) {
            let key = field(n);
            let title = text(&cfg[&key])
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let title = if poll::source(cfg, n).is_object() {
                let q = text(&poll::source(cfg, n)["question"])
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("📊 {}", q.chars().take(36).collect::<String>())
            } else if title.is_empty() {
                if cfg["attachments"][&key].is_object() {
                    "📸 Медиа".into()
                } else if content(cfg, n) {
                    "🔠 URL-кнопки".into()
                } else {
                    "Новое сообщение".into()
                }
            } else {
                title.chars().take(36).collect::<String>()
            };
            let mark = if active(cfg, n) { "✅" } else { "❌" };
            let target = format!("s:{chat}:repeat_{n}");
            rows.push(vec![button(&format!("{mark} {n}. {title}"), target)]);
            rows.push(vec![
                set(
                    if active(cfg, n) {
                        "⏸ Остановить"
                    } else {
                        "▶️ Включить"
                    },
                    &format!("repeatEnabled{n}"),
                ),
                button("🗑 Удалить", format!("s:{chat}:repeat_delete_{n}")),
            ]);
        }
        if entries.len() < SLOTS.count() {
            rows.insert(0, vec![set("➕ Добавить сообщение", "repeatAdd")]);
        }
        let mut nav = vec![];
        if index > 0 {
            nav.push(button(
                "← Назад",
                format!("s:{chat}:repeat_list_{}", index - 1),
            ));
        }
        if index + 1 < pages {
            nav.push(button(
                "Далее →",
                format!("s:{chat}:repeat_list_{}", index + 1),
            ));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        rows.push(back("more"));
        return Some(screen(
            &format!(
                "🕑 <b>Публикации по расписанию</b>\n\nВ группе сейчас {}. Занято мест — {} из 50.\n\nВыберите сообщение, чтобы изменить текст, интервал или точное время отправки.",
                tgmoderator::zone::Zone::from(cfg)
                    .format(chrono::Utc::now().timestamp(), "%d.%m.%Y %H:%M"),
                entries.len()
            ),
            rows,
        ));
    }
    if let Some(n) = page.strip_prefix("repeat_delete_").and_then(slot) {
        if !exists(cfg, n) {
            return render(chat, cfg, "repeat");
        }
        let mut remove = set("🗑 Да, удалить", &format!("repeatRemove{n}"));
        remove["style"] = json!("danger");
        return Some(screen(
            &format!(
                "🗑 <b>Удалить сообщение №{n}?</b>\n\nСодержимое и расписание этой публикации будут удалены. Исходный опрос останется в переписке."
            ),
            vec![vec![remove], go("✖️ Отмена", &format!("repeat_{n}"))],
        ));
    }
    let n = slot(page.strip_prefix("repeat_")?)?;
    if !exists(cfg, n) {
        return render(chat, cfg, "repeat");
    }
    let key = field(n);
    let status = if active(cfg, n) {
        "Вкл ✅"
    } else {
        "Выкл ❌"
    };
    let (unit, amount) = (mode(cfg, n), interval(cfg, n));
    let suffix = match unit {
        "hours" => "ч.",
        "messages" => "сообщ.",
        _ => "мин.",
    };
    let choices = [
        ("minutes", "Минуты"),
        ("hours", "Часы"),
        ("messages", "Сообщения"),
    ]
    .map(|(id, label)| {
        let mut b = set(label, &format!("repeatMode{n}.{id}"));
        if unit == id {
            b["style"] = json!("success");
        }
        b
    });
    let label = if active(cfg, n) {
        "✖️ Отключить"
    } else {
        "✔️ Включить"
    };
    let p = poll::source(cfg, n);
    let mut rows = vec![vec![set(label, &format!("repeatEnabled{n}"))]];
    if !p.is_object() {
        rows.push(go("✍🏻 Настроить сообщение", &format!("edit_{key}")))
    }
    if !template_content(cfg, n) {
        let label = match (p.is_object(), cfg["lang"] == "en") {
            (true, true) => "📊 Replace poll",
            (true, false) => "📊 Заменить опрос",
            (false, true) => "📊 Poll",
            (false, false) => "📊 Опрос",
        };
        rows.push(vec![button(label, format!("poll:{chat}:{key}"))]);
    }
    rows.extend([
        vec![button(
            "👀 Полный предпросмотр",
            format!("v:{chat}:{key}.all"),
        )],
        vec![
            button("🕒 Время", format!("s:{chat}:repeat_clock_{n}")),
            button("🔁 Повторение", format!("s:{chat}:repeat_presets_{n}")),
        ],
        choices.to_vec(),
    ]);
    if unit != "clock" {
        rows.push(vec![button(
            &format!("🕑 Интервал · {amount} {suffix}"),
            format!("e:{chat}:repeatInterval{n}"),
        )]);
    }
    rows.extend([
        go("🗓 Расписание и параметры", &format!("repeat_calendar_{n}")),
        go("🗑 Удалить сообщение", &format!("repeat_delete_{n}")),
        back("repeat"),
    ]);
    let frequency = times::description(cfg, n);
    let mut details = poll::description(p);
    if cfg[format!("repeatPin{n}")] == true {
        details.push_str("\n📌 Закрепление включено");
    }
    if num(&cfg[format!("repeatDeleteAfter{n}")]) > 0 {
        details.push_str(&format!("\n⏱ Удаление {}", calendar::timer_label(cfg, n)));
    }
    Some(screen(
        &format!(
            "🕑 <b>Сообщение №{n}</b>\n\n<b>Статус:</b> {status}\n<b>Отправка:</b> {frequency}{details}\n\nВыберите точное время, интервал или число сообщений в группе."
        ),
        rows,
    ))
}

fn deadline(cfg: &Value, n: usize, now: i64) -> i64 {
    match mode(cfg, n) {
        "clock" => times::next(cfg, n, now).unwrap_or(0),
        "hours" => calendar::next(cfg, n, now, interval(cfg, n) * 3600),
        "messages" => 0,
        _ => calendar::next(cfg, n, now, interval(cfg, n) * 60),
    }
}

fn job_key(chat: i64, n: usize) -> String {
    format!("repeat:{chat}:{n}")
}

fn matches_schedule(job: &Value, cfg: &Value, n: usize) -> bool {
    job["mode"] == mode(cfg, n)
        && job["interval"] == interval(cfg, n)
        && job["calendar"] == calendar::signature(cfg, n)
        && job["poll"] == poll::source(cfg, n)["version"]
}

impl App {
    pub(crate) fn stop_repeats(&self, chat: i64, now: i64) -> Result<()> {
        let mut cfg = self.store.config(chat)?;
        let mut changed = false;
        if cfg["nightNotices"] == true {
            cfg["nightNotices"] = json!(false);
            changed = true;
        }
        for n in SLOTS {
            if active(&cfg, n) {
                cfg[format!("repeatEnabled{n}")] = json!(false);
                changed = true;
            }
        }
        if changed {
            self.store.save(chat, &cfg, now)?;
        }
        self.schedule_repeats(chat, &cfg, now)
    }

    pub fn schedule_repeats(&self, chat: i64, cfg: &Value, now: i64) -> Result<()> {
        if chat >= 0 {
            return Ok(());
        }
        self.schedule_night(chat, cfg, now)?;
        for n in SLOTS {
            let key = job_key(chat, n);
            // The expiry is the publication deadline. Read even an overdue job
            // so that restarting the bot never silently postpones a message.
            let previous = self.store.get(&key, 0)?;
            if !active(cfg, n) {
                if !previous.is_null() {
                    self.store.remove(&key)?;
                }
            } else if !matches_schedule(&previous, cfg, n) {
                let next = deadline(cfg, n, now);
                self.store.put(
                    &key,
                    &json!({
                        "chat":chat,"slot":n,"mode":mode(cfg,n),"interval":interval(cfg,n),
                        "count":0,"next":next,"calendar":calendar::signature(cfg,n),
                        "last":previous["last"],"poll":poll::source(cfg,n)["version"]
                    }),
                    next,
                )?;
            }
        }
        Ok(())
    }

    pub fn repeat_message(&self, chat: i64, cfg: &Value, now: i64) -> Result<()> {
        if chat >= 0 {
            return Ok(());
        }
        for n in SLOTS {
            if mode(cfg, n) != "messages" || !active(cfg, n) || !calendar::active_at(cfg, n, now) {
                continue;
            }
            let key = job_key(chat, n);
            let mut job = self.store.get(&key, 0)?;
            if !matches_schedule(&job, cfg, n) {
                self.schedule_repeats(chat, cfg, now)?;
                job = self.store.get(&key, 0)?;
            }
            let count = num(&job["count"]).saturating_add(1);
            job["count"] = json!(count);
            if count >= interval(cfg, n) && num(&job["next"]) == 0 {
                job["next"] = json!(now.max(1));
            }
            self.store.put(&key, &job, num(&job["next"]))?;
        }
        Ok(())
    }

    pub async fn sweep_repeats(&self, now: i64) -> Result<()> {
        for (key, mut job) in self.store.due("repeat:", now)? {
            let chat = num(&job["chat"]);
            let n = num(&job["slot"]) as usize;
            if chat >= 0 || !SLOTS.contains(&n) || key != job_key(chat, n) {
                self.store.remove(&key)?;
                continue;
            }
            let cfg = self.config(chat)?;
            if !active(&cfg, n) || !matches_schedule(&job, &cfg, n) {
                self.schedule_repeats(chat, &cfg, now)?;
                continue;
            }
            let clock = mode(&cfg, n) == "clock";
            let due = job["queuedFor"]
                .as_i64()
                .unwrap_or_else(|| num(&job["next"]));
            let queued = !job["queuedFor"].is_null()
                && (0..=CLOCK_QUEUE_SECS).contains(&now.saturating_sub(due));
            // On restart skip old slots unless this post was actually queued
            // during its minute. Never turn downtime into a backlog.
            if clock && !queued && now.div_euclid(60) != due.div_euclid(60) {
                let next = deadline(&cfg, n, now.div_euclid(60) * 60 - 1);
                job["queuedFor"].take();
                job["next"] = json!(next);
                self.store.put(&key, &job, next)?;
                if next == 0 || next > now {
                    continue;
                }
            }
            if !calendar::active_at(&cfg, n, now) {
                let next = if clock {
                    deadline(&cfg, n, now)
                } else {
                    calendar::opening(&cfg, n, now).unwrap_or(0)
                };
                job["queuedFor"].take();
                job["next"] = json!(next);
                self.store.put(&key, &job, next)?;
                continue;
            }
            // Stagger coinciding announcements instead of publishing a burst after restart.
            let cooldown = format!("post-delay:{chat}");
            if self.store.get(&cooldown, now)? == true {
                if clock && !queued {
                    job["queuedFor"] = job["next"].clone();
                    self.store.put(&key, &job, num(&job["next"]))?;
                }
                continue;
            }
            let name = field(n);
            let source = text(&cfg[&name]).to_ascii_lowercase();
            let context = if source.contains("{group}")
                || source.contains("{title}")
                || source.contains("{groupname}")
            {
                self.api
                    .call("getChat", json!({"chat_id":chat}))
                    .await
                    .unwrap_or_else(|_| json!({"id":chat}))
            } else {
                json!({"id":chat})
            };
            // Settings may change during getChat. Do not send an old
            // announcement after it has been disabled or edited.
            let latest = self.config(chat)?;
            if cfg != latest || self.store.get(&key, 0)?["next"] != job["next"] {
                continue;
            }
            self.store.put(&cooldown, &json!(true), now + 4)?;
            let thread = cfg[format!("repeatTopic{n}")]
                .as_i64()
                .or_else(|| cfg["defaultTopic"].as_i64());
            let mut observed = vec![];
            let outcome = if poll::source(&cfg, n).is_object() {
                self.post_poll(chat, &cfg, n, now, thread).await
            } else {
                templates::send_observed(
                    &self.api,
                    (chat, thread),
                    &cfg,
                    &name,
                    crate::rich_text::configured(&cfg, &name, &Value::Null, &context),
                    "all",
                    |sent| observed.push(num(&sent["message_id"])),
                )
                .await
            };
            // Retain messages counted during the upload without overwriting a
            // schedule changed by an administrator.
            let saved = self.store.get(&key, 0)?;
            if saved["next"] != job["next"] || !matches_schedule(&saved, &cfg, n) {
                continue;
            }
            job = saved;
            let mut replace = vec![];
            let partial = outcome.is_err() && !observed.is_empty();
            if partial || outcome.is_ok() {
                job["partial"] = json!(partial);
            }
            let mut posted = observed;
            if let Ok(ids) = &outcome
                && !ids.is_empty()
            {
                if cfg[format!("repeatReplace{n}")] == true
                    && self.config(chat)?[format!("repeatReplace{n}")] == true
                {
                    replace = job["last"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_i64)
                        .filter(|id| *id > 0 && !ids.contains(id))
                        .collect();
                }
                job["last"] = json!(ids);
                posted.clone_from(ids);
            }
            if let Err(err) = &outcome
                && partial
            {
                eprintln!("Telegram принял только часть публикации №{n}: {err}");
                if let Some(wait) = crate::api::retry_after(err) {
                    self.store.put(&cooldown, &json!(true), now + wait.max(4))?;
                }
            }
            let scheduled = job["queuedFor"]
                .take()
                .as_i64()
                .unwrap_or_else(|| num(&job["next"]));
            let next = match outcome {
                Err(err) if !partial => {
                    eprintln!("Не удалось отправить повторяющееся сообщение: {err}");
                    let retry = crate::api::retry_after(&err);
                    if let Some(wait) = retry {
                        self.store.put(&cooldown, &json!(true), now + wait.max(4))?;
                    }
                    let at = now + retry.unwrap_or(60);
                    if !clock {
                        at
                    } else if retry.is_some() && at.saturating_sub(scheduled) <= CLOCK_QUEUE_SECS {
                        // Only an explicit rejection is safe to retry. Keep
                        // the original limit even across consecutive 429s.
                        job["queuedFor"] = json!(scheduled);
                        at
                    } else {
                        deadline(&cfg, n, at - 1)
                    }
                }
                // Retrying a multipart upload from the beginning would
                // duplicate the part already visible in Telegram.
                _ if mode(&cfg, n) == "messages" => {
                    let step = interval(&cfg, n);
                    let count = (num(&job["count"]) - step).max(0);
                    job["count"] = json!(count);
                    if count >= step { now + 1 } else { 0 }
                }
                _ => deadline(&cfg, n, now),
            };
            let next = if next == 0 || clock {
                next
            } else {
                calendar::opening(&cfg, n, next).unwrap_or(0)
            };
            job["next"] = json!(next);
            self.store.put(&key, &job, next)?;
            // Persist the next deadline before any follow-up call. A failed
            // pin must not cause another copy of a delivered post to be sent.
            if let Some(&first) = posted.first() {
                let seconds = num(&cfg[format!("repeatDeleteAfter{n}")]);
                if seconds > 0 {
                    self.store.track_post(
                        chat,
                        &posted,
                        n,
                        now,
                        seconds,
                        thread.unwrap_or_default(),
                    )?;
                }
                if !partial && cfg[format!("repeatPin{n}")] == true {
                    let result = self.pin_scheduled(chat, n, first, &cfg).await;
                    let mut current = self.store.get(&key, 0)?;
                    if current["last"] == job["last"] {
                        current["pinFailed"] = json!(result.is_err());
                        self.store.put(&key, &current, num(&current["next"]))?;
                    }
                    if let Err(e) = result {
                        if let Some(wait) = crate::api::retry_after(&e) {
                            self.store.put(&cooldown, &json!(true), now + wait.max(4))?;
                        }
                        eprintln!("Не удалось закрепить публикацию №{n}: {e}");
                    }
                }
            }
            if !replace.is_empty()
                && let Err(e) = self.delete_batch(chat, &replace).await
            {
                eprintln!("Не удалось удалить предыдущую публикацию: {e}");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Api;
    use std::{cell::RefCell, rc::Rc};
    use tgmoderator::storage::Store;

    const CHAT: i64 = -10012345;

    #[test]
    fn slots_have_independent_settings_and_removal_clears_the_template() {
        let (cfg, page) = change(
            &json!({"repeatText":"Первый","repeatMinutes":120}),
            "repeatAdd",
            None,
        )
        .unwrap();
        assert_eq!(page, "repeat_2");
        assert!(change(&cfg, "repeatEnabled2", None).is_err());
        assert!(change(&cfg, "repeatInterval2", Some("0")).is_err());
        assert!(change(&cfg, "repeatMode2.invalid", None).is_err());
        let (cfg, _) = change(&cfg, "repeatMode1.hours", None).unwrap();
        assert_eq!(interval(&cfg, 1), 2);
        let (mut cfg, _) = change(&cfg, "repeatText2", Some("Второй")).unwrap();
        cfg["attachments"]["repeatText2"] = json!({"file_id":"xyz","type":"photo"});
        cfg["buttons"]["repeatText2"] = json!([[{"text":"Сайт","url":"https://example.org"}]]);
        let (cfg, _) = change(&cfg, "repeatEnabled2", None).unwrap();
        assert!(active(&cfg, 2));
        let confirm = render(CHAT, &cfg, "repeat_delete_2").unwrap();
        assert_eq!(
            confirm["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
            format!("t:{CHAT}:repeatRemove2")
        );
        let (cfg, _) = change(&cfg, "repeatRemove2", None).unwrap();
        assert!(!exists(&cfg, 2) && active(&cfg, 1));
        assert!(cfg["attachments"]["repeatText2"].is_null());
        assert!(cfg["buttons"]["repeatText2"].is_null());
        assert_eq!(change(&cfg, "repeatAdd", None).unwrap().1, "repeat_2");
        for bad in [
            "repeatText1",
            "repeatText0",
            "repeatText51",
            "repeatText02",
            "repeatText.2",
        ] {
            assert!(!is_text_key(bad));
        }
    }

    #[tokio::test]
    async fn clock_and_message_jobs_survive_rescheduling_and_send_media_without_text() -> Result<()>
    {
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAA")?;
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        api.mock = Some(Box::new(move |method, body| {
            log.borrow_mut().push((method.to_owned(), body.clone()));
            Ok(json!({"message_id":42}))
        }));
        let app = App {
            api,
            store: Store::open(":memory:")?,
            models: None,
            bot: json!({"id":999}),
        };
        let mut cfg = json!({"repeatText":"Раз в минуту","repeatMinutes":1,"defaultTopic":23,
            "repeatEnabled2":true,"repeatMode2":"messages","repeatInterval2":2,
            "repeatEnabled3":true,"repeatMode3":"hours","repeatInterval3":1,"repeatText3":"Час",
            "attachments":{"repeatText2":{"type":"photo","file_id":"photo-id"}},
            "buttons":{"repeatText2":[[{"text":"Сайт","url":"https://example.org"}]]}});
        app.store.save(CHAT, &cfg, 100)?;
        app.schedule_repeats(CHAT, &cfg, 100)?;
        app.repeat_message(CHAT, &cfg, 101)?;
        app.schedule_repeats(CHAT, &cfg, 102)?;
        app.sweep_repeats(102).await?;
        assert!(sent.borrow().is_empty());
        app.repeat_message(CHAT, &cfg, 103)?;
        app.repeat_message(CHAT, &cfg, 103)?;
        app.sweep_repeats(104).await?;
        assert_eq!(sent.borrow()[0].0, "sendPhoto");
        assert_eq!(sent.borrow()[0].1["photo"], "photo-id");
        assert_eq!(sent.borrow()[0].1["message_thread_id"], 23);
        assert!(sent.borrow()[0].1["reply_markup"].is_object());
        assert_eq!(app.store.get(&job_key(CHAT, 2), 0)?["count"], 1);
        app.schedule_repeats(CHAT, &cfg, 170)?;
        app.sweep_repeats(170).await?;
        app.sweep_repeats(170).await?;
        assert_eq!(sent.borrow().len(), 2);
        assert_eq!(sent.borrow()[1].1["text"], "Раз в минуту");
        cfg["repeatEnabled1"] = json!(false);
        app.store.save(CHAT, &cfg, 171)?;
        app.schedule_repeats(CHAT, &cfg, 171)?;
        app.sweep_repeats(3700).await?;
        assert_eq!(sent.borrow().len(), 3);
        assert_eq!(sent.borrow()[2].1["text"], "Час");
        Ok(())
    }
}
