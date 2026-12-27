//! Telegram may report one arrival as two different updates. Keep a single
//! log message, even if the invite details arrive after the captcha result.
use super::{Admission, Context, Join, destination, enabled, num, text};
use anyhow::ensure;
use serde_json::{Value, json};
use std::time::Duration;

fn safe_label(label: &str) -> Option<&str> {
    let label = label.trim();
    let lower = label.to_lowercase();
    (!label.is_empty()
        && label.chars().count() <= 32
        && !label.contains(['/', '\\', '@', '+', '\u{2028}', '\u{2029}'])
        && !label.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !["t.me", "telegram.me", "tg:", "http:", "https:", "joinchat"]
            .iter()
            .any(|part| lower.contains(part)))
    .then_some(label)
}

impl Context<'_> {
    pub(crate) fn direct_invitation(&self) -> bool {
        !self.message["invite_link"].is_object()
            && self.message["via_chat_folder_invite_link"] != true
            && self.message["via_join_request"] != true
    }

    fn join_source(&self) -> String {
        let ev = self.message;
        if ev["via_chat_folder_invite_link"] == true {
            return "📁 Через папку чатов".into();
        }
        let link = &ev["invite_link"];
        let request = ev["via_join_request"] == true || link["creates_join_request"] == true;
        let mut lines = vec![];
        let private = self.config["logPublic"] != true;
        if link.is_object() {
            let label = safe_label(text(&link["name"])).filter(|_| private);
            lines.push(match label {
                Some(name) => format!("🔗 По ссылке «{name}»"),
                None => "🔗 По пригласительной ссылке".to_owned(),
            });
        }
        if request {
            let by = num(&ev["from"]["id"]);
            // The link creator is not necessarily the approving administrator.
            // Never infer an approval from the sender of a service message.
            lines.push(
                if private && by > 0 && by != self.actor() && ev["new_chat_member"].is_object() {
                    if self.bot["id"] == by {
                        "📬 Заявку одобрил бот".to_owned()
                    } else {
                        format!("📬 Заявку одобрил администратор [{by}]")
                    }
                } else {
                    "📬 Вступление по заявке".to_owned()
                },
            );
        }
        lines.join("\n")
    }

    fn join_line(&self, source: &str, status: &str) -> String {
        let mut msg = format!(
            "📥 Вступление · {} [{}]",
            crate::moderation::name(self.user),
            self.actor()
        );
        for extra in [source, status].into_iter().filter(|s| !s.is_empty()) {
            msg.push('\n');
            msg.push_str(extra);
        }
        msg
    }

    fn entry_key(&self) -> String {
        format!("join-log:{}:{}", self.group(), self.actor())
    }

    pub(crate) fn clear_join_log(&self) {
        let _ = self.store.remove(&self.entry_key());
    }

    pub(crate) async fn log_join(&self) {
        self.clear_join_log();
        let Some(dest) = destination(self.config, self.group()) else {
            return;
        };
        let source = self.join_source();
        let mid = self.post_event(Join, &self.join_line(&source, "")).await;
        let pending = self.config["captcha"] == true
            && enabled(self.config, Admission)
            && self.role == "user";
        let waiting = self.message["new_chat_members"].is_array() && mid.is_some();
        if !pending && !waiting {
            return;
        }
        let ttl = if pending { 86400 } else { 300 };
        let record = json!({"dest":dest,"mid":mid,"link":self.config["logLink"],
            "tag":format!("{:032x}",rand::random::<u128>()),"at":self.event_time(),"seen":self.now,"public":self.config["logPublic"]==true,
            "pending":pending,"waiting":waiting,"expires":self.now+ttl,
            "source":if mid.is_some(){source}else{String::new()}});
        if let Err(e) = self.store.put(&self.entry_key(), &record, self.now + ttl) {
            eprintln!("Не удалось сохранить ссылку на запись о вступлении: {e}");
        }
    }

    pub(crate) fn join_receipt(&self) -> Value {
        let key = self.entry_key();
        let saved = self.store.get(&key, self.now).unwrap_or_default();
        if !saved.is_object() || saved["pending"] == false {
            return Value::Null;
        }
        let mut claimed = saved.clone();
        claimed["pending"] = json!(false);
        claimed["expires"] = json!(self.now + 3600);
        if self
            .store
            .replace_state(&key, &saved, &claimed, self.now + 3600)
            .unwrap_or(false)
        {
            saved
        } else {
            Value::Null
        }
    }

    fn same_log(&self, record: &Value) -> bool {
        record.is_object()
            && destination(self.config, self.group()).is_some_and(|id| record["dest"] == id)
            && record["link"] == self.config["logLink"]
            && (record["public"] == true) == (self.config["logPublic"] == true)
    }

    pub(crate) fn merges_captcha(&self, state: &Value) -> bool {
        state["request"] == false
            && enabled(self.config, Admission)
            && self.same_log(&state["entry"])
    }

    fn current_entry(&self, entry: &Value) -> Value {
        let saved = self
            .store
            .get(&self.entry_key(), self.now)
            .unwrap_or_default();
        if entry["tag"].is_string() && saved["tag"] == entry["tag"] && self.same_log(&saved) {
            saved
        } else {
            entry.clone()
        }
    }

    // Called only for a duplicate chat_member event. The prior service
    // update has already counted the join, sent the greeting and run checks.
    pub(crate) async fn complete_join_log(&self) {
        if !enabled(self.config, Join) || !self.message["new_chat_member"].is_object() {
            return;
        }
        let key = self.entry_key();
        let old = self.store.get(&key, self.now).unwrap_or_default();
        if old["waiting"] != true
            || !self.same_log(&old)
            || num(&old["at"]).abs_diff(self.event_time()) > 2
            || self.now.saturating_sub(num(&old["seen"])) > 300
        {
            return;
        }
        let mut entry = old.clone();
        entry["waiting"] = json!(false);
        entry["source"] = json!(self.join_source());
        if self
            .store
            .replace_state(&key, &old, &entry, num(&old["expires"]))
            .unwrap_or(false)
            && entry["source"] != old["source"]
        {
            self.update_join(&entry, None).await;
        }
    }

    pub(crate) async fn log_captcha(&self, state: &Value, description: &str) {
        if !self.merges_captcha(state)
            || state["chat"]["id"] != self.group()
            || state["user"]["id"] != self.actor()
        {
            return;
        }
        let ctx = Context {
            chat: &state["chat"],
            user: &state["user"],
            ..*self
        };
        let elapsed = (self.now - num(&state["started"])).clamp(0, 86400);
        let status = format!("{description}\n⏱ Время проверки — {elapsed} с.");
        let standalone = format!(
            "🧠 Проверка · {} [{}]\n{status}",
            crate::moderation::name(ctx.user),
            ctx.actor()
        );
        let current = ctx.current_entry(&state["entry"]);
        if num(&current["mid"]) <= 0 || !enabled(self.config, Join) {
            ctx.event(Admission, &standalone).await;
            return;
        }
        let mut record = current.clone();
        record["status"] = json!(status);
        record["expires"] = json!(self.now + 300);
        let _ = self
            .store
            .replace_state(&ctx.entry_key(), &current, &record, self.now + 300);
        ctx.update_join(&record, Some(&standalone)).await;
    }

    async fn update_join(&self, entry: &Value, fallback: Option<&str>) {
        let dest = num(&entry["dest"]);
        let mid = num(&entry["mid"]);
        let update = async {
            let channel = self.check_log(dest, Some(Join)).await?;
            let current = self.current_entry(entry);
            let config = self.store.config(self.group())?;
            ensure!(
                current["status"].is_null() || enabled(&config, Admission),
                "Записи о проверках отключены."
            );
            // Reconnecting as a public channel invalidates earlier private
            // metadata even if a legacy record did not yet have a link ID.
            ensure!(
                super::private_channel(&channel, dest)
                    || self.config["logPublic"] == true && config["logPublic"] == true,
                "Канал событий стал публичным."
            );
            let line = self
                .event_text(&self.join_line(text(&current["source"]), text(&current["status"])));
            self.api
                .call(
                    "editMessageText",
                    json!({"chat_id":dest,"message_id":mid,
                "text":line,"link_preview_options":{"is_disabled":true}}),
                )
                .await
        };
        match tokio::time::timeout(Duration::from_secs(3), update).await {
            Ok(Ok(_)) => {}
            Ok(Err(e))
                if crate::api::rejected(&e, "editMessageText", 400) && fallback.is_some() =>
            {
                // Only a missing or uneditable post warrants a separate
                // result. Never resend the invite metadata on a failed edit.
                if let Some(body) = fallback {
                    self.event(Admission, body).await
                }
            }
            Ok(Err(e)) => eprintln!("Не удалось обновить запись о вступлении: {e}"),
            Err(_) => eprintln!("Время обновления записи о вступлении истекло."),
        }
    }
}
