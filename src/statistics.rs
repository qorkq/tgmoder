//! Membership totals come from Telegram. The event balance is a distinct
//! measure and is used only when there are too few daily totals for a curve.
use crate::{
    api::Api,
    app::{App, Context, num},
    membership_chart,
};
use anyhow::{Context as _, Result};
use serde_json::json;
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
        if current.is_some() {
            self.store.put(
                &format!("{PREFIX}{group}"),
                &json!({"group":group,"until":now+30*DAY}),
                due(group, now),
            )?;
        }
        let count = current
            .map(|n| format!("👥 Участников сейчас — {n}\n\n"))
            .unwrap_or_default();
        let text = format!("{count}{}", crate::actions::report(&observed, now, None));
        if !chart {
            self.send(&text, json!({})).await?;
            return Ok(());
        }
        let samples = self.store.population(group, now)?;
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
    pub(crate) async fn sample_groups(&self, now: i64) -> Result<()> {
        let Some((key, record)) = self.store.due(PREFIX, now)?.into_iter().next() else {
            return Ok(());
        };
        let group = num(&record["group"]);
        if group >= 0 || key != format!("{PREFIX}{group}") || num(&record["until"]) <= now {
            self.store.remove_state(&key, &record)?;
            return Ok(());
        }
        let next = if sample(&self.api, &self.store, group, now).await.is_ok() {
            due(group, now)
        } else {
            now + 3600
        };
        self.store.replace_state(&key, &record, &record, next)?;
        Ok(())
    }
}
