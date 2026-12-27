//! Reaction-only restrictions preserve the member's current permissions.
//! A scheduled restoration never overrides a subsequent staff decision.
use crate::{
    api::Api,
    app::{App, Context, num, present, text},
    moderation::{escape, mention, timestamp},
    permissions::normalized,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::storage::Store;

fn key(chat: i64, id: i64) -> String {
    format!("react:{chat}:{id}")
}

async fn apply(api: &Api, group: i64, id: i64, permissions: &Value, until: i64) -> Result<()> {
    api.call(
        "restrictChatMember",
        json!({"chat_id":group,"user_id":id,"permissions":permissions,
        "until_date":until,"use_independent_chat_permissions":true}),
    )
    .await?;
    Ok(())
}

async fn restore(api: &Api, store: &Store, state: &Value, now: i64) -> Result<bool> {
    let group = num(&state["group"]);
    let id = num(&state["id"]);
    let until = num(&state["until"]);
    if group >= 0 || id <= 0 || (until > 0 && until < now + 35) {
        return Ok(false);
    }
    let live = api
        .call("getChatMember", json!({"chat_id":group,"user_id":id}))
        .await?;
    if live["user"]["id"] != id
        || live["status"] != "restricted"
        || !present(&live)
        || live["until_date"] != until
        || normalized(&live) != state["applied"]
        || store.get(&key(group, id), 0)? != *state
    {
        return Ok(false);
    }
    let original = if state["initiallyRestricted"] == true {
        state["before"].clone()
    } else {
        // Telegram restores the group's default permissions when all flags
        // are true. Restricted members instead receive their original flags.
        crate::app::permissions(true)
    };
    let original_until = if state["initiallyRestricted"] == true {
        until
    } else {
        0
    };
    apply(api, group, id, &original, original_until).await?;
    Ok(true)
}

impl Context<'_> {
    async fn block_reactions(&self, id: i64, seconds: i64) -> Result<i64> {
        let group = self.group();
        ensure!(
            seconds == 0 || (30..=31_536_000).contains(&seconds),
            "Укажите срок от 30 секунд до 365 дней."
        );
        let member = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        ensure!(
            present(&member)
                && member["user"]["id"] == id
                && matches!(text(&member["status"]), "restricted" | "member"),
            "Нельзя ограничить этого участника."
        );
        let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
        ensure!(
            chat["id"] == group && chat["type"] == "supergroup" && chat["permissions"].is_object(),
            "Укажите супергруппу с доступными разрешениями."
        );
        let defaults = normalized(&chat["permissions"]);
        ensure!(
            defaults["can_react_to_messages"] == true,
            "Нельзя запретить реакции повторно. В группе они уже отключены."
        );
        let restricted = member["status"] == "restricted";
        let before = if restricted {
            normalized(&member)
        } else {
            defaults
        };
        ensure!(
            before["can_react_to_messages"] == true,
            "Участник уже не может оставлять реакции."
        );
        let now = chrono::Utc::now().timestamp();
        let ends = if seconds == 0 {
            0
        } else {
            now + seconds.max(35)
        };
        let until = if restricted {
            num(&member["until_date"])
        } else {
            ends
        };
        ensure!(
            until == 0 || (ends != 0 && ends <= until),
            "Нельзя продлить остальные ограничения. Укажите срок короче текущего ограничения."
        );
        let mut applied = before.clone();
        applied["can_react_to_messages"] = json!(false);
        let state = json!({"group":group,"id":id,"before":before,"applied":applied,"until":until,
            "initiallyRestricted":restricted,"expires":ends,"version":format!("{:032x}",rand::random::<u128>())});
        apply(self.api, group, id, &applied, until).await?;
        // If another restriction lasts longer than this one we need a local
        // timer. For unrestricted members Telegram already owns the timer.
        self.store.put(&key(group, id), &state, ends)?;
        Ok(ends)
    }

    pub(crate) async fn newcomer_reactions(&self) -> Result<()> {
        let seconds = num(&self.config["reactionDelay"]);
        if self.role == "user" && seconds >= 30 && self.user["is_bot"] != true {
            let local = self.store.member(self.group(), self.actor())?;
            if matches!(text(&local["role"]), "" | "user")
                || (local["role"] == "free"
                    && !crate::member_cards::exemptions::skips_checks(
                        self.store,
                        self.group(),
                        self.actor(),
                    )?)
            {
                self.block_reactions(self.actor(), seconds).await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn reaction_command(&self, person: &Value, cmd: &Value) -> Result<()> {
        let id = num(&person["id"]);
        let group = self.group();
        let name = text(&cmd["name"]);
        let mut line = mention(person);
        match name {
            "rdel" => {
                let mid = num(&self.message["reply_to_message"]["message_id"]);
                ensure!(
                    mid > 0 && !text(&cmd["target"]).is_empty(),
                    "Укажите автора реакции и ответьте командой /rdel на сообщение с реакцией."
                );
                self.api
                    .call(
                        "deleteMessageReaction",
                        json!({"chat_id":group,"message_id":mid,"user_id":id}),
                    )
                    .await?;
                line = format!("🗑 Реакция пользователя {line} удалена.");
            }
            "rdelall" => {
                self.api
                    .call(
                        "deleteAllMessageReactions",
                        json!({"chat_id":group,"user_id":id}),
                    )
                    .await?;
                line = format!("🗑 Последние реакции пользователя {line} удалены.");
            }
            "rmute" => {
                let seconds = num(&cmd["seconds"]);
                let until = match self.newcomer_reaction(id, Some(seconds)).await? {
                    Some(t) => t,
                    None => self.block_reactions(id, seconds).await?,
                };
                line.push_str(" больше не может оставлять реакции.");
                if until > 0 {
                    line.push_str(&format!(
                        "\n• <b>До:</b> {}",
                        timestamp(until, num(&self.config["timezone"]))
                    ));
                }
                let reason = text(&cmd["reason"]).chars().take(500).collect::<String>();
                if !reason.is_empty() {
                    line.push_str(&format!("\n• <b>Причина:</b> {}", escape(&reason)));
                }
            }
            "runmute" => {
                if self.newcomer_reaction(id, None).await?.is_none() {
                    let k = key(group, id);
                    let state = self.store.get(&k, self.now)?;
                    ensure!(
                        state.is_object()
                            && restore(self.api, self.store, &state, self.now).await?,
                        "Нельзя снять запрет отдельно. Проверьте текущие разрешения участника."
                    );
                    self.store.remove_state(&k, &state)?;
                }
                line.push_str(" снова может оставлять реакции.");
            }
            _ => anyhow::bail!("Неизвестная команда."),
        }
        self.log(&format!(
            "/{name} · модератор {} · участник {id}",
            self.actor()
        ))
        .await;
        self.send(&line, json!({"parse_mode":"HTML"})).await?;
        Ok(())
    }
}

impl App {
    pub(crate) async fn sweep_reactions(&self, now: i64) -> Result<()> {
        for (k, state) in self.store.due("react:", now)?.into_iter().take(12) {
            // The API lifts an isolated timed restriction automatically.
            if state["initiallyRestricted"] == true
                && let Err(e) = restore(&self.api, &self.store, &state, now).await
            {
                eprintln!("Не удалось вернуть право на реакции: {e}");
                if now - num(&state["expires"]) < 3600 {
                    self.store.replace_state(&k, &state, &state, now + 30)?;
                    continue;
                }
            }
            self.store.remove_state(&k, &state)?;
        }
        Ok(())
    }
}
