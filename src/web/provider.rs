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
    pub async fn verify(self, client: &Client, response: &str, session: &str) -> bool {
        if response.trim().is_empty() || response.len() > 8192 {
            return false;
        }
        let Some(url) = web_url() else { return false };
        let Some(sitekey) = self.site_key() else {
            return false;
        };
        let Ok(secret) = std::env::var(format!("{}_SECRET", self.prefix())) else {
            return false;
        };
        if secret.is_empty() {
            return false;
        }
        let mut fields = vec![("secret", secret.as_str()), ("response", response)];
        if self == Self::HCaptcha {
            fields.push(("sitekey", sitekey.as_str()));
        }
        let Ok(reply) = client
            .post(self.endpoint())
            .timeout(Duration::from_secs(8))
            .form(&fields)
            .send()
            .await
        else {
            return false;
        };
        if !reply.status().is_success() || reply.content_length().is_some_and(|n| n > 32768) {
            return false;
        }
        let Ok(result) = reply.json::<Value>().await else {
            return false;
        };
        self.valid(&result, url.host_str().unwrap_or_default(), session)
    }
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
