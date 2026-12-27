//! Minimal Bot API client. Never propagate reqwest's URL: it contains the token.
use anyhow::{Result, ensure};
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use std::time::Duration;

/// Only keep metadata that is safe to show in a chat or in the journal.
/// Telegram's free-form description may echo message text and private links.
#[derive(Debug)]
struct Rejection {
    method: String,
    code: i64,
    wait: Option<u32>,
    forward_source_gone: bool,
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self.code {
            401 => "Telegram отклонил токен бота.",
            403 => "Нет доступа к чату. Проверьте права бота или откройте с ним личный диалог.",
            409 => "Для этого бота уже работает другой получатель обновлений.",
            429 => "Telegram временно ограничил запросы.",
            _ => "Telegram отклонил действие. Проверьте параметры команды и права бота.",
        };
        write!(out, "{message}")?;
        if let Some(wait) = self.wait {
            write!(out, " Повторите через {wait} с.")?;
        }
        write!(out, " ({}, {})", self.method, self.code)
    }
}
impl std::error::Error for Rejection {}

pub(crate) fn rejected(err: &anyhow::Error, method: &str, code: i64) -> bool {
    err.downcast_ref::<Rejection>()
        .is_some_and(|e| e.method == method && e.code == code)
}

pub(crate) fn forward_source_gone(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Rejection>()
        .is_some_and(|e| e.forward_source_gone)
}

pub(crate) fn retry_after(err: &anyhow::Error) -> Option<i64> {
    let e = err.downcast_ref::<Rejection>()?;
    (e.code == 429).then(|| i64::from(e.wait.unwrap_or(60)))
}

pub struct Api {
    pub(crate) accounts: crate::account_status::Accounts,
    client: Client,
    base: String,
    #[cfg(test)]
    pub mock: Option<Mock>,
}
#[cfg(test)]
type Mock = Box<dyn Fn(&str, &Value) -> Result<Value>>;

impl Api {
    pub fn new(token: &str) -> Result<Self> {
        ensure!(
            token
                .split_once(':')
                .is_some_and(|(id, key)| id.parse::<u64>().is_ok()
                    && key.len() >= 20
                    && key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))),
            "Неверный формат BOT_TOKEN"
        );
        Ok(Self {
            accounts: crate::account_status::Accounts::new(token),
            base: format!("https://api.telegram.org/bot{token}"),
            client: Client::builder()
                .https_only(true)
                .redirect(Policy::none())
                .connect_timeout(Duration::from_secs(8))
                .build()?,
            #[cfg(test)]
            mock: None,
        })
    }

    /// Only retry the two read-only startup probes. A lost response to a
    /// mutation such as sendMessage must never trigger a blind replay.
    async fn startup_read(&self, method: &'static str) -> Result<Value> {
        debug_assert!(matches!(method, "getMe" | "getWebhookInfo"));
        let mut backoff = 2;
        loop {
            let error = match self.call(method, json!({})).await {
                Ok(data) => return Ok(data),
                Err(e) => e,
            };
            let wait = if let Some(delay) = retry_after(&error) {
                delay as u64
            } else if error.is::<reqwest::Error>()
                || error.is::<std::io::Error>()
                || error
                    .downcast_ref::<Rejection>()
                    .is_some_and(|e| matches!(e.code, 408 | 500..=599))
            {
                let delay = backoff;
                backoff = (2 * backoff).min(32);
                delay
            } else {
                return Err(error);
            };
            eprintln!(
                "Не удалось проверить подключение к Telegram ({method}). Повтор через {wait} с."
            );
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }

    pub(crate) async fn startup(&self) -> Result<Value> {
        let bot = self.startup_read("getMe").await?;
        ensure!(
            bot["id"].as_i64().is_some_and(|id| id > 0)
                && bot["is_bot"] == true
                && bot["username"].as_str().is_some_and(|s| !s.is_empty()),
            "Telegram не подтвердил данные бота."
        );
        let webhook = self.startup_read("getWebhookInfo").await?;
        ensure!(
            webhook["url"].is_string(),
            "Telegram не подтвердил состояние webhook."
        );
        ensure!(
            webhook["url"] == "",
            "Уже подключён webhook. Остановите его перед запуском."
        );
        Ok(bot)
    }

    pub async fn call(&self, method: &str, body: Value) -> Result<Value> {
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            return mock(method, &body);
        }
        let seconds = if method == "getUpdates" { 45 } else { 15 };
        let response = self
            .client
            .post(format!("{}/{method}", self.base))
            .timeout(Duration::from_secs(seconds))
            .json(&body)
            .send()
            .await
            .map_err(|e| e.without_url())?;
        Self::result(method, response).await
    }

    pub(crate) async fn download(&self, id: &str, max: usize) -> Result<Vec<u8>> {
        let file = self.call("getFile", json!({"file_id":id})).await?;
        let path = file["file_path"].as_str().unwrap_or_default();
        ensure!(
            valid_path(path)
                && file["file_size"]
                    .as_u64()
                    .is_none_or(|n| n > 0 && n <= max as u64),
            "Недопустимый файл Telegram."
        );
        #[cfg(test)]
        if self.mock.is_some() {
            anyhow::bail!("Загрузка отключена в тестах");
        }
        let url = format!(
            "https://api.telegram.org/file/{}/{path}",
            self.base.trim_start_matches("https://api.telegram.org/")
        );
        let mut r = self
            .client
            .get(url)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| e.without_url())?;
        ensure!(
            r.status().is_success() && r.content_length().is_none_or(|n| n <= max as u64),
            "Файл недоступен."
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = r.chunk().await.map_err(|e| e.without_url())? {
            ensure!(chunk.len() <= max - bytes.len(), "Слишком большой файл.");
            bytes.extend_from_slice(&chunk);
        }
        ensure!(!bytes.is_empty(), "Пустой файл.");
        Ok(bytes)
    }

    pub async fn photo(&self, mut payload: Value, bytes: Vec<u8>) -> Result<Value> {
        payload["caption"] = payload["text"].take();
        payload.as_object_mut().unwrap().remove("text");
        payload
            .as_object_mut()
            .unwrap()
            .remove("link_preview_options");
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            return mock("sendPhoto", &payload);
        }
        let mut form = reqwest::multipart::Form::new();
        for (key, value) in payload.as_object().unwrap() {
            let encoded = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            form = form.text(key.clone(), encoded);
        }
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name("task.png")
            .mime_str("image/png")?;
        let response = self
            .client
            .post(format!("{}/sendPhoto", self.base))
            .timeout(Duration::from_secs(15))
            .multipart(form.part("photo", part))
            .send()
            .await
            .map_err(|e| e.without_url())?;
        Self::result("sendPhoto", response).await
    }

    async fn result(method: &str, response: reqwest::Response) -> Result<Value> {
        Self::decode(method, response.json().await.map_err(|e| e.without_url())?)
    }

    pub(crate) fn decode(method: &str, mut v: Value) -> Result<Value> {
        if v["ok"] != true {
            let code = v["error_code"].as_i64().unwrap_or_default();
            if code == 400
                && method == "editMessageText"
                && v["description"]
                    .as_str()
                    .is_some_and(|s| s.contains("message is not modified"))
            {
                return Ok(json!(true));
            }
            let wait = if code == 429 {
                v["parameters"]["retry_after"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n > 0)
            } else {
                None
            };
            let forward_source_gone = code == 400
                && method == "forwardMessage"
                && v["description"].as_str().is_some_and(|s| {
                    let s = s.to_ascii_lowercase();
                    [
                        "message to forward not found",
                        "message can't be forwarded",
                        "message can not be forwarded",
                        "message cannot be forwarded",
                        "chat_forwards_restricted",
                    ]
                    .iter()
                    .any(|needle| s.contains(needle))
                });
            return Err(Rejection {
                forward_source_gone,
                method: method.to_owned(),
                code,
                wait,
            }
            .into());
        }
        Ok(v["result"].take())
    }
    // Custom emoji depend on Telegram account capabilities. Retry only after
    // an explicit rejection, never when the delivery result is uncertain.
    pub(crate) async fn formatted(&self, method: &str, mut payload: Value) -> Result<Value> {
        let Some(field) = ["entities", "caption_entities"].into_iter().find(|field| {
            payload[*field]
                .as_array()
                .is_some_and(|entities| entities.iter().any(|e| e["type"] == "custom_emoji"))
        }) else {
            return self.call(method, payload).await;
        };
        match self.call(method, payload.clone()).await {
            Err(e) if rejected(&e, method, 400) => {
                if let Some(entities) = payload[field].as_array_mut() {
                    entities.retain(|e| e["type"] != "custom_emoji");
                }
                self.call(method, payload).await
            }
            outcome => outcome,
        }
    }

    pub async fn send(&self, chat: i64, mut payload: Value) -> Result<Value> {
        payload["chat_id"] = json!(chat);
        self.formatted("sendMessage", payload).await
    }
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && path.split('/').all(|segment| {
            !matches!(segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
        })
}

#[cfg(test)]
mod file_tests {
    use super::*;
    #[test]
    fn file_paths_are_relative_and_cannot_modify_the_telegram_host() {
        for value in [
            "../secret",
            "https://example.org/a",
            "files/../api",
            "/absolute",
            "#frag",
            "%2f",
            "a?token",
            "file:msg",
            "a//b",
        ] {
            assert!(!valid_path(value), "{value}");
        }
        assert!(valid_path("photos/file_34.jpg"));
        assert!(valid_path("videos/file-14.mp4"));
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use tokio::time::Instant;

    fn bot() -> Value {
        json!({"id":999,"is_bot":true,"username":"ExampleBot"})
    }

    #[tokio::test(start_paused = true)]
    async fn startup_retries_network_and_server_errors_without_repeating_successful_reads()
    -> Result<()> {
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        let timeline = Rc::new(RefCell::new(Vec::new()));
        let calls = timeline.clone();
        let start = Instant::now();
        api.mock = Some(Box::new(move |method, _| {
            let mut observed = calls.borrow_mut();
            observed.push((method.to_owned(), start.elapsed().as_secs()));
            match observed.len() {
                1 => Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
                2 => Api::decode(method, json!({"ok":false,"error_code":502})),
                3 => Ok(bot()),
                4 => Api::decode(
                    method,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":17}}),
                ),
                5 => Ok(json!({"url":""})),
                _ => panic!("Unexpected startup call"),
            }
        }));
        assert_eq!(api.startup().await?, bot());
        let expected = [
            ("getMe", 0),
            ("getMe", 2),
            ("getMe", 6),
            ("getWebhookInfo", 6),
            ("getWebhookInfo", 23),
        ];
        assert_eq!(
            *timeline.borrow(),
            expected.map(|(method, seconds)| (method.to_owned(), seconds))
        );
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn startup_rejects_bad_credentials_and_never_touches_an_existing_webhook() -> Result<()> {
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        let start = Instant::now();
        api.mock = Some(Box::new(|method, _| {
            assert_eq!(method, "getMe");
            Api::decode(method, json!({"ok":false,"error_code":401}))
        }));
        assert!(rejected(&api.startup().await.unwrap_err(), "getMe", 401));
        for response in [json!({"url":"https://example.test/secret"}), json!({})] {
            api.mock = Some(Box::new(move |method, _| match method {
                "getMe" => Ok(bot()),
                "getWebhookInfo" => Ok(response.clone()),
                _ => panic!("Unexpected mutation"),
            }));
            let error = api.startup().await.unwrap_err().to_string();
            assert!(error.contains("webhook") && !error.contains("secret"));
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
        Ok(())
    }
}
