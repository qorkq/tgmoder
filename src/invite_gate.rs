//! Optional posting rule for members arriving via a link. A second Telegram
//! restriction would conflict with captchas and might disable inviting people.
//! Only authoritative chat_member events contribute to the per-join counter.
use crate::app::{App, Context, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

const LIFETIME: i64 = 30 * 86_400;

fn key(group: i64, user: i64) -> String {
    format!("invite-gate:{group}:{user}")
}

fn progress(state: &Value) -> Option<(usize, usize)> {
    let count = state["entrants"].as_array()?.len();
    let goal = state["goal"].as_u64()? as usize;
    ((1..=100).contains(&goal) && count < goal).then_some((count, goal))
}

impl App {
    pub(crate) async fn check_invite_rights(&self, chat: &Value) -> Result<()> {
        ensure!(
            chat["permissions"]["can_invite_users"] == true,
            "Сначала разрешите участникам добавлять людей в настройках группы Telegram."
        );
        let bot = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":chat["id"],"user_id":self.bot["id"]}),
            )
            .await?;
        ensure!(
            bot["user"]["id"] == self.bot["id"]
                && bot["status"] == "administrator"
                && bot["can_delete_messages"] == true,
            "Чтобы включить это правило, дайте боту право удалять сообщения."
        );
        Ok(())
    }
}

impl Context<'_> {
    pub(crate) async fn invite_gate_event(&self, direct: Option<i64>) -> Result<()> {
        if self.config["checkInvite"] != "gate"
            || !self.message["new_chat_member"].is_object()
            || self.user["is_bot"] == true
            || self.actor() <= 0
        {
            return Ok(());
        }
        let (group, user, date) = (self.group(), self.actor(), self.event_time());
        // A service message may have arrived just before the full update.
        // Do not reopen an earlier session after a more recent leave or join.
        let membership = self
            .store
            .get(&format!("membership:{group}:{user}"), self.now)?;
        if membership["kind"] != "join" || num(&membership["date"]).abs_diff(date) > 2 {
            return Ok(());
        }
        if self.message["invite_link"].is_object()
            || self.message["via_chat_folder_invite_link"] == true
        {
            if self.role != "user"
                || !matches!(
                    text(&self.message["new_chat_member"]["status"]),
                    "member" | "restricted"
                )
            {
                return Ok(());
            }
            let identifier = key(group, user);
            let current = self.store.get(&identifier, self.now)?;
            if current["joined"]
                .as_i64()
                .is_some_and(|at| at >= date.saturating_sub(2))
            {
                return Ok(());
            }
            let goal = num(&self.config["inviteCount"]).clamp(1, 100);
            let until = date.saturating_add(LIFETIME);
            if until > self.now {
                self.store.put(
                    &identifier,
                    &json!({"joined":date,"goal":goal,"entrants":[]}),
                    until,
                )?;
            }
            return Ok(());
        }
        let Some(inviter) = direct else {
            return Ok(());
        };
        let identifier = key(group, inviter);
        let before = self.store.get(&identifier, self.now)?;
        let Some((count, goal)) = progress(&before) else {
            return Ok(());
        };
        let joined = num(&before["joined"]);
        if joined > date
            || before["entrants"]
                .as_array()
                .is_some_and(|users| users.iter().any(|id| id == user))
        {
            return Ok(());
        }
        let done = count + 1 == goal;
        let (after, expires) = if done {
            // Keep only the join timestamp long enough to deduplicate updates.
            (json!({"joined":joined}), self.now + 300)
        } else {
            let mut next = before.clone();
            if let Some(users) = next["entrants"].as_array_mut() {
                users.push(json!(user));
            }
            (next, joined.saturating_add(LIFETIME))
        };
        if !self
            .store
            .replace_state(&identifier, &before, &after, expires)?
        {
            return Ok(());
        }
        let en = self.config["lang"] == "en";
        let reply = match (done, en) {
            (true, true) => {
                "You’ve met the invite requirement. You can now post under the usual group rules."
                    .to_string()
            }
            (true, false) => {
                "Условие по приглашениям выполнено. Теперь действуют обычные правила группы."
                    .to_string()
            }
            (false, true) => format!(
                "Invited {}/{goal}. Still needed: {}.",
                count + 1,
                goal - count - 1
            ),
            (false, false) => format!(
                "Приглашено {}/{goal}. Осталось добавить ещё {}.",
                count + 1,
                goal - count - 1
            ),
        };
        let _ = self
            .api
            .send(
                group,
                json!({"text":reply,"ephemeral_message_parameters":{"receiver_user_id":inviter}}),
            )
            .await;
        Ok(())
    }

    pub(crate) fn invite_instruction(&self) -> Result<Option<String>> {
        let state = self.store.get(&key(self.group(), self.actor()), self.now)?;
        Ok(progress(&state).map(|(count,goal)| if self.config["lang"]=="en" {
            format!("Invited {count}/{goal}\nBefore posting, use Add Members in the group profile. Add only people who want to join. Invite link visits do not count.")
        } else {
            format!("Приглашено {count}/{goal}\nЧтобы писать здесь, откройте профиль группы и выберите «Добавить участников». Добавляйте только тех, кто хочет вступить. Переходы по ссылке не учитываются.")
        }))
    }

    pub(crate) async fn invite_pending(&self) -> Result<bool> {
        let (group, uid) = (self.group(), self.actor());
        let identifier = key(group, uid);
        let state = self.store.get(&identifier, self.now)?;
        if progress(&state).is_none()
            || !self
                .store
                .get(&format!("captcha:{group}:{uid}"), self.now)?
                .is_null()
        {
            return Ok(false);
        }
        // Group defaults or personal permissions can change after activation.
        // If a member cannot invite anyone, never delete posts for this rule.
        let (Ok(chat), Ok(member)) = tokio::join!(
            self.api.call("getChat", json!({"chat_id":group})),
            self.api
                .call("getChatMember", json!({"chat_id":group,"user_id":uid}))
        ) else {
            return Ok(false);
        };
        let allowed = chat["id"] == group
            && chat["permissions"]["can_invite_users"] == true
            && member["user"]["id"] == uid
            && (member["status"] == "member"
                || (member["status"] == "restricted"
                    && member["is_member"] == true
                    && member["can_invite_users"] == true));
        Ok(allowed && self.store.get(&identifier, self.now)? == state)
    }
}
