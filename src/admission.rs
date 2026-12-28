//! Group membership, join requests, and short-lived challenges. Telegram can
//! report one change through both a service message and a chat_member update.
use crate::app::{Context, permissions};
use crate::challenges;
use crate::templates;
use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use tgmoderator::storage::AdmissionEvent as Metric;

/// Telegram callbacks and the Mini App share a decision, not a string prefix.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CheckResult {
    Passed,
    Quiet,
    Limited,
    Approved,
    Queued,
    Continue,
    Wrong,
    Refused,
    Closed,
    Ineligible,
    Outdated,
    PermissionsChanged,
}

impl CheckResult {
    pub(crate) fn passed(self) -> bool {
        matches!(
            self,
            Self::Passed | Self::Quiet | Self::Limited | Self::Approved | Self::Queued
        )
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Passed => "Готово! Теперь можно писать в группе.",
            Self::Quiet => "Вы прошли проверку. Писать можно будет после окончания режима тишины.",
            Self::Limited => {
                "Вы прошли проверку. Сейчас в группе действуют ограничения для новых участников."
            }
            Self::Approved => "Заявка одобрена. Добро пожаловать в группу!",
            Self::Queued => "Проверка пройдена. Решение по заявке примет администратор.",
            Self::Continue => "Правила приняты. Пройдите проверку в следующем сообщении.",
            Self::Wrong => "Ответ не подошёл. Проверка завершена.",
            Self::Refused => "Вы отказались принять правила. Проверка завершена.",
            Self::Closed => "Сейчас вступить в эту группу нельзя.",
            Self::Ineligible => "Заявка отклонена по условиям входа в группу.",
            Self::Outdated => "Эта кнопка относится к другой или уже завершённой проверке.",
            Self::PermissionsChanged => {
                "Ваши права в группе уже изменились. Я оставил их как есть."
            }
        }
    }
}

fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap_or_default()
}

fn label<'a>(config: &'a Value, field: &str, fallback: &'a str) -> &'a str {
    config[field]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
}

fn blocked(config: &Value, uid: i64) -> bool {
    config["blacklist"]
        .as_array()
        .is_some_and(|ids| ids.contains(&json!(uid)))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Request {
    Queue,
    Approve,
    Decline,
    Challenge { math: bool, manual: bool },
}

fn request_mode(cfg: &Value, uid: i64) -> Request {
    let approval = cfg["approval"].as_str().unwrap_or("off");
    if blocked(cfg, uid)
        || matches!(crate::entry_policy::join(cfg), "kick" | "ban")
        || approval == "decline"
    {
        return Request::Decline;
    }
    let guard = cfg["botGuard"] == true;
    if guard || approval == "captcha" || (approval == "auto" && cfg["captcha"] == true) {
        return Request::Challenge {
            math: approval == "captcha" || (guard && cfg["guardCaptcha"] == true),
            manual: approval == "manual",
        };
    }
    if approval == "auto" {
        Request::Approve
    } else {
        Request::Queue
    }
}

fn callback(chat: i64, user: i64, nonce: &str, index: usize) -> String {
    format!("c:{chat}:{user}:{nonce}:{index}")
}

// Bind to both the Telegram message and this instance of the challenge. A
// stale keyboard after a rejoin, a forwarded copy or another user cannot pass.
fn check_button(
    state: &Value,
    msg: &Value,
    data: &str,
    chat: i64,
    user: i64,
    bot: i64,
) -> Option<bool> {
    if user <= 0
        || bot <= 0
        || chat >= 0
        || id(&state["chat"]) != chat
        || id(&state["user"]) != user
        || id(&msg["from"]) != bot
        || msg["message_id"].as_i64()? <= 0
        || msg["message_id"] != state["message_id"]
        || msg["chat"]["id"] != state["target"]
    {
        return None;
    }
    let index = data.rsplit_once(':')?.1.parse::<usize>().ok()?;
    if index >= usize::try_from(state["n"].as_u64()?).ok()?
        || data != callback(chat, user, state["nonce"].as_str()?, index)
    {
        return None;
    }
    Some(state["correct"].as_u64()? == index as u64)
}

fn own_restriction(member: &Value, until: i64, presentation: bool) -> bool {
    member["status"] == "restricted"
        && member["is_member"] == true
        && member["can_send_messages"] == presentation
        && !member.as_object().is_some_and(|fields| {
            fields.iter().any(|(key, val)| {
                key.starts_with("can_") && key != "can_send_messages" && val == true
            })
        })
        && until > 0
        && member["until_date"] == until
}

pub(crate) fn owns_challenge(live: &Value, state: &Value, group: i64, user: i64) -> bool {
    state["request"] == false
        && live["user"]["id"] == user
        && state["chat"]["id"] == group
        && state["user"]["id"] == user
        && own_restriction(
            live,
            state["until"].as_i64().unwrap_or_default(),
            state["mode"] == "presentation",
        )
}

impl Context<'_> {
    /// Counting is independent of the decision. A reporting problem may
    /// never turn a valid Telegram answer into another approval or a ban.
    pub(crate) fn admission_event(&self, event: Metric) {
        if let Err(e) = self.store.record_admission(self.group(), self.now, event) {
            eprintln!("Не удалось записать статистику проверок: {e}");
        }
    }

    fn admission_key(&self, name: &str) -> String {
        format!("{name}:{}:{}", id(self.chat), id(self.user))
    }

    fn shared_block(&self) -> Result<bool> {
        self.store
            .on_shared_list(self.group(), self.actor(), self.now)
    }

    fn admission_mode(&self) -> Result<Request> {
        Ok(if self.shared_block()? {
            Request::Decline
        } else {
            request_mode(self.config, self.actor())
        })
    }

    pub(crate) fn event_time(&self) -> i64 {
        self.message["date"]
            .as_i64()
            .filter(|v| *v > 0 && *v <= self.now.saturating_add(60))
            .unwrap_or(self.now)
    }

    fn membership_change(&self, kind: &str) -> Result<bool> {
        let key = self.admission_key("membership");
        let prev = self.store.get(&key, self.now)?;
        let at = self.event_time();
        if prev == kind
            || prev["kind"] == kind
            || prev["date"].as_i64().is_some_and(|date| date > at)
        {
            return Ok(false);
        }
        self.store.observe(id(self.chat), self.user, at, kind)?;
        self.store
            .put(&key, &json!({"kind":kind,"date":at}), self.now + 300)?;
        Ok(true)
    }

    pub(crate) async fn admission_template(
        &self,
        target: i64,
        key: &str,
        fallback: &str,
    ) -> Result<Vec<i64>> {
        let fallback = if self.config["attachments"][key]["file_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        {
            ""
        } else {
            fallback
        };
        let content = crate::rich_text::configured_or(
            self.config,
            key,
            label(self.config, key, fallback),
            self.user,
            self.chat,
        );
        let topic = if target == self.group() {
            if key == "welcome" {
                self.config["welcomeTopic"]
                    .as_i64()
                    .or_else(|| self.config["defaultTopic"].as_i64())
            } else {
                self.config["defaultTopic"].as_i64()
            }
        } else {
            None
        };
        templates::send_observed(
            self.api,
            (target, topic),
            self.config,
            key,
            content,
            "all",
            |sent| match key {
                "welcome" => self.track_reply(target, sent, "welcomeNoticeAfter"),
                "goodbye" => self.track_reply(target, sent, "goodbyeNoticeAfter"),
                _ => {}
            },
        )
        .await
    }

    async fn member_notice(&self, target: i64, key: &str, fallback: &str) -> Result<()> {
        let previous_key = format!("notice:{}:{target}:{key}", self.group());
        let clean = self.config[format!("{key}Clean")] == true;
        let previous = if clean {
            self.store.get(&previous_key, self.now)?
        } else {
            Value::Null
        };
        let sent = self.admission_template(target, key, fallback).await?;
        // Never retire the previous post or mark someone as greeted when the
        // replacement failed partway through (for example after a long caption).
        if key == "welcome" {
            if target == self.group() && target < 0 {
                self.record_welcome(&sent)?;
            }
            self.store
                .put(&self.admission_key("welcomed"), &json!(true), 0)?;
        }
        // Telegram only allows deleting ordinary messages sent within 48 hours.
        self.store
            .put(&previous_key, &json!(sent), self.now + 48 * 3600)?;
        for mid in previous
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
        {
            if mid > 0
                && !sent.contains(&mid)
                && self
                    .api
                    .call("deleteMessage", json!({"chat_id":target,"message_id":mid}))
                    .await
                    .is_ok_and(|v| v == true)
                && target == self.group()
            {
                self.store.finish_deletions(target, &[mid], None)?;
            }
        }
        Ok(())
    }

    async fn welcome_member(&self) -> Result<()> {
        let early = self.admission_key("request-greeted");
        if self.store.get(&early, self.now)? == true {
            self.store.remove(&early)?;
            return Ok(());
        }
        if self.config["welcomeOn"] == true
            && !(self.config["welcomeOnce"] == true
                && self.store.get(&self.admission_key("welcomed"), self.now)? == true)
        {
            self.member_notice(
                id(self.chat),
                "welcome",
                "👋 {name}, рады видеть вас в группе «{group}»!",
            )
            .await?;
        }
        Ok(())
    }

    async fn admission_member(&self, user: i64) -> Result<Value> {
        self.api
            .call(
                "getChatMember",
                json!({"chat_id":id(self.chat),"user_id":user}),
            )
            .await
    }

    async fn remove_prompt(&self, state: &Value) {
        let _ = crate::web::session::forget(self, state);
        for mid in state["extra"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
        {
            let _ = self
                .api
                .call(
                    "deleteMessage",
                    json!({"chat_id":state["target"],"message_id":mid}),
                )
                .await;
        }
        if let (Some(chat), Some(message)) =
            (state["target"].as_i64(), state["message_id"].as_i64())
        {
            let _ = self
                .api
                .call(
                    "deleteMessage",
                    json!({"chat_id":chat,"message_id":message}),
                )
                .await;
        }
    }

    async fn cancel_challenge(&self) -> Result<()> {
        let key = self.admission_key("captcha");
        let state = self.store.get(&key, 0)?;
        if state.is_object() && self.store.remove_state(&key, &state)? {
            self.remove_prompt(&state).await;
            self.log_captcha(&state, "ℹ️ Проверка отменена при смене статуса участника.")
                .await;
        }
        Ok(())
    }

    pub async fn joined(&self, inviter: &Value) -> Result<()> {
        let chat = id(self.chat);
        let uid = id(self.user);
        if uid == id(self.bot) {
            return Ok(());
        }
        let inviter_id = id(inviter);
        let direct = (self.direct_invitation()
            && inviter_id > 0
            && inviter_id != uid
            && inviter_id != id(self.bot)
            && inviter["is_bot"] != true)
            .then_some(inviter_id);
        if !self.membership_change("join")? {
            if self.message["new_chat_member"].is_object() {
                self.store
                    .confirm_invitation(chat, uid, self.event_time(), direct, self.now)?;
                self.invite_gate_event(direct).await?;
                self.confirm_bot_inviter(direct).await?;
                self.complete_join_log().await;
            }
            return Ok(());
        }
        self.cancel_challenge().await?;
        self.log_join().await;
        self.store.put(
            &self.admission_key("recentJoin"),
            &json!(self.event_time()),
            self.now + crate::entry_policy::window(self.config),
        )?;
        let verified_key = self.admission_key("verified");
        let confirmation = self.store.get(&verified_key, self.now)?;
        let verified = confirmation == true || confirmation["nonce"].is_string();
        self.store.remove(&verified_key)?;
        if matches!(self.role, "owner" | "admin") {
            return Ok(());
        }

        let bot = self.user["is_bot"] == true;
        let cfg = self.config;
        let local_block = blocked(cfg, uid);
        if !local_block && self.shared_block()? && self.enforce_shared_entry().await? {
            return Ok(());
        }
        let sanction = if local_block {
            Some(("ban", 0, "Чёрный список"))
        } else if matches!(crate::entry_policy::join(cfg), "kick" | "ban") {
            let action = crate::entry_policy::join(cfg);
            Some((
                action,
                if action == "ban" {
                    crate::entry_policy::join_time(cfg)
                } else {
                    0
                },
                "Вступление закрыто",
            ))
        } else if bot && cfg["blockBots"] == true {
            return self.remove_added_bot(inviter, direct).await;
        } else {
            self.mass_sanction()?
        };
        if let Some((action, period, reason)) = sanction {
            self.punish(uid, action, period, reason).await?;
            return Ok(());
        }
        if bot {
            return Ok(());
        }
        self.invite_gate_event(direct).await?;
        if self.message["new_chat_members"].is_array() {
            self.store
                .provisional_invitation(chat, uid, self.event_time(), direct)?;
        } else if let Some(person) = direct {
            self.store.invite(chat, person)?;
        }
        if self.role == "user" {
            let moderated = cfg["checkJoin"] != false && self.check_profile(verified).await?;
            // A warning may leave the member in the group or trigger a sanction
            // at the warning limit. issue_challenge checks the live status before
            // sending the question and never replaces an existing restriction.
            if !verified && cfg["captcha"] == true {
                return self.issue_challenge(chat, true, false, false, None).await;
            }
            if moderated && self.admission_member(uid).await?["status"] != "member" {
                return Ok(());
            }
        }
        if let Err(e) = self.newcomer_limits().await {
            eprintln!("Не удалось применить ограничения для новичков: {e}");
        }
        let greeted = self.admission_key("guard-greeted");
        if verified && self.store.get(&greeted, self.now)? == true {
            self.store.remove(&greeted)?;
            return Ok(());
        }
        self.welcome_member().await
    }

    async fn newcomer_limits(&self) -> Result<()> {
        if !self.join_permissions(None).await? {
            self.newcomer_reactions().await?;
        }
        Ok(())
    }

    pub(crate) async fn resume_join(&self, verified: bool) -> Result<()> {
        if self.config["captcha"] == true && !verified {
            return self
                .issue_challenge(self.group(), true, false, false, None)
                .await;
        }
        self.newcomer_limits().await?;
        self.welcome_member().await
    }

    pub async fn left(&self) -> Result<()> {
        let uid = id(self.user);
        if uid == id(self.bot) || !self.membership_change("leave")? {
            return Ok(());
        }
        self.cancel_challenge().await?;
        self.clear_join_log();
        self.store.remove(&self.admission_key("invite-gate"))?;
        self.store.remove(&self.admission_key("mass-mute"))?;
        self.store.remove(&self.admission_key("bot-added"))?;
        self.store
            .remove(&format!("reminder:{}:{uid}:entryInvites", self.group()))?;
        self.event(
            crate::audit::Event::Leave,
            &format!("📤 Выход · {} [{uid}]", crate::moderation::name(self.user)),
        )
        .await;
        self.store.remove(&self.admission_key("verified"))?;
        self.store.remove(&self.admission_key("joinmsg"))?;
        self.store.remove(&self.admission_key("request-greeted"))?;
        self.store.remove(&self.admission_key("guard-greeted"))?;
        let key = self.admission_key("recentJoin");
        let recent = self.store.get(&key, self.now)?;
        let quick = recent == true
            || recent.as_i64().is_some_and(|at| {
                let elapsed = self.event_time().saturating_sub(at);
                (0..crate::entry_policy::window(self.config)).contains(&elapsed)
            });
        self.store.remove(&key)?;
        let actor = if self.message["from"].is_object() {
            id(&self.message["from"])
        } else {
            id(self.message)
        };
        let voluntary = self.role == "user" && (actor == 0 || actor == uid);
        let cleaned = self
            .clear_arrival(&recent, quick && voluntary && self.user["is_bot"] != true)
            .await?;
        if voluntary
            && let Some((seconds,reason))=crate::entry_policy::departure(self.config,quick)
            // A timed ban or an already completed rejoin must not silently
            // become a permanent ban when a delayed departure event arrives.
            && self.admission_member(uid).await?["status"] == "left"
        {
            self.punish(uid, "ban", seconds, reason).await?;
        }
        if self.config["goodbyeOn"] == true && (!cleaned || self.config["goodbyePrivate"] == true) {
            let target = if self.config["goodbyePrivate"] == true {
                uid
            } else {
                id(self.chat)
            };
            self.member_notice(target, "goodbye", "{name}, спасибо, что были с нами!")
                .await?;
        }
        Ok(())
    }

    async fn resolve_request(&self, approve: bool) -> Result<()> {
        let method = if approve {
            "approveChatJoinRequest"
        } else {
            "declineChatJoinRequest"
        };
        anyhow::ensure!(
            self.api
                .call(
                    method,
                    json!({"chat_id":id(self.chat),"user_id":id(self.user)}),
                )
                .await?
                == true,
            "Telegram не подтвердил решение по заявке."
        );
        self.admission_event(if approve {
            Metric::Approved
        } else {
            Metric::Declined
        });
        Ok(())
    }

    /// Private delivery is best-effort. The user can lose their temporary chat
    /// as soon as another administrator contacts them. This is not a refusal.
    async fn greet_applicant(&self, target: Option<i64>, approving: bool) {
        let early = self.config["approvalWelcome"] == "immediate";
        let on_approval = self.config["approvalWelcome"] == "private"
            && approving
            && self.config["botGuard"] != true;
        let Some(target) = target.filter(|id| *id > 0) else {
            return;
        };
        if !early && !on_approval || self.config["welcomeOn"] != true {
            return;
        }
        let result = async {
            let marker = self.admission_key("request-greeted");
            if self.store.get(&marker, self.now)? == true
                || (self.config["welcomeOnce"] == true
                    && self.store.get(&self.admission_key("welcomed"), self.now)? == true)
            {
                return Ok::<(), anyhow::Error>(());
            }
            self.member_notice(
                target,
                "welcome",
                if early {
                    "{name}, спасибо за заявку в группу «{group}». Она уже на рассмотрении."
                } else {
                    "👋 {name}, рады видеть вас в группе «{group}»!"
                },
            )
            .await?;
            self.store.put(&marker, &json!(true), self.now + 86400)
        }
        .await;
        if let Err(e) = result {
            eprintln!("Не удалось отправить приветствие по заявке: {e}");
        }
    }

    pub(crate) async fn guard_welcome(&self, target: i64) -> Result<()> {
        if target > 0
            && self.config["welcomeOn"] == true
            && self
                .store
                .get(&self.admission_key("request-greeted"), self.now)?
                != true
            && self.config["botGuard"] == true
            && crate::admission_menu::private_welcome(self.config)
            && !(self.config["welcomeOnce"] == true
                && self.store.get(&self.admission_key("welcomed"), self.now)? == true)
        {
            self.member_notice(
                target,
                "welcome",
                "👋 {name}, рады видеть вас в группе «{group}»!",
            )
            .await?;
            self.store.put(
                &self.admission_key("guard-greeted"),
                &json!(true),
                self.now + 300,
            )?;
        }
        Ok(())
    }

    pub async fn request(&self, request: &Value) -> Result<()> {
        let key = self.admission_key("captcha");
        let previous = self.store.get(&key, 0)?;
        let query = request["query_id"].as_str().filter(|q| !q.is_empty());
        // Classic updates have no native query identifier. Their issue
        // date and temporary private chat identify a replay after a restart.
        let issued = request["date"].as_i64().filter(|t| *t > 0);
        let marker = query
            .map(|q| format!("guard-seen:{}:{}:{q}", self.group(), self.actor()))
            .or_else(|| {
                issued.map(|t| {
                    format!(
                        "guard-seen:{}:{}:dm:{t}:{}",
                        self.group(),
                        self.actor(),
                        request["user_chat_id"].as_i64().unwrap_or_default()
                    )
                })
            });
        if let Some(seen) = marker.as_ref()
            && ((query.is_some() && previous["query"].as_str() == query)
                || self.store.get(seen, self.now)? == true)
        {
            return Ok(());
        }
        // Ignore an older event before touching the live challenge or proof.
        // Query IDs identify duplicates, while dates distinguish separate joins.
        if let Some(sent) = issued {
            let dated = self.admission_key("request-date");
            if self
                .store
                .get(&dated, self.now)?
                .as_i64()
                .is_some_and(|last| last > sent)
                || sent > self.now.saturating_add(60)
            {
                return Ok(());
            }
            self.store.put(&dated, &json!(sent), self.now + 86400)?;
        }
        let age = crate::join_deadline::age(request, self.now);
        let expired = query.is_some() && age >= 10;
        self.admission_event(if query.is_some() {
            Metric::Native
        } else {
            Metric::Ordinary
        });
        if expired {
            self.admission_event(Metric::Late);
        }
        // An older request may be delivered after the service message. It
        // must not replace the challenge of someone already in this group.
        if previous["request"] == false
            && (expired
                || issued
                    .zip(previous["started"].as_i64())
                    .is_some_and(|(date, started)| date <= started))
        {
            if !expired && let Some(query) = query {
                crate::join_deadline::Window::new(request, self.now)
                    .answer(self, query, "queue")
                    .await?;
            }
            if let Some(seen) = marker {
                self.store.put(&seen, &json!(true), self.now + 86400)?;
            }
            return Ok(());
        }
        // Invalidate the previous ticket synchronously. Deleting its Telegram
        // messages can wait until after the time-critical query is answered.
        if previous.is_object() {
            self.store.remove_state(&key, &previous)?;
            crate::web::session::forget(self, &previous)?;
        }
        self.store.remove(&self.admission_key("verified"))?;
        self.store.remove(&self.admission_key("guard-greeted"))?;
        let result = if expired {
            // A newer request invalidates the previous private challenge even
            // when the new query itself has already timed out at Telegram.
            Ok(())
        } else {
            self.process_request(request, query).await
        };
        if result.is_err() {
            self.admission_event(Metric::Error);
        }
        if let Some(seen) = marker
            && result.is_ok()
        {
            self.store.put(
                &seen,
                &json!(true),
                self.now + if query.is_some() { 600 } else { 86400 },
            )?;
        }
        if previous.is_object() {
            self.remove_prompt(&previous).await;
        }
        result
    }

    async fn process_request(&self, request: &Value, query: Option<&str>) -> Result<()> {
        let mode = self.admission_mode()?;
        let target = request["user_chat_id"]
            .as_i64()
            .filter(|v| *v > 0 && crate::join_deadline::age(request, self.now) < 295);
        if let Some(query) = query {
            let window = crate::join_deadline::Window::new(request, self.now);
            match mode {
                Request::Decline => return window.answer(self, query, "decline").await,
                Request::Queue => {
                    window.answer(self, query, "queue").await?;
                    self.greet_applicant(target, false).await;
                    return Ok(());
                }
                Request::Approve => {
                    let Some(budget) = window.work(4) else {
                        return window.answer(self, query, "queue").await;
                    };
                    let result = tokio::time::timeout(budget, self.request_profile_ok()).await;
                    let decision = match result {
                        Ok(Ok(true)) if !self.shared_block()? => "approve",
                        Ok(Ok(true)) => "decline",
                        Ok(Ok(false)) => "decline",
                        Ok(Err(e)) => {
                            eprintln!("Не удалось проверить заявку, передаю администраторам: {e}");
                            "queue"
                        }
                        Err(_) => "queue",
                    };
                    if decision == "approve"
                        && let Some(remaining) = window.work(2)
                    {
                        let _ = tokio::time::timeout(remaining, self.greet_applicant(target, true))
                            .await;
                    }
                    let decision = if decision == "approve" && self.shared_block()? {
                        "decline"
                    } else {
                        decision
                    };
                    return window.answer(self, query, decision).await;
                }
                Request::Challenge { .. } => {
                    if self
                        .native_guard(request, query, crate::web_config::web_url())
                        .await?
                    {
                        self.greet_applicant(target, false).await;
                        return Ok(());
                    }
                }
            }
        }
        match mode {
            Request::Queue => {
                self.admission_event(Metric::Queued);
                self.greet_applicant(target, false).await;
                Ok(())
            }
            Request::Decline => self.resolve_request(false).await,
            Request::Approve => {
                let allowed = self.request_profile_ok().await? && !self.shared_block()?;
                if allowed {
                    self.greet_applicant(target, true).await;
                }
                self.resolve_request(allowed && !self.shared_block()?).await
            }
            Request::Challenge { math, manual } => {
                let remaining = 295 - crate::join_deadline::age(request, self.now);
                if remaining < 15 {
                    // The temporary chat can no longer host a complete check.
                    // Do not approve, decline, or start a penalty timer.
                    self.admission_event(Metric::Late);
                    return Ok(());
                }
                self.greet_applicant(target, false).await;
                let target = target.context("У заявки нет личного чата")?;
                if self.config["botGuard"] == true {
                    if self.config["guardWelcome"] == true
                        && self.config["guardWelcomeLocation"].is_null()
                        && self
                            .store
                            .get(&self.admission_key("request-greeted"), self.now)?
                            != true
                    {
                        self.admission_template(
                            target,
                            "welcome",
                            "{name}, спасибо за заявку в группу «{group}». Она уже на рассмотрении.",
                        )
                        .await?;
                    }
                    if self.config["guardRules"] == true {
                        if !crate::web::rules::telegram_ready(self.config) {
                            if query.is_none() {
                                self.admission_event(Metric::Queued);
                            }
                            self.admission_event(Metric::Error);
                            return Ok(());
                        }
                        self.admission_template(
                            target,
                            "rules",
                            "Откройте правила по ссылке перед подтверждением.",
                        )
                        .await?;
                    }
                }
                self.issue_challenge(target, math, true, manual, None).await
            }
        }
    }

    async fn issue_challenge(
        &self,
        target: i64,
        math: bool,
        request: bool,
        manual: bool,
        previous: Option<&Value>,
    ) -> Result<()> {
        let chat = id(self.chat);
        let uid = id(self.user);
        // Never replace a restriction set by staff, even temporarily.
        if !request && self.admission_member(uid).await?["status"] != "member" {
            return Ok(());
        }
        let after_rules = previous.and_then(|s| s["expires"].as_i64());
        let guard = request && self.config["botGuard"] == true;
        let rules_first = guard && self.config["guardRules"] == true && after_rules.is_none();
        let mode = if rules_first {
            "rules"
        } else if guard && self.config["guardCaptcha"] == true {
            label(self.config, "guardMode", "math")
        } else if guard && self.config["guardRules"] == true {
            "rules"
        } else if guard {
            "guard_button"
        } else if request && math && self.config["approval"] == "captcha" {
            "math"
        } else {
            label(self.config, "captchaMode", "button")
        };
        // A user who hasn't joined yet can't introduce themselves in the group.
        let mode = if mode == "presentation" && request {
            "button"
        } else {
            mode
        };
        let max_time = if request {
            (295 - crate::join_deadline::age(self.message, self.now)).clamp(15, 240)
        } else {
            1800
        };
        let timeout = if guard {
            challenges::guard_timeout(self.config).min(max_time)
        } else {
            self.config["captchaTime"]
                .as_i64()
                .unwrap_or(180)
                .clamp(15, max_time)
        };
        let timeout = if let Some(until) = after_rules {
            (until - self.now).clamp(1, timeout)
        } else {
            timeout
        };
        let nonce = format!("{:016x}", rand::random::<u64>());
        let question =
            challenges::question(mode, self.config, self.user, self.chat, timeout, guard);
        let correct = question.correct;
        let choices = question.choices;
        let buttons: Vec<Value> = choices
            .iter()
            .enumerate()
            .map(|(i, answer)| json!({"text":answer,"callback_data":callback(chat,uid,&nonce,i)}))
            .collect();
        let mut payload = json!({"chat_id":target,"text":question.body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true}});
        if question.protected {
            payload["protect_content"] = json!(true);
        }
        if !buttons.is_empty() {
            payload["reply_markup"] =
                json!({"inline_keyboard":buttons.chunks(4).collect::<Vec<_>>()});
        }
        if !request && let Some(topic) = self.config["captchaTopic"].as_i64().filter(|t| *t > 0) {
            payload["message_thread_id"] = json!(topic);
        }
        let mut web = Value::Null;
        if crate::web::provider::Provider::parse(mode).is_some() {
            if let Some(error) = crate::web_config::missing(mode) {
                anyhow::bail!(error);
            }
            let session = crate::web::session::new_id(self.bot);
            let button = crate::web::session::button(self, &session, request)?;
            payload["reply_markup"] = json!({"inline_keyboard":[[button]]});
            web = json!({"id":session,"created":self.now});
        }
        let mut extra = vec![];
        if mode == "rules" && !guard {
            let rules = crate::rich_text::configured_or(
                self.config,
                "rules",
                label(self.config, "rules", "Правила группы пока не опубликованы."),
                self.user,
                self.chat,
            );
            if rules.article.is_some()
                || self.config["attachments"]["rules"].is_object()
                || self.config["buttons"]["rules"].is_array()
                || !rules.entities.is_empty()
                || rules.body.encode_utf16().count() + question.body.encode_utf16().count() > 3800
            {
                extra = templates::send(
                    self.api,
                    target,
                    self.config,
                    "rules",
                    rules,
                    "all",
                    payload["message_thread_id"].as_i64(),
                )
                .await?;
            } else {
                if rules.protected {
                    payload["protect_content"] = json!(true);
                }
                payload["text"] = json!(format!(
                    "{}\n\n{}",
                    question.body,
                    crate::moderation::escape(&rules.body)
                ));
            }
        }
        let message = if let Some(png) = question.image {
            self.api.photo(payload, png).await?
        } else {
            self.api.call("sendMessage", payload).await?
        };
        let mid = message["message_id"]
            .as_i64()
            .context("Telegram не вернул ID капчи")?;
        // A batched update may have waited while other users were processed.
        // Use the time Telegram actually posted the question. An until_date
        // less than 30 seconds in the future would create a permanent mute.
        let sent = message["date"].as_i64().unwrap_or(self.now).max(self.now);
        let mut deadline = sent + timeout;
        if request
            && after_rules.is_none()
            && let Some(at) = self.message["date"].as_i64().filter(|v| *v > 0)
        {
            deadline = deadline.min(at.saturating_add(295));
            if deadline - sent < 15 {
                // Sending the welcome/rules can itself use up the remaining
                // private-chat lifetime. Do not punish an impossible challenge.
                self.remove_prompt(&json!({"target":target,"message_id":mid,"extra":extra}))
                    .await;
                self.admission_event(Metric::Late);
                return Ok(());
            }
        }
        let deadline = after_rules.map_or(deadline, |end| deadline.min(end));
        let until = deadline + 90;
        let target = message["chat"]["id"].as_i64().unwrap_or(target);
        let state = json!({
            "chat":self.chat,"user":self.user,"nonce":nonce,"target":target,"message_id":mid,"started":sent,
            "correct":correct,"n":choices.len(),"until":until,"expires":deadline,"manual":manual,
            "request":request,"web":web,"mode":mode,"extra":extra,"guard":guard,
            "entry":if request{Value::Null}else{self.join_receipt()},
            "thenCaptcha":rules_first && self.config["guardCaptcha"]==true,
            "guardPenalty":self.config["guardPenalty"],
            "deleteService":self.config["captchaDeleteService"]==true,
            "action":label(self.config,"captchaAction","mute"),
            "seconds":self.config["captchaDuration"].as_i64().or_else(||self.config["duration"].as_i64()).unwrap_or(3600)
        });
        let key = self.admission_key("captcha");
        let saved = match previous {
            Some(prev) => self.store.replace_state(&key, prev, &state, deadline),
            None => self.store.put(&key, &state, deadline).map(|_| true),
        };
        if !matches!(saved, Ok(true)) {
            self.remove_prompt(&state).await;
            saved?;
            anyhow::bail!("Проверка уже завершилась или была заменена.");
        }
        if let Err(e) = crate::web::session::register(self, &state) {
            if let Some(old) = previous {
                self.store.replace_state(&key, &state, old, deadline)?;
            } else {
                self.store.remove_state(&key, &state)?;
            }
            self.remove_prompt(&state).await;
            return Err(e);
        }
        if !request {
            // Keep the release automatic even if this process stops or its DB is lost.
            let result = self
                .api
                .call(
                    "restrictChatMember",
                    json!({
                        "chat_id":chat,"user_id":uid,"permissions":challenges::restriction(mode=="presentation"),
                        "use_independent_chat_permissions":true,"until_date":until
                    }),
                )
                .await;
            if let Err(e) = result {
                self.store.remove_state(&key, &state)?;
                self.remove_prompt(&state).await;
                return Err(e);
            }
        }
        if previous.is_none() {
            self.admission_event(if request {
                Metric::Private
            } else {
                Metric::Group
            });
        }
        Ok(())
    }

    async fn resolve_challenge(&self, state: &Value, approve: bool) -> Result<()> {
        if let Some(query) = state["query"].as_str() {
            self.answer_join_query(query, if approve { "approve" } else { "decline" })
                .await
        } else {
            self.resolve_request(approve).await
        }
    }

    async fn challenge_failure(&self, challenge: &Value) -> Result<()> {
        if challenge["request"] == true {
            let manual = challenge["manual"] == true
                || self.config["approval"] == "manual"
                || (challenge["guard"] == true && self.config["botGuard"] != true);
            let resolution = if !manual {
                self.resolve_challenge(challenge, false).await?;
                if challenge["guard"] == true
                    && challenge["guardPenalty"] == "ban"
                    && self.config["guardPenalty"] == "ban"
                {
                    match self.ban_declined_applicant(challenge).await {
                        Ok(true) => "Заявка отклонена. Пользователь заблокирован.",
                        Ok(false) => "Заявка отклонена. Условия изменились, бан не применён.",
                        Err(e) => {
                            eprintln!("Заявка отклонена, заблокировать участника не удалось: {e}");
                            "Заявка отклонена. Не удалось подтвердить блокировку."
                        }
                    }
                } else {
                    "Заявка отклонена."
                }
            } else {
                if let Some(query) = challenge["query"].as_str() {
                    self.answer_join_query(query, "queue").await?;
                } else {
                    self.admission_event(Metric::Queued);
                }
                "Решение оставлено администраторам."
            };
            let why = if challenge["answering"] == false {
                "Неверный ответ или отказ."
            } else {
                "Время истекло."
            };
            self.event(
                crate::audit::Event::Admission,
                &format!(
                    "Проверка заявки не пройдена · {}\n{why} {resolution}",
                    self.actor()
                ),
            )
            .await;
        } else {
            // If another moderator changed the restriction or approved a
            // different user state in the meantime, that decision takes priority.
            let action = label(challenge, "action", "kick");
            let seconds = if action == "kick" {
                0
            } else {
                challenge["seconds"].as_i64().unwrap_or(3600)
            };
            let applied = self.punish_challenge(challenge, action, seconds).await?;
            let reason = if challenge["answering"] == false {
                "неверный ответ или отказ"
            } else {
                "время истекло"
            };
            let consequence = match (applied, action) {
                (false, _) => "Права изменились, наказание не применено.",
                (true, "kick") => "Участник исключён.",
                (true, "ban") => "Участник заблокирован.",
                (true, "mute") => "Участник ограничен.",
                _ => "Применено наказание.",
            };
            self.log_captcha(
                challenge,
                &format!("❌ Капча не пройдена — {reason}. {consequence}"),
            )
            .await;
            if applied && challenge["deleteService"] == true {
                let key = self.admission_key("joinmsg");
                if let Some(mid) = self.store.get(&key, self.now)?.as_i64().filter(|m| *m > 0) {
                    let _ = self
                        .api
                        .call(
                            "deleteMessage",
                            json!({"chat_id":self.group(),"message_id":mid}),
                        )
                        .await;
                }
                self.store.remove(&key)?;
            }
        }
        Ok(())
    }

    pub async fn expire(&self, challenge: &Value) -> Result<()> {
        let saved = self.store.get(&self.admission_key("captcha"), 0)?;
        if !challenge["nonce"].is_string()
            || saved != *challenge
            || challenge["expires"]
                .as_i64()
                .is_none_or(|expires| expires > self.now)
        {
            return Ok(());
        }
        // The process may have restarted while submitting a correct answer.
        // An unknown delivery outcome must never become an automatic penalty.
        let interrupted = challenge["answering"] == true
            || (challenge["answering"].is_null()
                && (challenge["verificationInterrupted"] == true
                    || challenge["verifyingUntil"].is_number()));
        if interrupted {
            self.log_captcha(
                challenge,
                "ℹ️ Не удалось подтвердить результат. Наказание не применено.",
            )
            .await;
            if let Some(q) = challenge["query"].as_str() {
                self.answer_join_query(q, "queue").await?;
            } else if challenge["request"] == true {
                self.admission_event(Metric::Queued);
            }
        } else {
            self.challenge_failure(challenge).await?;
        }
        if self
            .store
            .remove_state(&self.admission_key("captcha"), challenge)?
        {
            self.admission_event(match challenge["answering"].as_bool() {
                Some(false) => Metric::Wrong,
                _ if interrupted => Metric::Interrupted,
                _ => Metric::Expired,
            });
            self.remove_prompt(challenge).await;
        }
        Ok(())
    }

    pub async fn presentation_message(&self) -> Result<bool> {
        let key = self.admission_key("captcha");
        let state = self.store.get(&key, 0)?;
        if state["request"] != false || state["mode"] != "presentation" {
            return Ok(false);
        }
        let fresh = state["expires"].as_i64().is_some_and(|t| t > self.now);
        if !fresh || !challenges::adequate_introduction(self.message) {
            let _ = self
                .api
                .call(
                    "deleteMessage",
                    json!({"chat_id":self.group(),"message_id":self.message["message_id"]}),
                )
                .await;
            return Ok(true);
        }
        self.finish_challenge(&state, true).await?;
        if crate::group_modes::quiet(self.config, self.now) {
            self.api
                .call(
                    "deleteMessage",
                    json!({"chat_id":self.group(), "message_id":self.message["message_id"]}),
                )
                .await?;
        }
        Ok(true)
    }

    pub async fn captcha_answer(&self, data: &str) -> Result<String> {
        let key = self.admission_key("captcha");
        let state = self.store.get(&key, self.now)?;
        // A retry of the expiry job can extend storage TTL, never the deadline.
        if state["expires"].as_i64().is_none_or(|t| t <= self.now) {
            return Ok(CheckResult::Outdated.message().into());
        }
        let Some(correct) = check_button(
            &state,
            self.message,
            data,
            self.group(),
            self.actor(),
            id(self.bot),
        ) else {
            return Ok(CheckResult::Outdated.message().into());
        };
        Ok(self
            .finish_challenge(&state, correct)
            .await?
            .message()
            .to_owned())
    }

    pub(crate) async fn finish_challenge(
        &self,
        state: &Value,
        correct: bool,
    ) -> Result<CheckResult> {
        let key = self.admission_key("captcha");
        let until = state["expires"].as_i64().unwrap_or_default();
        let mut claimed = state.clone();
        if until <= self.now || state["answering"].is_boolean() || !state["nonce"].is_string() {
            return Ok(CheckResult::Outdated);
        }
        claimed["answering"] = json!(correct);
        if !self
            .store
            .replace_state(&key, state, &claimed, until.max(self.now + 90))?
        {
            return Ok(CheckResult::Outdated);
        }
        let outcome = self.complete_challenge(&claimed, correct).await;
        if outcome.is_err() {
            self.admission_event(Metric::Error);
            if correct {
                self.store.replace_state(&key, &claimed, state, until)?;
            } else {
                // Refusing a challenge is final even when the network is down.
                // Keep the rejection pending and let the expiry job retry it.
                let mut failed = claimed.clone();
                failed["expires"] = json!(self.now);
                let wait = outcome
                    .as_ref()
                    .err()
                    .and_then(crate::api::retry_after)
                    .unwrap_or(5);
                self.store
                    .replace_state(&key, &claimed, &failed, self.now + wait)?;
            }
        } else {
            if self.store.remove_state(&key, &claimed)? && !correct {
                self.admission_event(Metric::Wrong);
            }
            self.remove_prompt(state).await;
        }
        outcome
    }

    async fn complete_challenge(&self, state: &Value, correct: bool) -> Result<CheckResult> {
        if !correct {
            self.challenge_failure(state).await?;
            return Ok(if state["mode"] == "rules" {
                CheckResult::Refused
            } else {
                CheckResult::Wrong
            });
        }
        if state["request"] == true {
            let mode = self.admission_mode()?;
            if mode == Request::Decline {
                self.resolve_challenge(state, false).await?;
                return Ok(CheckResult::Closed);
            }
            if state["thenCaptcha"] == true
                && self.config["botGuard"] == true
                && self.config["guardCaptcha"] == true
            {
                let ctx = Context {
                    chat: &state["chat"],
                    user: &state["user"],
                    ..*self
                };
                ctx.issue_challenge(
                    state["target"].as_i64().unwrap_or_default(),
                    true,
                    true,
                    state["manual"] == true,
                    Some(state),
                )
                .await?;
                return Ok(CheckResult::Continue);
            }
            let manual = state["manual"] == true
                || matches!(
                    mode,
                    Request::Queue | Request::Challenge { manual: true, .. }
                );
            if !manual && !self.request_profile_ok().await? {
                self.resolve_challenge(state, false).await?;
                return Ok(CheckResult::Ineligible);
            }
            let key = self.admission_key("verified");
            let proof = json!({"nonce":state["nonce"]});
            if self.store.get(&self.admission_key("captcha"), 0)? != *state {
                return Ok(CheckResult::Outdated);
            }
            self.store
                .put(&key, &proof, self.now + if manual { 86400 } else { 300 })?;
            if manual {
                if let Some(query) = state["query"].as_str()
                    && let Err(e) = self.answer_join_query(query, "queue").await
                {
                    self.store.remove_state(&key, &proof)?;
                    return Err(e);
                }
                if state["query"].is_null() {
                    self.admission_event(Metric::Queued);
                }
                self.admission_event(Metric::Passed);
                self.event(
                    crate::audit::Event::Admission,
                    &format!(
                        "Заявка проверена · {}. Ожидает решения администратора.",
                        self.actor()
                    ),
                )
                .await;
                return Ok(CheckResult::Queued);
            }
            if state["guard"] != true {
                let ctx = Context {
                    chat: &state["chat"],
                    user: &state["user"],
                    ..*self
                };
                ctx.greet_applicant(state["target"].as_i64(), true).await;
            }
            if state["guard"] == true && self.config["guardWelcomeLocation"].is_string() {
                let ctx = Context {
                    chat: &state["chat"],
                    user: &state["user"],
                    ..*self
                };
                if let Err(e) = ctx
                    .guard_welcome(state["target"].as_i64().unwrap_or_default())
                    .await
                {
                    eprintln!("Не удалось отправить приветствие в личный чат: {e}");
                }
            }
            if self.store.get(&self.admission_key("captcha"), 0)? != *state {
                self.store.remove_state(&key, &proof)?;
                return Ok(CheckResult::Outdated);
            }
            if self.shared_block()? {
                self.store.remove_state(&key, &proof)?;
                self.resolve_challenge(state, false).await?;
                return Ok(CheckResult::Closed);
            }
            if let Err(e) = self.resolve_challenge(state, true).await {
                self.store.remove_state(&key, &proof)?;
                return Err(e);
            }
            self.admission_event(Metric::Passed);
            self.event(
                crate::audit::Event::Admission,
                &format!("✅ Заявка одобрена после проверки · {}", self.actor()),
            )
            .await;
            Ok(CheckResult::Approved)
        } else {
            let live = self.admission_member(self.actor()).await?;
            if self.store.get(&self.admission_key("captcha"), 0)? != *state
                || !owns_challenge(&live, state, self.group(), self.actor())
            {
                self.log_captcha(
                    state,
                    "ℹ️ Проверка остановлена. Права участника уже изменены.",
                )
                .await;
                return Ok(CheckResult::PermissionsChanged);
            }
            let group = Context {
                chat: &state["chat"],
                user: &state["user"],
                ..*self
            };
            let limited = group.join_permissions(Some(state)).await?;
            if !limited {
                self.api.call("restrictChatMember",json!({
                    "chat_id":self.group(),"user_id":self.actor(),"permissions":permissions(true),
                    "use_independent_chat_permissions":true
                })).await?;
                if let Err(e) = group.newcomer_reactions().await {
                    eprintln!("Не удалось временно ограничить реакции: {e}");
                }
            }
            self.admission_event(Metric::Passed);
            // A failed greeting must never make the solved challenge reusable.
            if let Err(error) = group.welcome_member().await {
                eprintln!("Не удалось отправить приветствие: {error}");
            }
            self.log_captcha(state, "✅ Капча пройдена.").await;
            Ok(if crate::group_modes::quiet(self.config, self.now) {
                CheckResult::Quiet
            } else if limited {
                CheckResult::Limited
            } else {
                CheckResult::Passed
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::Api, app::App};
    use std::{cell::RefCell, rc::Rc};
    use tgmoderator::storage::Store;

    type Calls = Rc<RefCell<Vec<(String, Value)>>>;
    const KEY: &str = "captcha:-1001:42";

    fn mock_app() -> Result<(App, Calls)> {
        let calls = Calls::default();
        let log = calls.clone();
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        api.mock = Some(Box::new(move |method, body| {
            let mut rows = log.borrow_mut();
            rows.push((method.into(), body.clone()));
            Ok(match method {
                "sendMessage" | "sendVoice" | "sendPhoto" | "sendVideo" | "sendAnimation"
                | "sendAudio" | "sendDocument" => {
                    json!({"message_id":50 + rows.len(),"chat":{"id":body["chat_id"]}})
                }
                "getChat" => json!({"id":body["chat_id"],"type":"supergroup"}),
                "getChatMember" => {
                    let last = rows
                        .iter()
                        .rev()
                        .find(|(method, action)| {
                            matches!(
                                method.as_str(),
                                "restrictChatMember" | "banChatMember" | "unbanChatMember"
                            ) && action["user_id"] == body["user_id"]
                                && action["chat_id"] == body["chat_id"]
                        })
                        .map(|(method, action)| (method.as_str(), action));
                    match last {
                        Some(("banChatMember", _)) => {
                            json!({"status":"kicked","user":{"id":body["user_id"]}})
                        }
                        Some(("unbanChatMember", _)) => {
                            json!({"status":"left","user":{"id":body["user_id"]}})
                        }
                        Some(("restrictChatMember", action))
                            if action["until_date"].is_number() =>
                        {
                            json!({"status":"restricted","user":{"id":body["user_id"]},
                                "is_member":true,"can_send_messages":false,"until_date":action["until_date"]})
                        }
                        _ => json!({"status":"member","user":{"id":body["user_id"]}}),
                    }
                }
                _ => Value::Bool(true),
            })
        }));
        Ok((
            App {
                api,
                store: Store::open(":memory:")?,
                models: None,
                bot: json!({"id":999}),
            },
            calls,
        ))
    }

    fn count(calls: &Calls, method: &str) -> usize {
        calls.borrow().iter().filter(|(m, _)| m == method).count()
    }

    fn answer(state: &Value) -> (String, Value) {
        (
            callback(
                -1001,
                42,
                state["nonce"].as_str().unwrap(),
                state["correct"].as_u64().unwrap() as usize,
            ),
            json!({"chat":{"id":state["target"]},"message_id":state["message_id"],"from":{"id":999}}),
        )
    }

    #[tokio::test]
    async fn welcome_once_is_per_group_and_user_and_survives_leaving() -> Result<()> {
        let (app, calls) = mock_app()?;
        let cfg = json!({"welcomeOn":true,"welcomeOnce":true,"checkJoin":false});
        for (chat_id, uid) in [(-1001, 42), (-1001, 42), (-1002, 42), (-1001, 43)] {
            let group = json!({"id":chat_id,"title":"Группа"});
            let user = json!({"id":uid,"first_name":"Саша"});
            let ctx = app.context(&group, &user, &user, &cfg, "user", 100);
            ctx.joined(&user).await?;
            ctx.left().await?;
        }
        assert_eq!(count(&calls, "sendMessage"), 3);
        assert_eq!(
            calls.borrow()[0].1["text"],
            "👋 Саша, рады видеть вас в группе «Группа»!"
        );
        assert_eq!(count(&calls, "deleteMessage"), 0);
        Ok(())
    }

    #[tokio::test]
    async fn replacement_cleans_each_piece_only_after_a_complete_success() -> Result<()> {
        let (mut app, calls) = mock_app()?;
        let cfg = json!({"welcomeOn":true,"welcomeClean":true,"welcomeOnce":true,
            "welcome":"x".repeat(1025), "attachments":{"welcome":{"type":"photo","file_id":"f"}}});
        let group = json!({"id":-1001});
        let first = json!({"id":42});
        let second = json!({"id":43});
        app.context(&group, &first, &first, &cfg, "user", 100)
            .welcome_member()
            .await?;
        assert_eq!(count(&calls, "sendPhoto"), 1);
        assert_eq!(count(&calls, "sendMessage"), 1);
        let working = app.api.mock.take();
        app.api.mock = Some(Box::new(|method, _| {
            if method == "sendPhoto" {
                return Ok(json!({"message_id":90}));
            }
            assert_eq!(method, "sendMessage");
            anyhow::bail!("Temporary failure")
        }));
        assert!(
            app.context(&group, &second, &second, &cfg, "user", 101)
                .welcome_member()
                .await
                .is_err()
        );
        app.api.mock = working;
        app.context(&group, &second, &second, &cfg, "user", 102)
            .welcome_member()
            .await?;
        let calls = calls.borrow();
        assert_eq!(
            calls
                .iter()
                .map(|(method, _)| method.as_str())
                .collect::<Vec<_>>(),
            [
                "sendPhoto",
                "sendMessage",
                "sendPhoto",
                "sendMessage",
                "deleteMessage",
                "deleteMessage"
            ]
        );
        assert_eq!(calls[4].1, json!({"chat_id":-1001,"message_id":51}));
        assert_eq!(calls[5].1, json!({"chat_id":-1001,"message_id":52}));
        Ok(())
    }

    #[tokio::test]
    async fn goodbye_cleanup_never_crosses_groups_recipients_or_notice_types() -> Result<()> {
        let (app, calls) = mock_app()?;
        let cfg = json!({"welcomeOn":true,"goodbyePrivate":true,"goodbyeOn":true,"goodbyeClean":true,
            "goodbye":"Пока, {id}!","checkJoin":false});
        for (group_id, uid) in [(-1001, 42), (-1001, 43), (-1002, 42), (-1001, 42)] {
            let group = json!({"id":group_id});
            let user = json!({"id":uid});
            let ctx = app.context(&group, &user, &user, &cfg, "user", 100);
            ctx.joined(&user).await?;
            ctx.left().await?;
        }
        assert_eq!(count(&calls, "sendMessage"), 8);
        assert_eq!(count(&calls, "deleteMessage"), 1);
        let rows = calls.borrow();
        assert_eq!(rows[1].1["chat_id"], 42);
        assert_eq!(rows[1].1["text"], "Пока, 42!");
        assert_eq!(rows[3].1["chat_id"], 43);
        assert_eq!(
            rows.last().unwrap().1,
            json!({"chat_id":42,"message_id":52})
        );
        Ok(())
    }

    #[tokio::test]
    async fn private_guard_sends_saved_media_and_buttons_before_challenge() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001,"title":"Чат"});
        let user = json!({"id":42,"first_name":"Тест"});
        let links = json!([[{"text":"Группа","url":"https://t.me/example"}]]);
        let cfg = json!({"botGuard":true,"guardWelcome":true,"guardRules":true,"welcomeOn":true,"welcomeOnce":true,
            "attachments":{"welcome":{"type":"animation","file_id":"gif"},"rules":{"type":"document","file_id":"doc"}},
            "buttons":{"rules":links,"welcome":links},"rules":"Правила для {name} в {group}"});
        let ctx = app.context(&chat, &user, &user, &cfg, "user", 100);
        ctx.request(&json!({"user_chat_id":42000})).await?;
        ctx.welcome_member().await?;
        let rows = calls.borrow();
        assert_eq!(rows[0].0, "sendAnimation");
        assert!(rows[0].1.get("caption").is_none());
        assert_eq!(rows[1].0, "sendDocument");
        assert_eq!(rows[1].1["caption"], "Правила для Тест в Чат");
        for (_, body) in rows.iter().take(2) {
            assert_eq!(body["chat_id"], 42000);
            assert_eq!(body["reply_markup"]["inline_keyboard"], links);
        }
        assert_eq!(rows[2].0, "sendMessage");
        assert_eq!(rows[3].0, "sendAnimation");
        assert_eq!(rows[3].1["chat_id"], -1001);
        Ok(())
    }

    #[test]
    fn arithmetic_choices_are_distinct_and_buttons_fit_telegram() {
        for _ in 0..50 {
            let (q, mut choices, correct) = challenges::arithmetic();
            let sum: i32 = q
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|n| n.parse::<i32>().ok())
                .sum();
            assert_eq!(choices[correct], sum.to_string());
            choices.sort();
            choices.dedup();
            assert_eq!(choices.len(), 4);
        }
        let max = (1_i64 << 52) - 1;
        assert!(callback(-max, max, "123456789abcdef0", 3).len() <= 64);
        assert!(own_restriction(
            &json!({"status":"restricted","is_member":true,"can_send_messages":false,"until_date":100}),
            100,
            false
        ));
        assert!(!own_restriction(
            &json!({"status":"restricted","is_member":true,"can_send_messages":false,"until_date":0}),
            100,
            false
        ));
    }

    #[test]
    fn guard_and_approval_precedence() {
        assert_eq!(request_mode(&json!({}), 42), Request::Queue);
        assert_eq!(
            request_mode(&json!({"approval":"manual"}), 42),
            Request::Queue
        );
        assert_eq!(
            request_mode(&json!({"approval":"auto"}), 42),
            Request::Approve
        );
        assert_eq!(
            request_mode(&json!({"approval":"captcha"}), 42),
            Request::Challenge {
                math: true,
                manual: false
            }
        );
        assert_eq!(
            request_mode(&json!({"botGuard":true}), 42),
            Request::Challenge {
                math: false,
                manual: false
            }
        );
        assert_eq!(
            request_mode(
                &json!({"approval":"manual","botGuard":true,"guardCaptcha":true}),
                42
            ),
            Request::Challenge {
                math: true,
                manual: true
            }
        );
        assert_eq!(
            request_mode(&json!({"approval":"decline","botGuard":true}), 42),
            Request::Decline
        );
        assert_eq!(
            request_mode(&json!({"approval":"auto","blacklist":[42]}), 42),
            Request::Decline
        );
    }

    #[tokio::test]
    async fn private_guard_binds_message_and_does_not_repeat_at_join() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001,"title":"Группа"});
        let user = json!({"id":42,"first_name":"Тест"});
        let cfg = json!({"botGuard":true,"guardRules":true,"guardWelcome":true,"approval":"off",
            "captcha":true,"rules":"Не флудить","checkJoin":false});
        let empty = json!({});
        let ctx = app.context(&chat, &user, &empty, &cfg, "user", 10);
        ctx.request(&json!({"user_chat_id":42000})).await?;
        assert_eq!(count(&calls, "sendMessage"), 3);
        let state = app.store.get(KEY, 10)?;
        assert_eq!(state["n"], 2);
        let (data, msg) = answer(&state);
        assert!(check_button(&state, &msg, &data, -1001, 43, 999).is_none());
        assert!(check_button(&state, &msg, &data, -1001, 42, 998).is_none());
        assert!(
            check_button(
                &state,
                &msg,
                &data.replace("c:-1001:", "c:-1002:"),
                -1001,
                42,
                999
            )
            .is_none()
        );
        let mut stale = msg.clone();
        stale["message_id"] = json!(40);
        assert!(check_button(&state, &stale, &data, -1001, 42, 999).is_none());
        let reply = app.context(&chat, &user, &msg, &cfg, "user", 12);
        reply.captcha_answer(&data).await?;
        reply.captcha_answer(&data).await?;
        assert_eq!(count(&calls, "approveChatJoinRequest"), 1);
        assert_eq!(count(&calls, "deleteMessage"), 1);
        ctx.joined(&json!({"id":51})).await?;
        ctx.joined(&json!({"id":51})).await?;
        assert_eq!(app.store.member(-1001, 51)?["invited"], 1);
        assert_eq!(count(&calls, "restrictChatMember"), 0);
        Ok(())
    }

    #[tokio::test]
    async fn group_challenge_is_temporary_and_respects_staff_changes() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001,"title":"Группа"});
        let user = json!({"id":42,"first_name":"Иван"});
        let cfg = json!({"captcha":true,"captchaTime":30,"checkJoin":false,
            "welcomeOn":true,"welcome":"Привет, {name}! {group}"});
        let empty = json!({});
        let ctx = app.context(&chat, &user, &empty, &cfg, "user", 100);
        ctx.joined(&user).await?;
        let state = app.store.get(KEY, 100)?;
        assert_eq!(state["until"], 220);
        let (data, msg) = answer(&state);
        let bare_chat = json!({"id":-1001});
        let answerer = app.context(&bare_chat, &user, &msg, &cfg, "user", 110);
        answerer.captcha_answer(&data).await?;
        assert!(app.store.get(KEY, 0)?.is_null());
        assert_eq!(count(&calls, "restrictChatMember"), 2);
        assert!(
            calls
                .borrow()
                .iter()
                .any(|(_, v)| v["text"] == "Привет, Иван! Группа")
        );
        ctx.left().await?;
        ctx.joined(&user).await?;
        let new_state = app.store.get(KEY, 100)?;
        let (new_data, new_msg) = answer(&new_state);
        assert!(check_button(&new_state, &msg, &data, -1001, 42, 999).is_none());
        calls.borrow_mut().push((
            "restrictChatMember".into(),
            json!({"chat_id":-1001,"user_id":42,"until_date":1000}),
        ));
        let reply = app.context(&chat, &user, &new_msg, &cfg, "user", 120);
        let before = count(&calls, "restrictChatMember");
        reply.captcha_answer(&new_data).await?;
        assert_eq!(count(&calls, "restrictChatMember"), before);
        Ok(())
    }

    #[tokio::test]
    async fn a_failed_challenge_never_restores_the_captcha_after_unmute() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001});
        let user = json!({"id":42});
        let cfg = json!({"captcha":true, "captchaTime":30, "checkJoin":false,
          "captchaAction":"mute", "captchaDuration":300});
        let ctx = app.context(&chat, &user, &Value::Null, &cfg, "user", 100);
        ctx.joined(&user).await?;
        let old = app.store.get(KEY, 100)?;
        ctx.finish_challenge(&old, false).await?;
        let ban = app.store.get("sanction:-1001:42", 100)?;
        assert_eq!(ban["action"], "mute");
        assert!(ban["previous"].is_null());
        assert_eq!(count(&calls, "restrictChatMember"), 2);
        ctx.finish_challenge(&old, false).await?;
        assert_eq!(count(&calls, "restrictChatMember"), 2);
        ctx.punish(42, "unmute", 0, "").await?;
        let calls = calls.borrow();
        let (_, unlock) = calls
            .iter()
            .rev()
            .find(|(method, _)| method == "restrictChatMember")
            .unwrap();
        assert_eq!(unlock["permissions"], permissions(true));
        assert!(unlock["until_date"].is_null());
        Ok(())
    }

    #[tokio::test]
    async fn a_profile_warning_does_not_skip_the_group_challenge() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001,"title":"Группа"});
        let user = json!({"id":42,"first_name":"Тест"});
        let cfg = json!({"checkJoin":true,"checks":"warn","warnLimit":3,
            "captcha":true,"welcomeOn":true,"welcome":"Привет, {name}!"});
        let ctx = app.context(&chat, &user, &user, &cfg, "user", 100);
        ctx.joined(&user).await?;
        assert_eq!(app.store.member(-1001, 42)?["warns"], 1);
        let challenge = app.store.get(KEY, 100)?;
        assert_eq!(challenge["request"], false);
        assert_eq!(count(&calls, "restrictChatMember"), 1);
        let greeted = || {
            calls
                .borrow()
                .iter()
                .any(|(_, v)| v["text"] == "Привет, Тест!")
        };
        assert!(!greeted());
        let (data, msg) = answer(&challenge);
        app.context(&chat, &user, &msg, &cfg, "user", 110)
            .captcha_answer(&data)
            .await?;
        assert!(greeted());
        Ok(())
    }

    #[tokio::test]
    async fn warning_limit_sanctions_block_challenge_and_greeting() -> Result<()> {
        for action in ["mute", "kick", "ban"] {
            for captcha in [false, true] {
                let (app, calls) = mock_app()?;
                let chat = json!({"id":-1001});
                let user = json!({"id":42,"first_name":"Тест"});
                let cfg = json!({"checkJoin":true,"checks":"warn","warnLimit":1,
                    "warnAction":action,"duration":600,"captcha":captcha,
                    "silent":true,"welcomeOn":true,"welcome":"Привет!"});
                app.context(&chat, &user, &user, &cfg, "user", 100)
                    .joined(&user)
                    .await?;
                assert!(app.store.get(KEY, 0)?.is_null());
                assert_eq!(count(&calls, "sendMessage"), 0);
                assert_eq!(
                    count(&calls, "restrictChatMember"),
                    usize::from(action == "mute")
                );
                assert_eq!(
                    count(&calls, "unbanChatMember"),
                    usize::from(action == "kick")
                );
                assert_eq!(count(&calls, "banChatMember"), usize::from(action == "ban"));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn tenth_join_and_blacklist_are_enforced_once() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001});
        let cfg = json!({"lockMass":true,"checkJoin":false,"blacklist":[15]});
        for n in 1..=10 {
            let user = json!({"id":n});
            let ctx = app.context(&chat, &user, &Value::Null, &cfg, "user", 10);
            ctx.joined(&user).await?;
            ctx.joined(&user).await?;
        }
        assert_eq!(app.store.recent_joins(-1001, 10)?, 10);
        assert_eq!(count(&calls, "unbanChatMember"), 1);
        assert_eq!(count(&calls, "banChatMember"), 0);
        let blacklisted = json!({"id":15});
        app.context(&chat, &blacklisted, &Value::Null, &cfg, "user", 11)
            .joined(&blacklisted)
            .await?;
        assert_eq!(count(&calls, "banChatMember"), 1);
        Ok(())
    }

    #[tokio::test]
    async fn departure_by_admin_never_converts_to_a_permaban() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001});
        let user = json!({"id":42});
        let by_admin = json!({"id":70});
        let cfg = json!({"lockLeave":true,"goodbyeOn":true,"goodbye":"Пока, {id}!"});
        let ctx = app.context(&chat, &user, &by_admin, &cfg, "user", 15);
        ctx.left().await?;
        ctx.left().await?;
        assert_eq!(count(&calls, "getChatMember"), 0);
        assert_eq!(count(&calls, "banChatMember"), 0);
        assert_eq!(count(&calls, "sendMessage"), 1);
        assert_eq!(calls.borrow()[0].1["text"], "Пока, 42!");
        Ok(())
    }

    #[tokio::test]
    async fn expired_button_does_not_approve_and_manual_requests_are_queued() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001});
        let user = json!({"id":42});
        let cfg = json!({"approval":"captcha","captchaTime":30});
        let empty = json!({});
        let ctx = app.context(&chat, &user, &empty, &cfg, "user", 100);
        ctx.request(&json!({"query_id":"xyz"})).await?;
        assert_eq!(
            calls.borrow()[0].1,
            json!({"chat_join_request_query_id":"xyz","result":"queue"})
        );
        ctx.request(&json!({"user_chat_id":42})).await?;
        let state = app.store.get(KEY, 100)?;
        let (data, msg) = answer(&state);
        let late = app.context(&chat, &user, &msg, &cfg, "user", 130);
        app.store.put(KEY, &state, 145)?; // expiry task rescheduled after network error
        late.captcha_answer(&data).await?;
        assert_eq!(count(&calls, "approveChatJoinRequest"), 0);
        late.expire(&state).await?;
        assert_eq!(count(&calls, "declineChatJoinRequest"), 1);
        let cfg = json!({"approval":"manual","botGuard":true});
        let manual = app.context(&chat, &user, &empty, &cfg, "user", 140);
        manual.request(&json!({"user_chat_id":42})).await?;
        let (data, msg) = answer(&app.store.get(KEY, 140)?);
        app.context(&chat, &user, &msg, &cfg, "user", 145)
            .captcha_answer(&data)
            .await?;
        assert_eq!(count(&calls, "approveChatJoinRequest"), 0);
        assert_eq!(count(&calls, "declineChatJoinRequest"), 1);
        Ok(())
    }
    #[tokio::test]
    async fn guard_requires_both_rules_and_the_image_without_resetting_the_clock() -> Result<()> {
        let (app, calls) = mock_app()?;
        let chat = json!({"id":-1001,"title":"Test"});
        let user = json!({"id":42,"first_name":"Имя"});
        let cfg = json!({"botGuard":true,"guardRules":true,"guardCaptcha":true,"guardMode":"images",
            "guardWelcomeLocation":"private","welcomeOn":true,"welcome":"Привет, {name}!","rules":"Текст правил","captchaTime":180,"guardTime":60});
        let empty = json!({});
        let ctx = app.context(&chat, &user, &empty, &cfg, "user", 100);
        ctx.request(&json!({"user_chat_id":42000})).await?;
        let rules = app.store.get(KEY, 100)?;
        assert_eq!(rules["mode"], "rules");
        assert_eq!(rules["thenCaptcha"], true);
        assert_eq!(rules["expires"], 160);
        let (accept, m) = answer(&rules);
        let reply = app.context(&chat, &user, &m, &cfg, "user", 125);
        reply.captcha_answer(&accept).await?;
        reply.captcha_answer(&accept).await?;
        let task = app.store.get(KEY, 125)?;
        assert_eq!(task["expires"], rules["expires"]);
        assert_eq!(task["mode"], "images");
        assert_ne!(task["nonce"], rules["nonce"]);
        assert_eq!(count(&calls, "sendPhoto"), 1);
        assert_eq!(count(&calls, "approveChatJoinRequest"), 0);
        let (choice, photo) = answer(&task);
        app.context(&chat, &user, &photo, &cfg, "user", 130)
            .captcha_answer(&choice)
            .await?;
        assert_eq!(count(&calls, "approveChatJoinRequest"), 1);
        app.context(&chat, &user, &empty, &cfg, "user", 131)
            .joined(&user)
            .await?;
        let rows = calls.borrow();
        let welcomes = rows
            .iter()
            .filter(|(_, body)| body["text"] == "Привет, Имя!")
            .collect::<Vec<_>>();
        assert_eq!(welcomes.len(), 1);
        assert_eq!(welcomes[0].1["chat_id"], 42000);
        Ok(())
    }

    #[tokio::test]
    async fn rejecting_rules_declines_before_the_optional_ban_and_does_not_issue_a_quiz()
    -> Result<()> {
        let (mut app, calls) = mock_app()?;
        let chat = json!({"id":-1001});
        let user = json!({"id":42,"first_name":"Тест"});
        let cfg = json!({"botGuard":true,"guardRules":true,"guardCaptcha":true,"guardMode":"quiz","guardPenalty":"ban","rules":"Текст"});
        app.store.save(-1001, &cfg, 99)?;
        let base = app.api.mock.take().unwrap();
        app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            Ok(if method == "getChatMember" {
                json!({"user":{"id":42},"status":"left"})
            } else {
                v
            })
        }));
        let ctx = app.context(&chat, &user, &Value::Null, &cfg, "user", 100);
        ctx.request(&json!({"user_chat_id":42000})).await?;
        let state = app.store.get(KEY, 100)?;
        let (_, m) = answer(&state);
        let refused = callback(-1001, 42, state["nonce"].as_str().unwrap(), 1);
        app.context(&chat, &user, &m, &cfg, "user", 125)
            .captcha_answer(&refused)
            .await?;
        assert!(app.store.get(KEY, 0)?.is_null());
        let rows = calls.borrow();
        assert!(
            rows.iter()
                .position(|(k, _)| k == "declineChatJoinRequest")
                .unwrap()
                < rows.iter().position(|(k, _)| k == "banChatMember").unwrap()
        );
        assert!(!rows.iter().any(|(k, _)| k == "approveChatJoinRequest"));
        Ok(())
    }
}
