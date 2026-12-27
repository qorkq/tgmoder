//! Keep the Telegram offset ordered. Consecutive guard queries have a short
//! deadline, so unrelated applicants can be checked in parallel. Every other
//! update (especially changes to settings or membership) acts as a barrier.
use crate::{
    Value,
    app::{App, num},
};
use anyhow::Result;
use chrono::Utc;
use futures_util::{StreamExt, stream};
use serde_json::json;
use std::collections::BTreeMap;

fn applicant(update: &Value) -> Option<(i64, i64)> {
    let request = &update["chat_join_request"];
    let group = num(&request["chat"]["id"]);
    let user = num(&request["from"]["id"]);
    (group < 0 && user > 0 && request["query_id"].as_str().is_some_and(|s| !s.is_empty()))
        .then_some((group, user))
}

impl App {
    async fn dispatch_one(&self, update: &Value) {
        let now = Utc::now().timestamp();
        if let Err(e) = self.update(update, now).await {
            eprintln!("Не удалось обработать событие {}: {e}", update["update_id"]);
        }
    }

    pub(crate) async fn dispatch_batch(
        &self,
        batch: &[Value],
        key: &str,
        mut offset: i64,
        stop: &crate::Stop,
    ) -> Result<i64> {
        let mut pending = batch
            .iter()
            .filter(|v| v["update_id"].as_i64().is_some())
            .peekable();
        while let Some(update) = pending.next() {
            if stop.requested() {
                break;
            }
            let id = num(&update["update_id"]);
            if id < offset {
                continue;
            }
            if let Some(person) = applicant(update) {
                let mut groups = BTreeMap::new();
                groups.insert(person, vec![update]);
                offset = id + 1;
                while let Some(next) = pending.peek()
                    && let Some(who) = applicant(next)
                {
                    let id = num(&next["update_id"]);
                    if id >= offset {
                        groups.entry(who).or_default().push(*next);
                        offset = id + 1;
                    }
                    pending.next();
                }
                // A restart may replay an unfinished batch. The query ID is
                // recorded by request() before advancing the Telegram offset.
                stream::iter(groups.into_values())
                    .for_each_concurrent(12, |requests| async move {
                        for request in requests {
                            self.dispatch_one(request).await;
                        }
                    })
                    .await;
            } else {
                self.dispatch_one(update).await;
                offset = id + 1;
            }
            // Telegram may randomize the next ID after a week without updates.
            self.store
                .put(key, &json!(offset), Utc::now().timestamp() + 6 * 86400)?;
        }
        Ok(offset)
    }
}
