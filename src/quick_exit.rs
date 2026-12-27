//! Remember the service post and all parts of the welcome for this specific
//! arrival. Neither private greetings nor multi-member join posts belong here.
use crate::app::{App, Context, num};
use anyhow::Result;
use serde_json::{Value, json};

const KEEP: i64 = 48 * 3600;

fn key(group: i64, user: i64) -> String {
    format!("quick-posts:{group}:{user}")
}

impl Context<'_> {
    pub(crate) fn record_welcome(&self, ids: &[i64]) -> Result<()> {
        if self.config["quickClean"] != true || ids.is_empty() {
            return Ok(());
        }
        let (group, uid) = (self.group(), self.actor());
        let Some(joined) = self
            .store
            .get(&format!("recentJoin:{group}:{uid}"), self.now)?
            .as_i64()
        else {
            return Ok(());
        };
        let k = key(group, uid);
        let mut state = self.store.get(&k, self.now)?;
        if state["join"] != joined {
            state = json!({"join":joined});
        }
        state["welcome"] = json!(ids);
        state["sent"] = json!(self.now);
        self.store.put(&k, &state, self.now + KEEP)
    }

    pub(crate) async fn clear_arrival(&self, joined: &Value, voluntary: bool) -> Result<bool> {
        let (group, uid) = (self.group(), self.actor());
        let k = key(group, uid);
        let state = self.store.get(&k, self.now)?;
        self.store.remove(&k)?;
        if !voluntary || self.config["quickClean"] != true || !joined.is_i64() {
            return Ok(false);
        }
        // chat_member and the leave message may arrive in either order.
        self.store.put(
            &format!("quick-left:{group}:{uid}"),
            &json!(self.event_time()),
            self.now + 300,
        )?;
        if state["join"] != *joined {
            return Ok(true);
        }
        let mut ids = Vec::new();
        if num(&state["sent"]) > self.now - KEEP
            && let Some(parts) = state["welcome"].as_array()
        {
            ids.extend(parts.iter().filter_map(Value::as_i64).filter(|id| *id > 0));
        }
        let greeting_count = ids.len();
        if num(joined) > self.now - KEEP
            && let Some(mid) = state["service"].as_i64().filter(|v| *v > 0)
        {
            ids.push(mid);
        }
        if ids.is_empty() {
            return Ok(true);
        }
        let result = self
            .api
            .call("deleteMessages", json!({"chat_id":group,"message_ids":ids}))
            .await;
        let removed = match result {
            Ok(data) => data == true,
            Err(ref err)
                if greeting_count > 0
                    && ids.len() > greeting_count
                    && (crate::api::rejected(err, "deleteMessages", 400)
                        || crate::api::rejected(err, "deleteMessages", 403)) =>
            {
                // Even without rights to remove the service post the bot may
                // still remove its own greeting.
                ids.truncate(greeting_count);
                self.api
                    .call("deleteMessages", json!({"chat_id":group,"message_ids":ids}))
                    .await
                    .is_ok_and(|v| v == true)
            }
            Err(_) => false,
        };
        if removed {
            self.store.finish_deletions(group, &ids, None)?;
            if greeting_count > 0 {
                self.store.remove_state(
                    &format!("notice:{group}:{group}:welcome"),
                    &state["welcome"],
                )?;
            }
        } else {
            eprintln!("Не удалось удалить сообщения при быстром выходе в группе {group}.");
        }
        Ok(true)
    }
}

impl App {
    pub(crate) fn quick_service(&self, m: &Value, config: &Value, now: i64) -> Result<bool> {
        if config["quickClean"] != true || num(&m["message_id"]) <= 0 {
            return Ok(false);
        }
        let group = num(&m["chat"]["id"]);
        let at = m["date"]
            .as_i64()
            .filter(|d| *d > 0 && *d <= now + 60)
            .unwrap_or(now);
        if at <= now - KEEP {
            return Ok(false);
        }
        if let Some([user]) = m["new_chat_members"].as_array().map(Vec::as_slice) {
            let uid = num(&user["id"]);
            if uid <= 0 || user["is_bot"] == true {
                return Ok(false);
            }
            let Some(joined) = self
                .store
                .get(&format!("recentJoin:{group}:{uid}"), now)?
                .as_i64()
            else {
                return Ok(false);
            };
            if joined.abs_diff(at) > 2 {
                return Ok(false);
            }
            let k = key(group, uid);
            let mut state = self.store.get(&k, now)?;
            if state["join"] != joined {
                state = json!({"join":joined});
            }
            state["service"] = m["message_id"].clone();
            self.store.put(&k, &state, now + KEEP)?;
        }
        if let Some(uid) = m["left_chat_member"]["id"].as_i64().filter(|u| *u > 0) {
            let marker = format!("quick-left:{group}:{uid}");
            let previous = self.store.get(&marker, now)?;
            if m["from"]["id"] == uid
                && previous.as_i64().is_some_and(|date| date.abs_diff(at) <= 2)
                && self.store.get(&format!("membership:{group}:{uid}"), now)?["kind"] == "leave"
            {
                self.store.remove_state(&marker, &previous)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
}
