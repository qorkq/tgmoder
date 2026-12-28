//! Moderation results, including the exact warning or restriction a moderator
//! can undo. Telegram message text is display-only, never an authorization source.
use crate::app::{Context, num, permissions, present, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

pub fn escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn name(person: &Value) -> String {
    let username = text(&person["username"]);
    if !username.is_empty() {
        return format!("@{username}");
    }
    let full = format!(
        "{} {}",
        text(&person["first_name"]),
        text(&person["last_name"])
    );
    [full.trim(), text(&person["name"]), "Участник"]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn mention(person: &Value) -> String {
    let id = num(&person["id"]);
    format!(
        r#"<a href="tg://user?id={id}">{}</a> [<code>{id}</code>]"#,
        escape(&name(person))
    )
}

pub fn timestamp(at: i64, zone: impl Into<tgmoderator::zone::Zone>) -> String {
    let Some(t) = chrono::DateTime::from_timestamp(zone.into().local(at), 0) else {
        return String::new();
    };
    format!(
        r#"<tg-time unix="{at}" format="dt">{}</tg-time>"#,
        t.format("%d.%m.%Y, %H:%M")
    )
}

pub(crate) fn action_label(action: &str) -> &'static str {
    match action {
        "mute" => "🔇 Мут",
        "unmute" => "🔊 Мут снят",
        "ban" => "⛔️ Бан",
        "unban" => "✅ Бан снят",
        "kick" => "🚪 Исключение из группы",
        _ => "",
    }
}

pub(crate) fn receipt_title(action: &str, who: &str, count: i64, limit: i64) -> String {
    if action == "warn" {
        format!("⚠️ <b>Предупреждение {count}/{limit}</b>\n{who}")
    } else {
        format!("<b>{}</b>\n{who}", action_label(action))
    }
}

/// None for one-off actions. A zero deadline is an open-ended restriction.
pub(crate) fn notice_details(
    body: &mut String,
    until: Option<i64>,
    zone: impl Into<tgmoderator::zone::Zone>,
    reason: &str,
) {
    match until {
        Some(t) if t > 0 => body.push_str(&format!("\n<b>До</b>  {}", timestamp(t, zone))),
        Some(_) => body.push_str("\n<b>Срок</b>  Бессрочно"),
        None => {}
    }
    if !reason.is_empty() {
        body.push_str(&format!("\n<b>Причина</b>  {}", escape(reason)));
    }
}

pub fn restriction_key(group: i64, uid: i64) -> String {
    format!("sanction:{group}:{uid}")
}

pub(crate) const BASIC_TIMED_BAN: &str =
    "Бан на срок доступен только в супергруппе. Для разового исключения используйте /kick.";
pub(crate) const BASIC_MUTE: &str = "Мут доступен только в супергруппах.";
pub(crate) const BASIC_UNBAN: &str =
    "Снять бан через бота можно только в супергруппе. Пригласите участника в группу заново.";

pub(crate) fn check_group_action(kind: &str, action: &str, seconds: i64) -> Result<()> {
    ensure!(
        matches!(kind, "group" | "supergroup"),
        "Не удалось определить тип группы."
    );
    if kind == "group" {
        match action {
            "ban" if seconds > 0 => bail!(BASIC_TIMED_BAN),
            "mute" | "unmute" => bail!(BASIC_MUTE),
            "unban" => bail!(BASIC_UNBAN),
            _ => {}
        }
    }
    Ok(())
}

enum Condition<'a> {
    Any,
    Undo(&'a Value),
    Captcha(&'a Value),
    SharedList,
    DeclinedRequest(&'a Value),
}

pub struct Notice {
    pub body: String,
    /// Part of the command failed. Do not hide this from the moderator.
    pub incomplete: bool,
    pub target: i64,
    pub state: Value,
}

impl Context<'_> {
    async fn sanction(
        &self,
        id: i64,
        action: &str,
        seconds: i64,
        live: &Value,
        reason: &str,
        absolute_deadline: Option<i64>,
    ) -> Result<Value> {
        ensure!(
            seconds == 0 || (30..=31_536_000).contains(&seconds),
            "Укажите срок от 30 секунд до 365 дней."
        );
        // Deferred jobs and private callbacks sometimes only carry the group ID.
        // Resolve its type before calculating the deadline. The Bot API ignores
        // until_date in basic groups and unbanChatMember rejects them outright.
        let fetched;
        let chat = if self.chat["type"].is_string() {
            self.chat
        } else {
            fetched = self
                .api
                .call("getChat", json!({"chat_id":self.group()}))
                .await?;
            ensure!(
                fetched["id"] == self.group(),
                "Не удалось определить тип группы."
            );
            &fetched
        };
        check_group_action(
            text(&chat["type"]),
            action,
            absolute_deadline.unwrap_or(seconds),
        )?;
        let mut body = json!({"chat_id":self.group(),"user_id":id});
        // Telegram converts a remaining period below 30s to a permanent ban.
        let until = if let Some(deadline) = absolute_deadline {
            // The caller has just verified the list and the remaining time.
            // Recomputing a relative ban here would extend the editor's limit.
            deadline
        } else if seconds > 0 && matches!(action, "mute" | "ban") {
            chrono::Utc::now().timestamp() + seconds.max(35)
        } else {
            0
        };
        let key = restriction_key(self.group(), id);
        let current = self.store.get(&key, 0)?;
        let mut state = json!({"action":action,"until":until,"group":self.group(),"id":id,"stamp":format!("{:032x}",rand::random::<u128>())});
        match action {
            "mute" => {
                // A temporary captcha lock is never a user preference. This
                // also covers a moderator muting a user during the challenge.
                let pending = self
                    .store
                    .get(&format!("captcha:{}:{id}", self.group()), 0)?;
                let prior = if crate::admission::owns_challenge(live, &pending, self.group(), id) {
                    &Value::Null
                } else {
                    live
                };
                let plan = crate::mute::plan(prior, &current, until);
                state["previous"] = plan["previous"].clone();
                state["telegramUntil"] = plan["telegramUntil"].clone();
                body["permissions"] = permissions(false);
                body["use_independent_chat_permissions"] = json!(true);
                body["until_date"] = plan["telegramUntil"].clone();
                self.api.call("restrictChatMember", body).await?;
            }
            "unmute" => {
                crate::mute::release(
                    self.api,
                    self.store,
                    self.group(),
                    id,
                    live,
                    &current,
                    chrono::Utc::now().timestamp(),
                )
                .await?
            }
            "ban" => {
                body["until_date"] = json!(until);
                self.api.call("banChatMember", body).await?;
            }
            "kick" if chat["type"] == "group" => {
                // In a basic group the ordinary removal method is banChatMember.
                // There is no separate unban phase, expiry or undo ticket.
                self.api.call("banChatMember", body).await?;
            }
            "kick" | "unban" => {
                // only_if_banned=false removes a present member in one call
                // without leaving a permanent ban if a second request fails.
                body["only_if_banned"] = json!(action == "unban");
                self.api.call("unbanChatMember", body).await?;
            }
            _ => bail!("Неизвестный тип наказания."),
        };
        if matches!(action, "mute" | "ban") {
            state["issued"] = json!(self.now);
            state["moderator"] = json!(self.actor());
            state["reason"] = json!(reason);
            self.store.put(&key, &state, until)?;
        } else if (action == "unmute" && current["action"] == "mute")
            || (action == "unban" && current["action"] == "ban")
            || action == "kick"
        {
            self.store.remove_state(&key, &current)?;
        }
        Ok(state)
    }

    pub async fn punish(
        &self,
        id: i64,
        action: &str,
        seconds: i64,
        reason: &str,
    ) -> Result<Notice> {
        self.punish_checked(id, action, seconds, reason, None).await
    }

    pub(crate) async fn punish_checked(
        &self,
        id: i64,
        action: &str,
        seconds: i64,
        reason: &str,
        expected: Option<&Value>,
    ) -> Result<Notice> {
        let condition = expected.map_or(Condition::Any, Condition::Undo);
        self.apply_punishment(id, action, seconds, reason, condition)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Права участника уже изменились."))
    }

    pub(crate) async fn punish_challenge(
        &self,
        state: &Value,
        action: &str,
        seconds: i64,
    ) -> Result<bool> {
        Ok(self
            .apply_punishment(
                self.actor(),
                action,
                seconds,
                "Не пройдена капча",
                Condition::Captcha(state),
            )
            .await?
            .is_some())
    }

    pub(crate) async fn ban_declined_applicant(&self, challenge: &Value) -> Result<bool> {
        Ok(self
            .apply_punishment(
                self.actor(),
                "ban",
                0,
                "Не пройдена проверка перед вступлением",
                Condition::DeclinedRequest(challenge),
            )
            .await?
            .is_some())
    }

    pub(crate) async fn enforce_shared_entry(&self) -> Result<bool> {
        Ok(self
            .apply_punishment(
                self.actor(),
                "ban",
                0,
                "Общий чёрный список",
                Condition::SharedList,
            )
            .await?
            .is_some())
    }

    async fn apply_punishment(
        &self,
        id: i64,
        action: &str,
        seconds: i64,
        reason: &str,
        condition: Condition<'_>,
    ) -> Result<Option<Notice>> {
        let chat = self.group();
        ensure!(id > 0 && self.bot["id"] != id, "Недопустимый получатель.");
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":id}))
            .await?;
        // The member lookup may outlive the entry. Read its current deadline
        // after Telegram responds and never turn a short ban into a permanent
        // one. Basic groups do not support timed bans.
        let (action, deadline) = if let Condition::SharedList = condition {
            let now = chrono::Utc::now().timestamp().max(self.now);
            let Some(end) = self.store.shared_block_deadline(chat, id, now)? else {
                return Ok(None);
            };
            ensure!(present(&live), "Пользователь не состоит в группе.");
            if end == 0
                || (self.chat["type"] == "supergroup" && (60..=31_536_000).contains(&(end - now)))
            {
                ("ban", Some(end))
            } else {
                ("kick", None)
            }
        } else {
            (action, None)
        };
        if let Condition::Undo(ticket) = condition {
            ensure!(
                self.store.get(&restriction_key(chat, id), self.now)? == *ticket
                    && crate::mute::matches_live(&live, ticket)
                    && matches!(
                        (action, text(&ticket["action"])),
                        ("unban", "ban") | ("unmute", "mute")
                    ),
                "Кнопка устарела. Ограничение уже изменилось."
            );
        }
        if let Condition::DeclinedRequest(ticket) = condition {
            // Declining the query and banning the applicant are two separate
            // calls. A manual admission, new challenge or existing Telegram
            // sanction in that gap always supersedes the optional ban.
            let cfg = self.store.config(chat)?;
            if ticket["guard"] != true
                || ticket["request"] != true
                || ticket["guardPenalty"] != "ban"
                || ticket["manual"] == true
                || live["status"] != "left"
                || live["user"]["is_bot"] == true
                || cfg["botGuard"] != true
                || cfg["guardPenalty"] != "ban"
                || cfg["approval"] == "manual"
                || self.store.get(&format!("captcha:{chat}:{id}"), 0)? != *ticket
                || self.store.get(&restriction_key(chat, id), self.now)?["action"] == "ban"
                || !self.store.roles(chat, id)?.is_empty()
                || self
                    .store
                    .named_grants(chat, id, self.now)?
                    .as_object()
                    .is_some_and(|roles| !roles.is_empty())
            {
                return Ok(None);
            }
        }
        let local = self.store.member(chat, id)?;
        if let Condition::Captcha(state) = condition
            && (!crate::admission::owns_challenge(&live, state, chat, id)
                || self.store.get(&format!("captcha:{chat}:{id}"), 0)? != *state
                || !matches!(text(&local["role"]), "" | "user" | "free"))
        {
            return Ok(None);
        }
        ensure!(
            live["user"]["id"] == id
                && !matches!(text(&live["status"]), "creator" | "administrator")
                && matches!(text(&local["role"]), "" | "user" | "free"),
            "Нельзя применить действие к сотруднику группы."
        );
        if matches!(action, "kick" | "mute" | "warn") {
            ensure!(present(&live), "Пользователь не состоит в группе.");
        }
        if local.is_null() && present(&live) {
            self.store.observe(chat, &live["user"], self.now, "seen")?;
        }
        let reason = reason.trim().chars().take(700).collect::<String>();
        let who = mention(&live["user"]);
        let zone = self.config;
        let mut state;
        let mut summary = String::new();
        let mut incomplete = false;
        let mut until = 0;
        let mut body = if matches!(action, "warn" | "unwarn") {
            let limit = num(&self.config["warnLimit"]).max(1);
            let mut answer;
            if action == "warn" {
                until = if seconds > 0 { self.now + seconds } else { 0 };
                let (seq, n) =
                    self.store
                        .add_warning(chat, id, self.actor(), self.now, until, &reason)?;
                state = json!({"action":"warn","seq":seq});
                answer = receipt_title("warn", &who, n, limit);
                summary = format!("Предупреждение {n}/{limit}");
                let escalation = text(&self.config["warnAction"]);
                if n >= limit && matches!(escalation, "mute" | "ban" | "kick") {
                    match self
                        .sanction(
                            id,
                            escalation,
                            num(&self.config["warnDuration"]),
                            &live,
                            &format!("Лимит предупреждений ({n}/{limit})"),
                            None,
                        )
                        .await
                    {
                        Ok(applied) => {
                            self.store.reset_warnings(chat, id, limit)?;
                            state = applied;
                            until = num(&state["until"]);
                            answer.push_str(&format!(
                                "\n\nЛимит достигнут. <b>{}</b>",
                                action_label(escalation)
                            ));
                            summary.push_str(&format!(" · {}", action_label(escalation)));
                        }
                        Err(e) => {
                            incomplete = true;
                            eprintln!("Не удалось применить наказание за предупреждения: {e}");
                            if matches!(e.to_string().as_str(), BASIC_TIMED_BAN | BASIC_MUTE) {
                                answer.push_str(&format!("\n⚠️ {e} Предупреждения сохранены."));
                            } else {
                                answer.push_str(
                                    "\n⚠️ Не удалось применить наказание. Предупреждения сохранены.",
                                );
                            }
                            summary.push_str(" · наказание не применено");
                        }
                    }
                }
            } else {
                self.store.remove_latest_warning(chat, id)?;
                let n = num(&self.store.member(chat, id)?["warns"]);
                answer = warning_summary(&who, n, limit);
                state = json!({"action":"warns"});
                summary = format!("Предупреждений осталось {n}/{limit}");
            }
            answer
        } else {
            let applied = self
                .sanction(id, action, seconds, &live, &reason, deadline)
                .await?;
            until = num(&applied["until"]);
            state = applied;
            summary.push_str(action_label(action));
            receipt_title(action, &who, 0, 0)
        };
        let timed = matches!(text(&state["action"]), "mute" | "ban" | "warn");
        notice_details(&mut body, timed.then_some(until), zone, &reason);
        if until > 0 {
            summary.push_str(&format!(
                " · до {}",
                chrono::DateTime::from_timestamp(until, 0)
                    .unwrap()
                    .format("%d.%m.%Y %H:%M UTC")
            ));
        }
        if !reason.is_empty() {
            summary.push_str(&format!("\nПричина — {reason}"));
        }
        let source = if self.actor() == id {
            "Автомодерация".to_string()
        } else if self.actor() < 0 && self.user["type"] == "channel" {
            format!(
                "От имени канала {} [{}]",
                text(&self.user["title"]),
                self.actor()
            )
        } else {
            format!("Модератор {}", self.actor())
        };
        // An active captcha log already records both the outcome and the
        // sanction. Keep separate automatic events when that log is off.
        if !matches!(condition,Condition::Captcha(entry) if self.merges_captcha(entry)) {
            self.event(
                if self.actor() == id {
                    crate::audit::Event::Automatic
                } else {
                    crate::audit::Event::Manual
                },
                &format!("{source}\n{} [{id}] · {summary}", name(&live["user"])),
            )
            .await;
        }
        Ok(Some(Notice {
            body,
            incomplete,
            target: id,
            state,
        }))
    }
}

pub fn warning_summary(who: &str, n: i64, limit: i64) -> String {
    if n == 0 {
        return format!("{who}\nАктивных предупреждений нет.");
    }
    let word = match (n % 100, n % 10) {
        (11..=14, _) => "предупреждений",
        (_, 1) => "предупреждение",
        (_, 2..=4) => "предупреждения",
        _ => "предупреждений",
    };
    format!("{who}\n<b>{n}</b> {word} из {limit}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn russian_warning_counts_and_time_fallback() {
        for (n, word) in [
            (0, "Активных предупреждений нет."),
            (1, "предупреждение "),
            (2, "предупреждения "),
            (5, "предупреждений "),
            (11, "предупреждений "),
            (22, "предупреждения "),
        ] {
            assert!(warning_summary("@demo", n, 30).contains(word));
        }
        assert_eq!(
            timestamp(3600, 3),
            r#"<tg-time unix="3600" format="dt">01.01.1970, 04:00</tg-time>"#
        );
        assert!(mention(&json!({"id":8,"first_name":"<&>"})).contains("&lt;&amp;&gt;"));
    }
}
