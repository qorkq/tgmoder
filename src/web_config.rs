//! Only public configuration is ever returned to Telegram. Provider secrets
//! stay in the service environment and are used for server-side verification.
use reqwest::Url;

pub fn web_url() -> Option<Url> {
    public_url(&std::env::var("TG_WEB_URL").ok()?)
}

fn public_url(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Some(url)
}

// Some routes retry their TLS handshake at roughly three and six
// seconds. Give a slow probe time to finish, but start just one parallel
// attempt after a delay so a healthy second connection can finish first.
async fn available<F: std::future::Future<Output = bool>>(probe: impl Fn() -> F) -> bool {
    use std::time::Duration;
    let attempts = async {
        let first = probe();
        tokio::pin!(first);
        tokio::select! {
            result = &mut first => return result || probe().await,
            _ = tokio::time::sleep(Duration::from_millis(1200)) => {}
        }
        let second = probe();
        tokio::pin!(second);
        tokio::select! {
            result = &mut first => result || second.await,
            result = &mut second => result || first.await,
        }
    };
    tokio::time::timeout(Duration::from_secs(8), attempts)
        .await
        .unwrap_or(false)
}

async fn probe(client: &reqwest::Client, endpoint: Url) -> bool {
    let Ok(mut reply) = client.get(endpoint).send().await else {
        return false;
    };
    if reply.status() != reqwest::StatusCode::OK {
        return false;
    }
    let mut body = Vec::new();
    loop {
        match reply.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() <= 2 => body.extend_from_slice(&chunk),
            Ok(None) => return body == b"ok",
            _ => return false,
        }
    }
}

/// A read-only probe to the operator's configured public address. Never
/// forward a Telegram payload, query parameters, or provider credentials.
pub(crate) async fn public_health() -> Option<bool> {
    let endpoint = web_url()?.join("healthz").ok()?;
    let Ok(client) = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return Some(false);
    };
    Some(available(|| probe(&client, endpoint.clone())).await)
}

pub fn missing(mode: &str) -> Option<String> {
    let (vendor, prefix) = match mode {
        "recaptcha" => ("Google reCAPTCHA", "RECAPTCHA"),
        "turnstile" => ("Cloudflare Turnstile", "TURNSTILE"),
        "hcaptcha" => ("hCaptcha", "HCAPTCHA"),
        _ => return None,
    };
    if web_url().is_none()
        || ["SITE_KEY", "SECRET"].iter().any(|part| {
            std::env::var(format!("{prefix}_{part}")).map_or(true, |v| v.trim().is_empty())
        })
    {
        Some(format!(
            "Для {vendor} нужны HTTPS и ключи провайдера на сервере. Пока доступна проверка по вопросу или примеру."
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn health_checks_race_one_slow_connection_and_have_a_shared_deadline() {
        use std::{cell::Cell, time::Duration};
        use tokio::time::{Instant, sleep};
        for (first, second, pass, elapsed, calls) in [
            ((40, true), (100, true), true, 40, 1),
            ((6500, true), (60, true), true, 1260, 2),
            ((3200, true), (80, false), true, 3200, 2),
            ((30, false), (30, true), true, 60, 2),
            ((10, false), (15, false), false, 25, 2),
            ((11000, true), (9200, true), false, 8000, 2),
        ] {
            let count = Cell::new(0);
            let start = Instant::now();
            let ok = available(|| {
                let (delay, value) = if count.get() == 0 { first } else { second };
                count.set(count.get() + 1);
                async move {
                    sleep(Duration::from_millis(delay)).await;
                    value
                }
            })
            .await;
            assert_eq!(ok, pass);
            assert_eq!(count.get(), calls);
            assert_eq!(start.elapsed(), Duration::from_millis(elapsed));
        }
    }

    #[test]
    fn public_check_preserves_the_proxy_prefix_and_rejects_embedded_credentials() {
        for raw in ["https://example.net/admit", "https://example.net/admit/"] {
            let root = public_url(raw).unwrap();
            assert_eq!(
                root.join("healthz").unwrap().as_str(),
                "https://example.net/admit/healthz"
            );
        }
        for raw in [
            "http://example.org",
            "https://admin:pwd@example.org",
            "https://example.org/?q=1",
            "https://example.org/#id",
            "file:///tmp/",
        ] {
            assert!(public_url(raw).is_none());
        }
    }
}
