//! Only enabled groups queue scans. A background result may act on the exact
//! message revision it saw, after roles and the current policy are rechecked.
use crate::{
    app::{App, Context, num, text},
    local_models::{self, Job},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::VecDeque, path::Path};
use tgmoderator::engine;

const MAX_FILE: i64 = 8 * 1024 * 1024;
const TTL: i64 = 120;
fn key(chat: i64, mid: i64) -> String {
    format!("scan:{chat}:{mid}")
}
fn enabled(cfg: &Value) -> bool {
    cfg["scanMedia"] == true
        && matches!(
            text(&cfg["porn"]),
            "delete" | "warn" | "kick" | "mute" | "ban"
        )
}
fn usable(v: &Value) -> bool {
    v["file_id"]
        .as_str()
        .is_some_and(|s| !s.is_empty() && s.len() <= 1024)
        && v["file_size"]
            .as_i64()
            .is_none_or(|n| (1..=MAX_FILE).contains(&n))
}
fn select(m: &Value) -> Option<&Value> {
    if let Some(sizes) = m["photo"].as_array() {
        let mut options = sizes.iter().filter(|s| usable(s)).collect::<Vec<_>>();
        options.sort_by_key(|s| num(&s["width"]).max(num(&s["height"])));
        return options
            .iter()
            .copied()
            .find(|s| num(&s["width"]).min(num(&s["height"])) >= 320)
            .or_else(|| options.last().copied());
    }
    for kind in ["animation", "video", "video_note", "sticker", "document"] {
        let file = &m[kind];
        if !file.is_object() {
            continue;
        }
        if kind == "document"
            && !matches!(
                text(&file["mime_type"]),
                "image/jpeg"
                    | "image/png"
                    | "image/webp"
                    | "image/gif"
                    | "video/mp4"
                    | "video/webm"
            )
        {
            continue;
        }
        if usable(file) && file["is_animated"] != true {
            return Some(file);
        }
        if usable(&file["thumbnail"]) {
            return Some(&file["thumbnail"]);
        }
    }
    None
}

pub(crate) struct Scan {
    pub(crate) chat: Value,
    user: Value,
    message: Value,
    files: VecDeque<(String, Option<String>)>,
    key: String,
    state: Value,
}

impl Context<'_> {
    pub(crate) fn queue_scan(&self) -> Result<()> {
        let Some(queue) = self.models else {
            return Ok(());
        };
        if !enabled(self.config) {
            return Ok(());
        }
        let analyzed = tgmoderator::article::projected(self.message);
        let m = analyzed.as_ref();
        let mut files = VecDeque::new();
        for file in std::iter::once(m)
            .chain(m["article_media"].as_array().into_iter().flatten())
            .filter_map(select)
            .take(50)
        {
            let id = text(&file["file_id"]).to_string();
            let cache = file["file_unique_id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() < 256)
                .map(|v| format!("score:v1:{}:{v}", self.group()));
            if !files
                .iter()
                .any(|(old, key)| old == &id || (cache.is_some() && key == &cache))
            {
                files.push_back((id, cache));
            }
        }
        if files.is_empty() {
            return Ok(());
        }
        let mid = num(&m["message_id"]);
        if mid <= 0 || self.group() >= 0 {
            return Ok(());
        }
        let key = key(self.group(), mid);
        let state = json!({"nonce":format!("{:032x}",rand::random::<u128>()),"action":self.config["porn"],"at":self.now});
        let job = Scan {
            chat: self.chat.clone(),
            user: self.user.clone(),
            message: json!({"message_id":mid,
            "sender_chat":m["sender_chat"],"is_topic_message":m["is_topic_message"],"message_thread_id":m["message_thread_id"]}),
            files,
            key: key.clone(),
            state: state.clone(),
        };
        if queue.try_send(Job::Media(job)).is_ok() {
            self.store.put(&key, &state, self.now + TTL)?;
        } else {
            eprintln!("Очередь проверки медиа заполнена. Сообщение оставлено без изменений.");
        }
        Ok(())
    }
}

impl App {
    pub(crate) fn invalidate_scan(&self, m: &Value) -> Result<()> {
        if self.models.is_some() {
            self.store
                .remove(&key(num(&m["chat"]["id"]), num(&m["message_id"])))?;
        }
        Ok(())
    }
}

impl Scan {
    async fn classify(&self, app: &App, path: &Path, now: i64) -> Result<f64> {
        let (file, cache) = self
            .files
            .front()
            .ok_or_else(|| anyhow::anyhow!("Пустое задание проверки медиа."))?;
        if let Some(key) = cache
            && let Some(score) = app
                .store
                .get(key, now)?
                .as_f64()
                .filter(|s| (0.0..=1.0).contains(s))
        {
            return Ok(score);
        }
        let bytes = app.api.download(file, MAX_FILE as usize).await?;
        let answer = local_models::request(path, 1, &bytes).await?;
        let score = answer["score"].as_f64().filter(|s| (0.0..=1.0).contains(s));
        ensure!(
            score.is_some() && (1..=3).contains(&num(&answer["frames"])),
            "Неполный ответ модели"
        );
        if let Some(key) = cache {
            app.store.put(key, &answer["score"], now + 6 * 3600)?;
        }
        Ok(score.unwrap())
    }

    pub(crate) async fn process(mut self, app: &App, path: &Path) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        if self.state != app.store.get(&self.key, now)?
            || !enabled(&app.config(num(&self.chat["id"]))?)
        {
            return Ok(());
        }
        let result = match self.classify(app, path, now).await {
            Ok(score) => self.apply(app, score).await,
            Err(e) => Err(e),
        };
        self.files.pop_front();
        let now = chrono::Utc::now().timestamp();
        // One file per turn keeps large articles from blocking unrelated
        // translations. A hit consumes the common ticket for the whole post.
        if !self.files.is_empty()
            && self.state == app.store.get(&self.key, now)?
            && let Some(queue) = &app.models
        {
            if let Err(e) = queue.try_send(Job::Media(self)) {
                if let Job::Media(job) = e.into_inner() {
                    app.store.consume_preview(&job.key, &job.state, now)?;
                }
                eprintln!("Нет места для продолжения проверки медиа.");
            }
        } else {
            app.store.consume_preview(&self.key, &self.state, now)?;
        }
        result
    }

    pub(crate) async fn apply(&self, app: &App, score: f64) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        if self.state != app.store.get(&self.key, now)? || !(0.0..=1.0).contains(&score) {
            return Ok(());
        }
        let group = num(&self.chat["id"]);
        let member = if self.message["sender_chat"].is_object() {
            Value::Null
        } else {
            app.store.member(group, num(&self.user["id"]))?
        };
        let role = member["role"].as_str().unwrap_or("user");
        if !matches!(role, "user" | "free") {
            return Ok(());
        }
        let policy = app.config(group)?;
        let ctx = app.context(&self.chat, &self.user, &self.message, &policy, role, now);
        let cfg = if role == "free" {
            ctx.filter_policy()?
        } else {
            policy.clone()
        };
        if !enabled(&cfg)
            || cfg["porn"] != self.state["action"]
            || score * 100.0 < num(&cfg["pornThreshold"]).clamp(50, 100) as f64
        {
            return Ok(());
        }
        let hit = engine::evaluate(
            &json!({"message":{},"config":{"porn":cfg["porn"],"duration":cfg["duration"],
            "keepMessages":cfg["keepMessages"],"penalties":cfg["penalties"],"autoWarnDuration":cfg["autoWarnDuration"],"silent":cfg["silent"]},"nsfw":true}),
        );
        if hit["rule"] == "porn" {
            ctx.apply_filter(&hit, Some((&self.key, &self.state)))
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_smallest_sufficient_photo_or_a_safe_thumbnail() {
        let pictures = json!({"photo":[{"file_id":"small","width":150,"height":120},
          {"file_id":"large","width":1280,"height":900},{"file_id":"mid","width":540,"height":360}]});
        assert_eq!(select(&pictures).unwrap()["file_id"], "mid");
        assert_eq!(select(&json!({"video":{"file_id":"movie","file_size":MAX_FILE+1,"thumbnail":{"file_id":"thumb"}}})).unwrap()["file_id"],"thumb");
        assert_eq!(select(&json!({"sticker":{"file_id":"vector","is_animated":true,"thumbnail":{"file_id":"thumb"}}})).unwrap()["file_id"],"thumb");
        assert!(
            select(
                &json!({"document":{"file_id":"script","mime_type":"application/octet-stream"}})
            )
            .is_none()
        );
        assert!(select(&json!({"video":{"file_id":"movie","file_size":MAX_FILE+1}})).is_none());
    }
}
