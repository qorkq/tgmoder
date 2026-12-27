//! Resolve mentions through Telegram, with bounded lookups and a short cache.
//! Telegram accepts public group and channel names in getChat. A failed
//! lookup is not evidence that a participant advertised a channel.
use crate::{
    api,
    app::{Context, num, text},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::time::Duration;
use tgmoderator::link_policy;
use tokio::time::timeout;

fn fingerprint(value: &str) -> Value {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    let hash = ring::digest::digest(&ring::digest::SHA256, value.as_bytes());
    json!(URL_SAFE_NO_PAD.encode(hash))
}

impl Context<'_> {
    async fn public_name(&self, name: &str) -> Result<Option<i64>> {
        let key = format!("public-name:{name}");
        let cached = self.store.get(&key, self.now)?;
        if let Some(id) = cached.as_i64() {
            return Ok((id < 0).then_some(id));
        }
        if self.store.get("public-name:cooldown:global", self.now)? == true {
            return Ok(None);
        }
        let result = timeout(
            Duration::from_millis(900),
            self.api
                .call("getChat", json!({"chat_id":format!("@{name}")})),
        )
        .await;
        let found = match result {
            Ok(Ok(chat))
                if matches!(text(&chat["type"]), "supergroup" | "channel")
                    && num(&chat["id"]) < 0
                    && (text(&chat["username"]).eq_ignore_ascii_case(name)
                        || chat["active_usernames"].as_array().is_some_and(|v| {
                            v.iter().any(|a| text(a).eq_ignore_ascii_case(name))
                        })) =>
            {
                num(&chat["id"])
            }
            Ok(Err(e)) if api::rejected(&e, "getChat", 400) => 0,
            Ok(Err(e)) => {
                if let Some(seconds) = api::retry_after(&e) {
                    self.store.put(
                        "public-name:cooldown:global",
                        &json!(true),
                        self.now + seconds,
                    )?;
                }
                return Ok(None);
            }
            _ => return Ok(None),
        };
        self.store.put(
            &key,
            &json!(found),
            self.now + if found < 0 { 120 } else { 300 },
        )?;
        Ok((found < 0).then_some(found))
    }

    pub(crate) async fn link_context(&self, input: &mut Value) -> Result<()> {
        let cfg = self.config;
        if matches!(text(&cfg["telegram"]), "" | "off") && cfg["telegramDelete"] != true {
            return Ok(());
        }
        input["group"] = self.chat.clone();
        let data = &input["message"];
        let scan = link_policy::scan(input, data);
        let mut own = vec![];
        let mut unknown = false;
        for hash in &scan.invites {
            let url = format!("https://t.me/+{hash}");
            if self
                .store
                .issued_invite(self.group(), &url, self.now)?
                .is_some()
                || self
                    .store
                    .issued_invite(
                        self.group(),
                        &format!("https://t.me/joinchat/{hash}"),
                        self.now,
                    )?
                    .is_some()
            {
                own.push(hash.clone());
            } else {
                unknown = true;
            }
        }
        // Cache a fingerprint of a private primary invitation, never its raw URL.
        if unknown {
            let key = format!("primary-invite:{}", self.group());
            let mut cached = self.store.get(&key, self.now)?;
            if cached.is_null() {
                let mut ttl = 15;
                cached = json!(false);
                match timeout(
                    Duration::from_millis(900),
                    self.api.call("getChat", json!({"chat_id":self.group()})),
                )
                .await
                {
                    Ok(Ok(chat)) if chat["id"] == self.group() => {
                        let primary = text(&chat["invite_link"]);
                        if let Some(hash) = primary
                            .strip_prefix("https://t.me/+")
                            .or_else(|| primary.strip_prefix("https://t.me/joinchat/"))
                        {
                            cached = fingerprint(hash);
                        }
                        ttl = 120;
                    }
                    Ok(Err(err)) => ttl = api::retry_after(&err).unwrap_or(ttl),
                    _ => {}
                }
                self.store.put(&key, &cached, self.now + ttl)?;
            }
            if cached.is_string() {
                own.extend(
                    scan.invites
                        .iter()
                        .filter(|hash| fingerprint(hash) == cached)
                        .cloned(),
                );
            }
        }
        input["ownInvites"] = json!(own);
        let mut shared = vec![];
        for name in &scan.shared {
            if let Some(expected) = link_policy::shared_id(name)
                && self.public_name(name).await? == Some(expected)
            {
                shared.push(name.clone());
            }
        }
        let mut verified = vec![];
        for name in scan.handles.iter().take(4) {
            if let Some(id) = self.public_name(name).await?
                && id != self.group()
                && !(cfg["sharedTelegram"] == true && link_policy::shared_id(name) == Some(id))
            {
                verified.push(name.clone());
                break;
            }
        }
        input["matchedShared"] = json!(shared);
        input["publicHandles"] = json!(verified);
        Ok(())
    }
}
