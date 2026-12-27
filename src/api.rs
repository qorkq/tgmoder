//! Minimal Bot API client. Never propagate reqwest's URL: it contains the token.
use anyhow::{Result, bail, ensure};
use reqwest::{Client, redirect::Policy};
use serde_json::{Value, json};
use std::time::Duration;

pub struct Api {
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
        let mut v: Value = response.json().await.map_err(|e| e.without_url())?;
        if v["ok"] != true {
            let code = v["error_code"].as_i64().unwrap_or_default();
            if method == "editMessageText"
                && v["description"]
                    .as_str()
                    .is_some_and(|s| s.contains("message is not modified"))
            {
                return Ok(json!(true));
            }
            let message = match code {
                401 => "Telegram отклонил токен бота.",
                403 => "Нет доступа к чату. Проверьте права бота или откройте с ним личный диалог.",
                409 => "Для этого бота уже работает другой получатель обновлений.",
                429 => "Telegram временно ограничил запросы. Повторите позже.",
                _ => "Telegram отклонил действие. Проверьте параметры команды и права бота.",
            };
            bail!("{message} ({method}, {code})");
        }
        Ok(v["result"].take())
    }
    pub async fn send(&self, chat: i64, mut payload: Value) -> Result<Value> {
        payload["chat_id"] = json!(chat);
        self.call("sendMessage", payload).await
    }
}
