//! Provider endpoints are fixed. Keys, verification responses and tokens never
//! go to the log. A transport or configuration failure permits another attempt
//! but cannot authorize a join or punish a user.
use crate::{app::text, web_config::web_url};
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Provider {
    Turnstile,
    HCaptcha,
    Recaptcha,
}

impl Provider {
    pub fn parse(mode: &str) -> Option<Self> {
        match mode {
            "turnstile" => Some(Self::Turnstile),
            "hcaptcha" => Some(Self::HCaptcha),
            "recaptcha" => Some(Self::Recaptcha),
            _ => None,
        }
    }
    fn prefix(self) -> &'static str {
        match self {
            Self::Turnstile => "TURNSTILE",
            Self::HCaptcha => "HCAPTCHA",
            Self::Recaptcha => "RECAPTCHA",
        }
    }
    fn endpoint(self) -> &'static str {
        match self {
            Self::Turnstile => "https://challenges.cloudflare.com/turnstile/v0/siteverify",
            Self::HCaptcha => "https://api.hcaptcha.com/siteverify",
            Self::Recaptcha => "https://www.google.com/recaptcha/api/siteverify",
        }
    }
    pub fn site_key(self) -> Option<String> {
        std::env::var(format!("{}_SITE_KEY", self.prefix()))
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    fn valid(self, result: &Value, host: &str, session: &str) -> bool {
        result["success"] == true
            && !host.is_empty()
            && text(&result["hostname"]).eq_ignore_ascii_case(host)
            && (self != Self::Turnstile
                || (result["action"] == "join" && result["cdata"] == session))
    }
    pub(super) async fn verify(self, client: &Client, response: &str, session: &str) -> Verdict {
        if response.trim().is_empty() || response.len() > 8192 {
            return Verdict::Rejected;
        }
        let (Some(url), Some(sitekey), Ok(secret)) = (
            web_url(),
            self.site_key(),
            std::env::var(format!("{}_SECRET", self.prefix())),
        ) else {
            return Verdict::Unavailable;
        };
        if secret.trim().is_empty() {
            return Verdict::Unavailable;
        }
        let post = self.form(client.post(self.endpoint()), &secret, &sitekey, response);
        self.validate(post, url.host_str().unwrap_or_default(), session)
            .await
    }

    fn form(
        self,
        post: reqwest::RequestBuilder,
        secret: &str,
        sitekey: &str,
        response: &str,
    ) -> reqwest::RequestBuilder {
        let mut fields = vec![("secret", secret), ("response", response)];
        let retry_key;
        match self {
            Self::Turnstile => {
                retry_key = request_id();
                fields.push(("idempotency_key", retry_key.as_str()));
            }
            Self::HCaptcha => fields.push(("sitekey", sitekey)),
            Self::Recaptcha => {}
        }
        post.form(&fields)
    }

    async fn validate(self, post: reqwest::RequestBuilder, host: &str, session: &str) -> Verdict {
        // Only Turnstile supports repeating the POST with an idempotency key.
        // Clone the already encoded form so both attempts use exactly that key.
        let retry = (self == Self::Turnstile)
            .then(|| post.try_clone())
            .flatten();
        let first = if retry.is_some() {
            Duration::from_millis(2400)
        } else {
            Duration::from_secs(9)
        };
        if let Some(result) = self.attempt(post.timeout(first), host, session).await {
            return result;
        }
        if let Some(retry) = retry {
            tokio::time::sleep(Duration::from_millis(120)).await;
            if let Some(result) = self
                .attempt(retry.timeout(Duration::from_secs(9)), host, session)
                .await
            {
                return result;
            }
        }
        Verdict::Unavailable
    }

    // None means a transient network or provider error. Never retry a negative
    // verdict, a rate limit, or a token bound to another host or session.
    async fn attempt(
        self,
        post: reqwest::RequestBuilder,
        host: &str,
        session: &str,
    ) -> Option<Verdict> {
        let mut reply = post.send().await.ok()?;
        let status = reply.status();
        if status.is_server_error() || status == reqwest::StatusCode::REQUEST_TIMEOUT {
            return None;
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_redirection() {
            return Some(Verdict::Unavailable);
        }
        let mut raw = Vec::new();
        while let Some(chunk) = reply.chunk().await.ok()? {
            if raw.len() + chunk.len() > 32_768 {
                return Some(Verdict::Unavailable);
            }
            raw.extend_from_slice(&chunk);
        }
        let result: Value = serde_json::from_slice(&raw).ok()?;
        let errors = result["error-codes"].as_array();
        let error = |v: &str| errors.is_some_and(|codes| codes.iter().any(|e| e == v));
        if error("internal-error") {
            return None;
        }
        if [
            "invalid-input-secret",
            "missing-input-secret",
            "sitekey-secret-mismatch",
            "invalid-keys",
        ]
        .iter()
        .any(|code| error(code))
        {
            return Some(Verdict::Unavailable);
        }
        if !result["success"].is_boolean() {
            return None;
        }
        if status.is_success() && self.valid(&result, host, session) {
            Some(Verdict::Accepted)
        } else {
            Some(Verdict::Rejected)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Verdict {
    Accepted,
    Rejected,
    Unavailable,
}

// Random UUID v4, scoped to one validation, independent of the Mini App URL.
fn request_id() -> String {
    let v = rand::random::<u128>();
    let v = (v & !(0xf << 76 | 0x3 << 62)) | (0x4 << 76 | 0x2 << 62);
    let hex = format!("{v:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn success_must_cover_the_expected_hostname_action_and_session() {
        let mut v = json!({"success":true,"hostname":"example.org","action":"join","cdata":"abc"});
        for p in [Provider::Recaptcha, Provider::HCaptcha, Provider::Turnstile] {
            assert!(p.valid(&v, "example.org", "abc"));
            assert!(!p.valid(&v, "unrelated.example", "abc"));
        }
        assert!(!Provider::Turnstile.valid(&v, "example.org", "def"));
        v["action"] = json!("login");
        assert!(!Provider::Turnstile.valid(&v, "example.org", "abc"));
        v["success"] = json!(false);
        assert!(!Provider::HCaptcha.valid(&v, "example.org", "abc"));
        assert!(!Provider::Recaptcha.valid(&json!({"success":true}), "example.org", "abc"));
    }
}

#[cfg(test)]
mod transport {
    use super::*;
    use axum::{Json, Router, http::StatusCode, routing::post};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn only_turnstile_retries_a_transient_failure_and_reuses_the_encoded_form()
    -> anyhow::Result<()> {
        for (provider, first, expected, count) in [
            (Provider::Turnstile, 503, Verdict::Accepted, 2),
            (Provider::Turnstile, 408, Verdict::Accepted, 2),
            (Provider::Turnstile, 429, Verdict::Unavailable, 1),
            (Provider::Turnstile, 400, Verdict::Rejected, 1),
            (Provider::Turnstile, 200, Verdict::Rejected, 1),
            (Provider::HCaptcha, 503, Verdict::Unavailable, 1),
            (Provider::Recaptcha, 503, Verdict::Unavailable, 1),
        ] {
            let requests = Arc::new(Mutex::new(Vec::new()));
            let log = requests.clone();
            let endpoint=Router::new().route("/",post(move |body:String|{
                let mut log=log.lock().unwrap();
                log.push(body);
                let initial=log.len()==1;
                async move{
                    if initial {
                        (StatusCode::from_u16(first).unwrap(),Json(json!({"success":false,"error-codes":["invalid-input-response"]})))
                    } else {
                        (StatusCode::OK, Json(json!({"success":true,"action":"join","hostname":"example.org","cdata":"abc"})))
                    }
                }
            }));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let origin = format!("http://{}/", listener.local_addr()?);
            let server = tokio::spawn(async move { axum::serve(listener, endpoint).await });
            let client = Client::builder().no_proxy().build()?;
            let request = provider.form(
                client.post(origin),
                "secret-test",
                "site-test",
                "test-+&-data",
            );
            let result = provider.validate(request, "example.org", "abc").await;
            server.abort();
            assert_eq!(result, expected);
            let entries = requests.lock().unwrap();
            assert_eq!(entries.len(), count);
            assert!(entries.iter().all(|e| e == &entries[0]));
            let query: std::collections::BTreeMap<_, _> =
                url::form_urlencoded::parse(entries[0].as_bytes()).collect();
            assert_eq!(query["response"], "test-+&-data");
            assert_eq!(
                query.contains_key("sitekey"),
                provider == Provider::HCaptcha
            );
            if provider == Provider::Turnstile {
                let key = &query["idempotency_key"];
                assert_eq!(key.len(), 36);
                assert_eq!(
                    key.split('-').map(str::len).collect::<Vec<_>>(),
                    [8, 4, 4, 4, 12]
                );
                assert_eq!(&key[14..15], "4");
                assert!(matches!(&key[19..20], "8" | "9" | "a" | "b"));
                assert_ne!(key, &request_id());
            } else {
                assert!(!query.contains_key("idempotency_key"));
            }
        }
        Ok(())
    }
}
