//! Telegram measures the ten-second window from the join request, including
//! time spent in the update queue. Only the initial response has this limit.
use crate::app::Context;
use anyhow::{Context as _, Result};
use serde_json::Value;
use tokio::time::{Duration, Instant, timeout_at};

pub(crate) fn age(request: &Value, now: i64) -> i64 {
    request["date"]
        .as_i64()
        .filter(|t| *t > 0)
        .map_or(0, |t| now.saturating_sub(t).max(0))
}

pub(crate) struct Window {
    end: Instant,
}

impl Window {
    pub(crate) fn new(request: &Value, now: i64) -> Self {
        // Telegram dates have one-second precision. Leave a margin for the
        // fractional second and reserve time for the final API call.
        let seconds = 10 - age(request, now).min(10);
        let budget = Duration::from_secs(seconds as u64).saturating_sub(Duration::from_millis(800));
        Self {
            end: Instant::now() + budget,
        }
    }

    pub(crate) fn work(&self, maximum: u64) -> Option<Duration> {
        let available = self
            .end
            .saturating_duration_since(Instant::now())
            .saturating_sub(Duration::from_secs(2));
        (available >= Duration::from_millis(500))
            .then(|| available.min(Duration::from_secs(maximum)))
    }

    pub(crate) async fn answer(
        &self,
        ctx: &Context<'_>,
        query: &str,
        decision: &str,
    ) -> Result<()> {
        timeout_at(self.end, ctx.answer_join_query(query, decision))
            .await
            .context("Истёк срок первого ответа стража.")?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_the_remaining_time_is_available_for_slow_checks() {
        let task = |date| Window::new(&json!({"date":date}), 100).work(6);
        assert_eq!(task(101), Some(Duration::from_secs(6)));
        assert_eq!(task(100), Some(Duration::from_secs(6)));
        let rest = task(94).unwrap();
        assert!(rest > Duration::from_millis(500) && rest <= Duration::from_millis(1200));
        for date in [92, 91, 90, 1] {
            assert_eq!(task(date), None)
        }
        assert_eq!(age(&json!({}), 100), 0);
    }
}
