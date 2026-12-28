//! Optional local hop for a second bot behind the same HTTPS entrance.
//! The prefix selects a listener only. The mirror verifies Telegram's
//! signature with its own key and resolves the session in its own database.
use super::{Failure, unavailable};
use anyhow::{Context as _, Result, ensure};
use axum::{Json, http::StatusCode};
use reqwest::{Client, redirect::Policy};
use serde_json::Value;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub(super) struct Relay {
    addr: SocketAddr,
    client: Client,
    capacity: Arc<Semaphore>,
}

pub(super) enum Endpoint {
    Check,
    Submit,
}

impl Relay {
    pub(super) fn new(raw: &str, listener: SocketAddr) -> Result<Self> {
        let addr: SocketAddr = raw.parse().context("Проверьте TG_WEB_MIRROR_BIND")?;
        ensure!(
            addr.ip().is_loopback() && addr.port() != 0 && addr != listener,
            "Для TG_WEB_MIRROR_BIND нужен отдельный локальный адрес."
        );
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(22))
            .build()?;
        Ok(Self {
            addr,
            client,
            capacity: Arc::new(Semaphore::new(12)),
        })
    }

    pub(super) async fn forward(
        &self,
        endpoint: Endpoint,
        body: &Value,
    ) -> Result<Json<Value>, Failure> {
        let _slot = self.capacity.try_acquire().map_err(|_| unavailable())?;
        let path = match endpoint {
            Endpoint::Check => "check",
            Endpoint::Submit => "submit",
        };
        // Build a fresh request, without caller-supplied headers or URLs.
        let mut reply = self
            .client
            .post(format!("http://{}/api/{path}", self.addr))
            .json(body)
            .send()
            .await
            .map_err(|_| unavailable())?;
        let code = reply.status();
        if !matches!(
            code,
            StatusCode::OK
                | StatusCode::UNAUTHORIZED
                | StatusCode::GONE
                | StatusCode::CONFLICT
                | StatusCode::UNPROCESSABLE_ENTITY
                | StatusCode::SERVICE_UNAVAILABLE
        ) {
            return Err(unavailable());
        }
        let mut data = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|_| unavailable())? {
            if data.len() + chunk.len() > 512 * 1024 {
                return Err(unavailable());
            }
            data.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&data).map_err(|_| unavailable())?;
        if code == StatusCode::OK && value.is_object() {
            Ok(Json(value))
        } else if value["error"].is_string() {
            Err((code, Json(value)))
        } else {
            Err(unavailable())
        }
    }
}
