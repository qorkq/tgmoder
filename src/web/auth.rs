//! Telegram Mini App initData verification. No browser-supplied identity is
//! used before checking the Telegram signature and the authentication date.
use crate::app::num;
use ring::hmac;
use serde_json::Value;
use std::collections::BTreeMap;

pub struct Identity {
    pub actor: i64,
    pub group: Option<i64>,
    pub query: Option<String>,
    pub issued: i64,
}

pub fn key(token: &str) -> hmac::Key {
    let seed = hmac::Key::new(hmac::HMAC_SHA256, b"WebAppData");
    hmac::Key::new(
        hmac::HMAC_SHA256,
        hmac::sign(&seed, token.as_bytes()).as_ref(),
    )
}

pub fn verify(key: &hmac::Key, raw: &str, now: i64) -> Option<Identity> {
    if raw.len() > 16 * 1024 || raw.is_empty() {
        return None;
    }
    let mut fields = BTreeMap::new();
    for (name, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        if name.is_empty()
            || name.len() > 64
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || value.contains(['\n', '\r'])
            || fields.insert(name, value).is_some()
        {
            return None;
        }
    }
    let hex = fields.remove("hash")?;
    if hex.len() != 64 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut signature = [0u8; 32];
    for (i, v) in signature.iter_mut().enumerate() {
        *v = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    let data = fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");
    hmac::verify(key, data.as_bytes(), &signature).ok()?;
    let issued = fields.get("auth_date")?.parse::<i64>().ok()?;
    if !(now - 600..=now + 30).contains(&issued) {
        return None;
    }
    let user: Value = serde_json::from_str(fields.get("user")?).ok()?;
    let actor = num(&user["id"]);
    if actor <= 0 || user["is_bot"] == true {
        return None;
    }
    let group = if let Some(chat) = fields.get("chat") {
        let chat: Value = serde_json::from_str(chat).ok()?;
        Some(chat["id"].as_i64()?)
    } else {
        None
    };
    let query = fields
        .get("chat_join_request_query_id")
        .map(|v| v.to_string());
    Some(Identity {
        actor,
        group,
        query,
        issued,
    })
}

impl Identity {
    pub fn matches(&self, state: &Value) -> bool {
        if state["user"]["id"] != self.actor || self.issued + 30 < num(&state["web"]["created"]) {
            return false;
        }
        match state["query"].as_str() {
            Some(expected) => {
                !expected.is_empty()
                    && self.query.as_deref() == Some(expected)
                    && self.group == state["chat"]["id"].as_i64()
            }
            None => self.query.is_none() && self.group.is_none_or(|id| id == self.actor),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn validates_independent_fixture_and_rejects_replay_or_rebinding() {
        let raw = "auth_date=1000&user=%7B%22id%22%3A42%2C%22first_name%22%3A%22Demo+%2B+%26+%D0%90%22%7D&chat=%7B%22id%22%3A-1001%2C%22type%22%3A%22supergroup%22%7D&chat_join_request_query_id=q%3A42&signature=A-B_C&hash=bf58c65eebef2ad3f2d78f0cbd26eb46d49ece009bb75df15a6c12b36f5b0b94";
        let k = key("999:test-fixture");
        let verified = verify(&k, raw, 1001).unwrap();
        let state =
            json!({"user":{"id":42},"chat":{"id":-1001},"query":"q:42","web":{"created":999}});
        assert!(verified.matches(&state));
        assert!(!verified.matches(&json!({"user":{"id":42},"chat":{"id":-1002},"query":"q:42"})));
        assert!(
            !verified.matches(&json!({"user":{"id":42},"chat":{"id":-1001},"query":"another"}))
        );
        assert!(verify(&k, &raw.replace("Demo", "Other"), 1001).is_none());
        assert!(verify(&k, &format!("{raw}&auth_date=1000"), 1001).is_none());
        assert!(verify(&k, &format!("{raw}&hash="), 1001).is_none());
        assert!(verify(&k, raw, 1601).is_none());
        assert!(verify(&k, raw, 960).is_none());
        assert!(verify(&key("999:other-fixture"), raw, 1001).is_none());
    }
}
