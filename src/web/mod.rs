//! Loopback-only Mini App server. Axum hands authenticated requests to the
//! bot's single-threaded event loop through a bounded queue. No SQLite handle
//! or Telegram Bot API token is copied into a web handler.
mod auth;
pub(crate) mod provider;
mod relay;
pub(crate) mod rules;
pub(crate) mod session;

use crate::{
    app::{App, text},
    web_config::web_url,
};
use anyhow::{Context as _, Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use chrono::Utc;
use futures_util::{StreamExt, stream::FuturesUnordered};
use reqwest::redirect::Policy;
use ring::hmac;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::{Semaphore, mpsc, oneshot};

enum Operation {
    Read {
        token: String,
        identity: auth::Identity,
    },
    Submit(session::Submission),
}
struct Job {
    request: Operation,
    answer: oneshot::Sender<Result<Value>>,
}

#[derive(Clone)]
struct Web {
    key: Arc<hmac::Key>,
    mirror: Option<relay::Relay>,
    jobs: mpsc::Sender<Job>,
    budget: Arc<Semaphore>,
}

type Failure = (StatusCode, Json<Value>);

fn failure(code: StatusCode, message: &str) -> Failure {
    (code, Json(json!({"error":message})))
}
fn unavailable() -> Failure {
    failure(
        StatusCode::SERVICE_UNAVAILABLE,
        "Проверка временно недоступна. Повторите попытку.",
    )
}
fn inactive() -> Failure {
    failure(
        StatusCode::GONE,
        "Проверка уже завершилась или предназначена другому участнику.",
    )
}
impl Web {
    async fn dispatch(&self, request: Operation) -> Result<Value, Failure> {
        let (reply, receiver) = oneshot::channel();
        self.jobs
            .try_send(Job {
                request,
                answer: reply,
            })
            .map_err(|_| unavailable())?;
        let result = tokio::time::timeout(Duration::from_secs(22), receiver)
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        result.map_err(|error| {
            if let Some(e) = error.downcast_ref::<session::CheckError>() {
                let code = match e {
                    session::CheckError::Rejected => StatusCode::UNPROCESSABLE_ENTITY,
                    session::CheckError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                    session::CheckError::Pending => StatusCode::CONFLICT,
                };
                return failure(code, &e.to_string());
            }
            let temporary = error.downcast_ref::<reqwest::Error>().is_some()
                || error.downcast_ref::<rusqlite::Error>().is_some()
                || error.to_string().starts_with("Telegram ")
                || error.to_string().starts_with("Нет доступа к чату");
            if temporary { unavailable() } else { inactive() }
        })
    }
    fn identity(&self, body: &Value) -> Result<auth::Identity, Failure> {
        auth::verify(&self.key, text(&body["initData"]), Utc::now().timestamp()).ok_or_else(|| {
            failure(
                StatusCode::UNAUTHORIZED,
                "Откройте проверку из Telegram ещё раз.",
            )
        })
    }
}

async fn inspect(State(web): State<Web>, Json(body): Json<Value>) -> Result<Json<Value>, Failure> {
    if let Some(relay) = &web.mirror
        && session::mirror_id(text(&body["session"]))
    {
        return relay.forward(relay::Endpoint::Check, &body).await;
    }
    let auth = web.identity(&body)?;
    let token = text(&body["session"]).to_owned();
    web.dispatch(Operation::Read {
        token,
        identity: auth,
    })
    .await
    .map(Json)
}

async fn submit(
    State(web): State<Web>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, Failure> {
    if let Some(relay) = &web.mirror
        && session::mirror_id(text(&body["session"]))
    {
        return relay.forward(relay::Endpoint::Submit, &body).await;
    }
    let _permit = web.budget.try_acquire().map_err(|_| unavailable())?;
    let token = text(&body["session"]).to_owned();
    let identity = web.identity(&body)?;
    let job = session::Submission {
        identity,
        token,
        answer: body["answer"].take(),
        provider: None,
        proof_fingerprint: None,
    };
    web.dispatch(Operation::Submit(job)).await.map(Json)
}

async fn headers(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        ),
        (
            "content-security-policy",
            concat!(
                "default-src 'none'; base-uri 'none'; form-action 'none'; ",
                "script-src 'self' https://telegram.org https://challenges.cloudflare.com https://*.hcaptcha.com https://hcaptcha.com https://www.google.com https://www.gstatic.com; ",
                "style-src 'self' 'unsafe-inline' https://hcaptcha.com https://*.hcaptcha.com; ",
                "connect-src 'self' https://challenges.cloudflare.com https://hcaptcha.com https://*.hcaptcha.com https://www.google.com; ",
                "img-src 'self' data: https://*.hcaptcha.com https://www.gstatic.com; ",
                "frame-src https://challenges.cloudflare.com https://hcaptcha.com https://*.hcaptcha.com https://www.google.com https://recaptcha.google.com; ",
                "frame-ancestors https://web.telegram.org https://*.telegram.org"
            ),
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

fn router(state: Web) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../../web/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../../web/app.js"),
                )
                    .into_response()
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [("content-type", "text/css; charset=utf-8")],
                    include_str!("../../web/app.css"),
                )
                    .into_response()
            }),
        )
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/check", post(inspect))
        .route("/api/submit", post(submit))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(middleware::from_fn(headers))
        .with_state(state)
}

fn state(token: &str, mirror: Option<relay::Relay>) -> (Web, mpsc::Receiver<Job>) {
    let (jobs, receiver) = mpsc::channel(24);
    let web = Web {
        key: Arc::new(auth::key(token)),
        mirror,
        jobs,
        budget: Arc::new(Semaphore::new(8)),
    };
    (web, receiver)
}

async fn serve_on(
    app: &App,
    token: &str,
    listener: tokio::net::TcpListener,
    mirror: Option<relay::Relay>,
    stop: crate::Stop,
) -> Result<()> {
    let (web, mut jobs) = state(token, mirror);
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .build()?;
    let backend = async {
        let mut submissions = FuturesUnordered::new();
        loop {
            tokio::select! {
                Some(_) = submissions.next(), if !submissions.is_empty() => {},
                next = jobs.recv() => {
                    let Some(job) = next else {
                        while submissions.next().await.is_some() {}
                        return Ok::<(),anyhow::Error>(());
                    };
                    if job.answer.is_closed() {
                        continue;
                    }
                    match job.request {
                        Operation::Read { token, identity } => {
                            let answer = session::inspect(app, &token, &identity, Utc::now().timestamp());
                            let _ = job.answer.send(answer);
                        }
                        Operation::Submit(submission) if submissions.len() < 8 => {
                            let client = &client;
                            submissions.push(async move {
                                let result = session::process(app, submission, Utc::now().timestamp(), async |provider, response, token| {
                                    provider.verify(client, response, token).await
                                }).await;
                                let _ = job.answer.send(result);
                            });
                        }
                        Operation::Submit(_) => {
                            // Dropping the sender returns 503; never queue a
                            // stale answer while the caller has already left.
                            drop(job.answer);
                        }
                    }
                }
            }
        }
    };
    let server = async move {
        axum::serve(listener, router(web))
            .with_graceful_shutdown(async move { stop.wait().await })
            .await?;
        Ok::<(), anyhow::Error>(())
    };
    tokio::try_join!(server, backend)?;
    Ok(())
}

pub async fn serve(app: &App, token: &str, stop: crate::Stop) -> Result<()> {
    let bind = std::env::var("TG_WEB_BIND").ok();
    if web_url().is_none() && bind.is_none() {
        return Ok(());
    }
    let addr: SocketAddr = bind
        .as_deref()
        .unwrap_or("127.0.0.1:8787")
        .parse()
        .context("Проверьте TG_WEB_BIND")?;
    ensure!(
        addr.ip().is_loopback(),
        "TG_WEB_BIND должен указывать на локальный адрес."
    );
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .context("Не удалось запустить сервер мини-приложения")?;
    eprintln!("Проверка заявок доступна на локальном адресе {addr}.");
    let mirror = match std::env::var("TG_WEB_MIRROR_BIND") {
        Ok(target) if !app.bot["mirror_of"].is_string() => {
            Some(relay::Relay::new(&target, listener.local_addr()?)?)
        }
        _ => None,
    };
    serve_on(app, token, listener, mirror, stop).await
}

#[cfg(test)]
pub(crate) mod tests;
