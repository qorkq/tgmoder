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

/// Only called on demand by an administrator. The server address comes from
/// the operator's configuration, never from chat input. No Telegram payload,
/// URL parameters or provider credentials accompany this request.
pub(crate) async fn public_health() -> Option<bool> {
    let endpoint = web_url()?.join("healthz").ok()?;
    let probe = async {
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(3))
            .build()
            .ok()?;
        let mut reply = client.get(endpoint).send().await.ok()?;
        if reply.status() != reqwest::StatusCode::OK {
            return Some(false);
        }
        let mut body = Vec::new();
        while let Some(chunk) = reply.chunk().await.ok()? {
            if body.len() + chunk.len() > 2 {
                return Some(false);
            }
            body.extend_from_slice(&chunk);
        }
        Some(body == b"ok")
    };
    Some(probe.await.unwrap_or(false))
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
