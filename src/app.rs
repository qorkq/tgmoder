use crate::{api::Api, settings};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use tgmoderator::{commands, engine, storage::Store};

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Message,
    Joined,
    Request,
}

pub struct App {
    pub models: Option<crate::local_models::Sender>,
    pub api: Api,
    pub store: Store,
    pub bot: Value,
}

pub struct Context<'a> {
    pub models: Option<&'a crate::local_models::Sender>,
    pub api: &'a Api,
    pub store: &'a Store,
    pub bot: &'a Value,
    pub user: &'a Value,
    pub chat: &'a Value,
    pub message: &'a Value,
    pub config: &'a Value,
    pub role: &'a str,
    pub now: i64,
}

/// Keep the Telegram identity intact. Only the private welcome screen needs
/// the public username of the original bot.
pub(crate) fn configure_mirror(bot: &mut Value, original: &str) -> Result<()> {
    let source = original.trim();
    let source = source.strip_prefix('@').unwrap_or(source);
    ensure!(
        (5..=32).contains(&source.len())
            && source.as_bytes()[0].is_ascii_alphabetic()
            && source
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && !source.eq_ignore_ascii_case(text(&bot["username"])),
        "В TG_MIRROR_OF укажите имя основного бота, отличное от имени зеркала."
    );
    bot["mirror_of"] = json!(source);
    Ok(())
}

pub fn num(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}
pub fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn admin(role: &str) -> bool {
    matches!(role, "owner" | "admin" | "cofounder")
}
pub fn present(member: &Value) -> bool {
    matches!(
        text(&member["status"]),
        "creator" | "administrator" | "member"
    ) || (member["status"] == "restricted" && member["is_member"] == true)
}

pub fn render(template: &str, user: &Value, chat: &Value) -> String {
    crate::rich_text::RichText::from(template)
        .expand(user, chat)
        .body
        .chars()
        .take(4096)
        .collect()
}

pub fn permissions(enabled: bool) -> Value {
    let mut p = json!({});
    for what in [
        "send_messages",
        "send_audios",
        "send_documents",
        "send_photos",
        "send_videos",
        "send_video_notes",
        "send_voice_notes",
        "send_polls",
        "send_other_messages",
        "add_web_page_previews",
        "change_info",
        "invite_users",
        "pin_messages",
        "manage_topics",
        "react_to_messages",
        "edit_tag",
    ] {
        p[format!("can_{what}")] = json!(enabled);
    }
    p
}

impl App {
    pub fn config(&self, id: i64) -> Result<Value> {
        let saved = self.store.config(id)?;
        let mut config = settings::defaults();
        if let (Some(base), Some(other)) = (config.as_object_mut(), saved.as_object()) {
            base.extend(other.clone());
            // A new installation offers 23:00–09:00 with announcements.
            // Old groups must keep their effective end time and stay quiet.
            if saved["night"].as_str().is_some_and(|v| v != "off") {
                if !other.contains_key("nightEnd") {
                    base.insert("nightEnd".into(), json!("07:00"));
                }
                if !other.contains_key("nightNotices") {
                    base.insert("nightNotices".into(), json!(false));
                }
            }
            if !other.is_empty() && !other.contains_key("blockBots") {
                base.insert("blockBots".to_owned(), json!(false));
            }
            // Previous versions always counted arrivals within a minute.
            if !other.contains_key("massWindow")
                && (other.contains_key("massLimit")
                    || saved["lockMass"] == true
                    || other.contains_key("protectionUntil"))
            {
                base.insert("massWindow".to_owned(), json!(60));
                if !other.contains_key("massLimit") {
                    base.insert("massLimit".to_owned(), json!(10));
                }
            }
            // Leave an existing web-only filter scoped to external sites.
            if !other.contains_key("linksAll")
                && (saved["linksDelete"] == true
                    || saved["links"].as_str().is_some_and(|a| a != "off"))
            {
                base.insert("linksAll".into(), json!(false));
            }
            for rule in ["links", "telegram"] {
                let delete = format!("{rule}Delete");
                if saved[rule].as_str().is_some_and(|s| s != "off") {
                    if !other.contains_key(&delete) {
                        base.insert(
                            delete,
                            json!(saved[rule] == "delete" || saved["keepMessages"] != true),
                        );
                    }
                    if rule == "telegram" && !other.contains_key("telegramBots") {
                        base.insert("telegramBots".into(), json!(true));
                    }
                }
            }
            if !other.contains_key("checkDelete")
                && settings::PROFILE_KEYS
                    .iter()
                    .any(|k| saved[*k].as_str().is_some_and(|s| s != "off"))
            {
                base.insert("checkDelete".into(), json!(saved["keepMessages"] != true));
            }
            // Retain the broader scope of an already enabled quote filter.
            if saved["quote"]
                .as_str()
                .is_some_and(|action| action != "off")
            {
                for key in ["quoteLocal", "quoteFormatting"] {
                    if !other.contains_key(key) {
                        base.insert(key.into(), json!(true));
                    }
                }
            }
            // Existing active timers used to cover all members, including staff.
            if !other.contains_key("timerProtectStaff") && num(&saved["deleteAfter"]) > 0 {
                base.insert("timerProtectStaff".into(), json!(false));
            }
            if !other.contains_key("guardWelcomeLocation") && !other.contains_key("guardWelcome") {
                base.insert("guardWelcomeLocation".into(), json!("private"));
            }
            // Existing groups used one duration for filters and the warning limit.
            if !other.contains_key("warnDuration")
                && let Some(duration) = other.get("duration")
            {
                base.insert("warnDuration".to_owned(), duration.clone());
            }
        }
        Ok(config)
    }

    pub fn context<'a>(
        &'a self,
        chat: &'a Value,
        user: &'a Value,
        message: &'a Value,
        config: &'a Value,
        role: &'a str,
        now: i64,
    ) -> Context<'a> {
        Context {
            models: self.models.as_ref(),
            api: &self.api,
            store: &self.store,
            bot: &self.bot,
            user,
            chat,
            message,
            config,
            role,
            now,
        }
    }

    pub async fn role(&self, group: i64, id: i64) -> Result<String> {
        ensure!(
            self.store.upgraded_to(group)?.is_none(),
            "Откройте настройки новой супергруппы."
        );
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        ensure!(
            present(&live) && live["user"]["id"] == id,
            "Участник больше не состоит в группе."
        );
        Ok(match text(&live["status"]) {
            "creator" => "owner".into(),
            "administrator" => "admin".into(),
            _ => self.store.member(group, id)?["role"]
                .as_str()
                .unwrap_or("user")
                .to_owned(),
        })
    }
}

impl Context<'_> {
    pub fn group(&self) -> i64 {
        num(&self.chat["id"])
    }
    pub fn actor(&self) -> i64 {
        num(&self.user["id"])
    }
    pub fn allowed(&self, name: &str) -> bool {
        if self.config["adminOnly"]
            .as_array()
            .is_some_and(|names| names.iter().any(|n| n == name))
            && !admin(self.role)
        {
            return false;
        }
        let permits = |role: &str| commands::allowed(&json!({"name":name,"role":role})) == true;
        permits(self.role)
            || crate::named_roles::permits(self, name)
            || (!matches!(self.role, "user" | "free")
                && self
                    .store
                    .roles(self.group(), self.actor())
                    .is_ok_and(|roles| roles.iter().any(|r| permits(r))))
    }

    pub async fn send(&self, content: &str, mut extra: Value) -> Result<Value> {
        let dest = self.message["chat"]["id"]
            .as_i64()
            .unwrap_or_else(|| self.group());
        if self.message["is_topic_message"] == true && self.message["message_thread_id"].is_number()
        {
            extra["message_thread_id"] = self.message["message_thread_id"].clone();
        }
        extra["text"] = json!(content.chars().take(4096).collect::<String>());
        self.api.send(dest, extra).await
    }

    async fn decision(
        &self,
        check: Check,
        edited: bool,
        count: i64,
        duplicate: bool,
        discussion: bool,
    ) -> Result<Value> {
        let uid = self.actor();
        let join = check != Check::Message;
        let data = if join {
            json!({"from":self.user})
        } else {
            self.message.clone()
        };
        let mut input = json!({"message":data,"config":self.config,"username":self.bot["username"],
            "now":self.now,"floodCount":count,"duplicate":duplicate,"edited":edited,"join":join,"isDiscussion":discussion});
        if !join {
            if !edited
                && self.config["floodOnce"] == true
                && count >= num(&self.config["floodLimit"]).max(1)
                && matches!(
                    text(&self.config["flood"]),
                    "warn" | "mute" | "kick" | "ban"
                )
            {
                let previous = self.store.get(&self.burst_key(), self.now)?;
                input["floodQuiet"] = json!(previous == self.burst_rule());
            }
            self.link_context(&mut input).await?;
        }
        if data["sender_chat"].is_null() && (!join || self.config["checkJoin"] != false) {
            let enabled = |name: &str| !matches!(text(&self.config[name]), "" | "off");
            let required = |name: &str| {
                check == Check::Request && !matches!(text(&self.config[name]), "delete" | "hint")
            };
            if enabled("avatar") {
                let found = self
                    .api
                    .call("getUserProfilePhotos", json!({"user_id":uid,"limit":1}))
                    .await
                    .ok()
                    .and_then(|v| v["total_count"].as_u64());
                if let Some(total) = found {
                    input["hasAvatar"] = json!(total > 0);
                } else if required("avatar") {
                    anyhow::bail!("Telegram не подтвердил наличие фотографии профиля.");
                }
            }
            if enabled("subscription") {
                if let Some(ok) = self.subscribed(check == Check::Message).await {
                    input["subscribed"] = json!(ok);
                } else if required("subscription") {
                    anyhow::bail!("Telegram не подтвердил статус подписки на канал.");
                }
            }
            if self.config["checkInvite"] == "gate" {
                if !join && self.invite_pending().await? {
                    input["inviteGate"] = json!(true);
                }
            } else if enabled("checkInvite") {
                input["invited"] = json!(num(&self.store.member(self.group(), uid)?["invited"]));
            }
        }
        Ok(engine::evaluate(&input))
    }

    pub(crate) async fn request_profile_ok(&self) -> Result<bool> {
        if self.config["checkJoin"] == false
            || (self.store.member(self.group(), self.actor())?["role"] == "free"
                && crate::member_cards::exemptions::skips_checks(
                    self.store,
                    self.group(),
                    self.actor(),
                )?)
        {
            return Ok(true);
        }
        let hit = self
            .decision(Check::Request, false, 0, false, false)
            .await?;
        if hit.is_null() || matches!(text(&hit["action"]), "delete" | "hint") {
            return Ok(true);
        }
        self.event(
            crate::audit::Event::Admission,
            &format!(
                "Заявка участника {} не прошла проверку · {}",
                self.actor(),
                text(&hit["reason"])
            ),
        )
        .await;
        Ok(false)
    }

    pub async fn check_profile(&self, verified: bool) -> Result<bool> {
        let hit = self.decision(Check::Joined, false, 0, false, false).await?;
        if hit.is_null() || hit["action"] == "delete" {
            return Ok(false);
        }
        if hit["action"] == "hint" {
            self.profile_reminder(&hit).await?;
            return Ok(false);
        }
        self.automatic(&hit, Some(verified)).await?;
        Ok(true)
    }

    async fn automatic(&self, hit: &Value, joined: Option<bool>) -> Result<()> {
        let result = self
            .punish(
                self.actor(),
                text(&hit["action"]),
                num(&hit["seconds"]),
                text(&hit["reason"]),
            )
            .await?;
        if hit["silent"] != true {
            if hit["rule"] == "subscription"
                && hit["action"] == "mute"
                && self.config["subscriptionSelf"] == true
            {
                self.subscription_notice(result, joined).await?;
            } else {
                self.send_notice(result, true).await?;
            }
        }
        Ok(())
    }

    pub async fn filter(&self, edited: bool, discussion: bool) -> Result<bool> {
        match self.role {
            "user" => self.filter_rules(edited, discussion).await,
            "free" => {
                let policy = self.filter_policy()?;
                if policy.is_null() {
                    return Ok(false);
                }
                Context {
                    config: &policy,
                    ..*self
                }
                .filter_rules(edited, discussion)
                .await
            }
            _ => Ok(false),
        }
    }

    fn burst_key(&self) -> String {
        let sender = self.message["sender_chat"]["id"]
            .as_i64()
            .unwrap_or_else(|| self.actor());
        format!("burst:{}:{sender}", self.group())
    }

    fn burst_rule(&self) -> Value {
        json!([
            self.config["flood"],
            self.config["floodLimit"],
            self.config["floodWindow"],
            self.config["floodAlbums"]
        ])
    }

    async fn filter_rules(&self, edited: bool, discussion: bool) -> Result<bool> {
        let chat = self.group();
        let channel = self.message["sender_chat"]["id"].as_i64();
        if channel == Some(chat) || self.message["is_automatic_forward"] == true {
            return Ok(false);
        }
        let (count, duplicate) = if edited {
            (0, false)
        } else {
            self.store.record_rate(
                chat,
                self.message,
                num(&self.config["floodWindow"]),
                self.config["floodAlbums"] != false,
            )?
        };
        let quiet = self.role == "user" && crate::group_modes::quiet(self.config, self.now);
        let presentation = quiet
            && !edited
            && channel.is_none()
            && self
                .store
                .get(&format!("captcha:{chat}:{}", self.actor()), self.now)?["mode"]
                == "presentation";
        let hit = if quiet && !presentation {
            json!({"delete":true,"action":"delete","rule":"silence","reason":"Полная тишина"})
        } else {
            self.decision(Check::Message, edited, count, duplicate, discussion)
                .await?
        };
        if hit.is_null() {
            self.queue_scan()?;
            return Ok(false);
        }
        self.apply_filter(&hit, None).await
    }

    pub(crate) async fn apply_filter(
        &self,
        hit: &Value,
        pending: Option<(&str, &Value)>,
    ) -> Result<bool> {
        let chat = self.group();
        let channel = self.message["sender_chat"]["id"].as_i64();
        // Ordinary messages need no Telegram lookup until a rule matches.
        if channel.is_none() {
            let member = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":chat,"user_id":self.actor()}),
                )
                .await?;
            if member["user"]["id"] != self.actor()
                || matches!(text(&member["status"]), "creator" | "administrator")
            {
                return Ok(false);
            }
        }
        if let Some((key, value)) = pending
            && !self
                .store
                .consume_preview(key, value, chrono::Utc::now().timestamp())?
        {
            return Ok(false);
        }
        let mid = self.message["message_id"]
            .as_i64()
            .context("Нет ID сообщения")?;
        // Deleting content and restricting its sender require different rights.
        // Failure of one operation must not suppress the other.
        let deletion = if hit["delete"] == true {
            if hit["rule"] != "silence" {
                self.copy_violation(mid).await;
            }
            self.api
                .call("deleteMessage", json!({"chat_id":chat,"message_id":mid}))
                .await
                .map(|_| ())
        } else {
            Ok(())
        };
        if hit["action"] == "hint" {
            self.profile_reminder(hit).await?;
            deletion?;
            if hit["delete"] != true {
                self.queue_scan()?;
                return Ok(false);
            }
            return Ok(true);
        }
        if hit["rule"] == "silence" {
            deletion?;
            return Ok(true);
        }
        if let Some(sender) = channel {
            let action = text(&hit["action"]);
            if matches!(action, "ban" | "kick" | "mute" | "warn")
                && crate::channel_roles::sender(self.message, chat) == Some(sender)
            {
                self.automatic_sender(hit).await?;
            } else {
                self.event(
                    crate::audit::Event::Deletion,
                    &format!("Сообщение канала {sender} · {}", text(&hit["reason"])),
                )
                .await;
            }
        } else if hit["action"] != "delete" {
            self.automatic(hit, None).await?;
        } else if deletion.is_ok() {
            self.event(
                crate::audit::Event::Deletion,
                &format!(
                    "Удалено сообщение {mid} · {} · {}",
                    self.actor(),
                    text(&hit["reason"])
                ),
            )
            .await;
        }
        if hit["rule"] == "flood" && hit["action"] != "delete" && self.config["floodOnce"] == true {
            let until = self.now + num(&self.config["floodWindow"]).clamp(1, 300);
            self.store
                .put(&self.burst_key(), &self.burst_rule(), until)?;
        }
        deletion?;
        Ok(true)
    }
}
