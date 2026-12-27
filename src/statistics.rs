//! Membership totals come from Telegram. The event balance is a distinct
//! measure and is used only when there are too few daily totals for a curve.
use crate::{
    api::Api,
    app::{App, Context, num},
    membership_chart,
};
use anyhow::{Context as _, Result};
use serde_json::json;
use std::fmt::Write;
use tgmoderator::storage::Store;

const DAY: i64 = 86400;
const PREFIX: &str = "population:";

fn due(group: i64, now: i64) -> i64 {
    (now.div_euclid(DAY) + 1) * DAY + group.rem_euclid(600)
}

async fn sample(api: &Api, store: &Store, group: i64, now: i64) -> Result<i64> {
    let members = api
        .call("getChatMemberCount", json!({"chat_id":group}))
        .await?
        .as_i64()
        .filter(|n| *n > 0)
        .context("Telegram не вернул число участников.")?;
    store.record_population(group, now, members)?;
    Ok(members)
}

fn stamp(day: i64) -> String {
    chrono::DateTime::from_timestamp(day.saturating_mul(DAY), 0)
        .map(|date| date.format("%d.%m.%Y").to_string())
        .unwrap_or_default()
}

fn movement(current: i64, previous: i64) -> String {
    let change = current - previous;
    if change == 0 {
        return "без изменений".into();
    }
    let percentage = 100.0 * (change as f64) / (previous as f64);
    let formatted = if percentage.abs() < 0.05 {
        "менее 0,1".to_string()
    } else {
        format!("{:.1}", percentage.abs()).replace('.', ",")
    };
    let sign = if change > 0 { "+" } else { "−" };
    format!("{sign}{} ({formatted}%)", change.unsigned_abs())
}

fn growth(samples: &[(i64, i64)], current: Option<i64>, now: i64) -> String {
    let today = now.div_euclid(DAY);
    let Some(current) = current else {
        return samples
            .iter()
            .rev()
            .find(|(d, n)| *d <= today && *n > 0)
            .map(|&(day, n)| {
                format!(
                    "👥 Последний замер · {} · {n}\nОбновить численность сейчас не удалось.\n\n",
                    stamp(day)
                )
            })
            .unwrap_or_else(|| "Telegram пока не вернул число участников.\n\n".into());
    };
    let mut body = format!("👥 Участников сейчас — {current}");
    for (days, label) in [(1, "За сутки"), (7, "За 7 дней"), (10, "За 10 дней")]
    {
        let then = today - days;
        if let Some((_, previous)) = samples.iter().find(|(day, n)| *day == then && *n > 0) {
            let _ = write!(
                body,
                "\n{label} · {}  (было {previous})",
                movement(current, *previous)
            );
        } else if days == 10 {
            if let Some((start, _)) = samples.iter().find(|(d, n)| *d <= today && *n > 0)
                && *start > then
            {
                let _ = write!(
                    body,
                    "\nПервое сравнение за 10 дней — {}.",
                    stamp(start + days)
                );
            } else {
                let _ = write!(
                    body,
                    "\nЗа {} нет замера для сравнения за 10 дней.",
                    stamp(then)
                );
            }
        }
    }
    body.push_str("\n\n");
    body
}

fn monitor(store: &Store, group: i64, now: i64, next: i64) -> Result<()> {
    store.put(
        &format!("{PREFIX}{group}"),
        &json!({"group":group,"until":now+30*DAY}),
        next.max(1),
    )
}

impl Context<'_> {
    pub(crate) async fn membership_stats(&self, chart: bool, args: &str) -> Result<()> {
        let group = self.group();
        let now = self.now;
        let days = match args.trim() {
            "" | "14" => 14,
            "7" => 7,
            "30" => 30,
            _ if chart => {
                self.send(
                    "Укажите 7, 14 или 30 дней. Например, /graphic 30.",
                    json!({}),
                )
                .await?;
                return Ok(());
            }
            _ => 14,
        };
        let observed = self.store.trend(group, now)?;
        let current = sample(self.api, self.store, group, now).await.ok();
        let next = if current.is_some() {
            due(group, now)
        } else {
            now + 3600
        };
        monitor(self.store, group, now, next)?;
        let samples = self.store.population(group, now)?;
        let count = growth(&samples, current, now);
        let text = format!("{count}{}", crate::actions::report(&observed, now, None));
        if !chart {
            self.send(&text, json!({})).await?;
            return Ok(());
        }
        let report = membership_chart::Series::new(&observed, &samples, now, days);
        if let Ok(Ok(bytes)) =
            tokio::task::spawn_blocking(move || membership_chart::draw(&report)).await
        {
            let mut payload = json!({"chat_id":group,"text":text});
            if self.message["is_topic_message"] == true {
                payload["message_thread_id"] = self.message["message_thread_id"].clone();
            }
            match self.api.photo(payload, bytes).await {
                Ok(_) => return Ok(()),
                Err(e) if e.downcast_ref::<reqwest::Error>().is_some() => return Err(e),
                Err(e) => eprintln!("Не удалось отправить график: {e}"),
            }
        }
        self.send(
            &format!(
                "{count}{}",
                crate::actions::report(&observed, now, Some(days))
            ),
            json!({"parse_mode":"HTML"}),
        )
        .await?;
        Ok(())
    }
}

impl App {
    /// Start after the bot gets admin access, without making Telegram wait for
    /// a statistics request while delivering the membership event.
    pub(crate) fn track_population(&self, group: i64, now: i64) -> Result<()> {
        let sampled = self
            .store
            .population(group, now)?
            .last()
            .is_some_and(|(day, _)| *day == now.div_euclid(DAY));
        monitor(
            &self.store,
            group,
            now,
            if sampled { due(group, now) } else { now },
        )
    }

    pub(crate) async fn sample_groups(&self, now: i64) -> Result<()> {
        let Some((key, record)) = self.store.due(PREFIX, now)?.into_iter().next() else {
            return Ok(());
        };
        let group = num(&record["group"]);
        if group >= 0 || key != format!("{PREFIX}{group}") || num(&record["until"]) <= now {
            self.store.remove_state(&key, &record)?;
            return Ok(());
        }
        let next = match sample(&self.api, &self.store, group, now).await {
            Ok(_) => due(group, now),
            Err(error) if crate::api::rejected(&error, "getChatMemberCount", 403) => {
                self.store.remove_state(&key, &record)?;
                return Ok(());
            }
            Err(error) => now + crate::api::retry_after(&error).unwrap_or(3600).max(1),
        };
        self.store.replace_state(&key, &record, &record, next)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_compare_only_exact_utc_dates_and_never_fill_gaps() {
        let now = 24 * DAY + 30;
        let samples = [(12, 91), (14, 100), (17, 90), (19, 20), (23, 99), (24, 99)];
        let result = growth(&samples, Some(99), now);
        assert!(result.contains("без изменений"));
        assert!(result.contains("За 7 дней · +9 (10,0%)"));
        assert!(result.contains("За 10 дней · −1 (1,0%)"));
        let gap = growth(&[(12, 91), (13, 55), (15, 123), (24, 100)], Some(100), now);
        assert!(gap.contains("15.01.1970"));
        assert!(!gap.contains("%"));
        let none = growth(&[(23, 99), (24, 98)], Some(98), now);
        assert!(none.contains("03.02.1970"));
        let unavailable = growth(&samples, None, now);
        assert!(unavailable.contains("Последний замер"));
        assert!(!unavailable.contains("сейчас —"));
        assert!(!growth(&[(14, 0)], Some(100), now).contains("%"));
        assert!(movement(10_000_001, 10_000_000).contains("менее 0,1%"));
    }
}
