//! Telegram administrators may have only a subset of privileges. Local roles
//! are explicitly delegated through the bot and checked independently.
use crate::app::{App, Context, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::commands;

#[derive(Default)]
struct Required {
    restrict: bool,
    delete: bool,
    pin: bool,
    grant: bool,
}

impl Required {
    fn for_command(name: &str) -> Self {
        Self {
            restrict: matches!(
                name,
                "mute"
                    | "unmute"
                    | "rmute"
                    | "runmute"
                    | "ban"
                    | "unban"
                    | "kick"
                    | "warn"
                    | "unwarn"
                    | "delban"
                    | "delwarn"
                    | "delkick"
                    | "delmute"
                    | "inactives"
                    | "protection"
            ),
            delete: matches!(
                name,
                "rdel"
                    | "rdelall"
                    | "del"
                    | "silence"
                    | "logdel"
                    | "delpin"
                    | "delban"
                    | "delwarn"
                    | "delkick"
                    | "delmute"
            ),
            pin: matches!(
                name,
                "pin" | "npin" | "spin" | "unpin" | "unpinall" | "repin" | "editpin" | "delpin"
            ),
            grant: false,
        }
    }

    fn anonymous(name: &str) -> Option<Self> {
        let mut rights = Self::for_command(name);
        if matches!(name, "inactives" | "protection" | "silence" | "unpinall") {
            return None;
        }
        rights.grant = matches!(name, "role" | "unrole")
            || commands::role_shortcut(name).is_some_and(|(role, _)| role != "cofounder");
        (rights.restrict || rights.delete || rights.pin || rights.grant).then_some(rights)
    }

    fn default_grants(&self, cfg: &Value) -> bool {
        (!self.restrict || cfg["anonBan"] == true)
            && (!self.delete || cfg["anonDelete"] == true)
            && (!self.pin || cfg["anonPin"] == true)
            && (!self.grant || cfg["anonPromote"] == true)
    }

    fn verify(&self, live: &Value) -> Result<()> {
        if live["status"] == "creator" {
            return Ok(());
        }
        ensure!(
            live["status"] == "administrator",
            "Нельзя выполнить действие. Права администратора изменились."
        );
        ensure!(
            !self.restrict || live["can_restrict_members"] == true,
            "Нельзя ограничивать участников без соответствующего права в Telegram."
        );
        ensure!(
            !self.delete || live["can_delete_messages"] == true,
            "Нельзя удалять сообщения без соответствующего права в Telegram."
        );
        ensure!(
            !self.pin || live["can_pin_messages"] == true,
            "Нельзя менять закрепы без соответствующего права в Telegram."
        );
        ensure!(
            !self.grant || live["can_promote_members"] == true,
            "Нельзя назначать роли без соответствующего права в Telegram."
        );
        Ok(())
    }
}

impl Context<'_> {
    pub(crate) async fn require_authority(&self, name: &str) -> Result<()> {
        ensure!(
            self.allowed(name),
            "Нельзя выполнить эту команду с вашей ролью."
        );
        if self.role != "admin"
            || (self.actor() == self.group() && self.message["sender_chat"]["id"] == self.group())
        {
            return Ok(());
        }
        let needed = Required::for_command(name);
        if !needed.restrict && !needed.delete && !needed.pin {
            return Ok(());
        }
        let live = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":self.group(),"user_id":self.actor()}),
            )
            .await?;
        ensure!(
            live["user"]["id"] == self.actor(),
            "Нельзя выполнить действие. Права администратора изменились."
        );
        needed.verify(&live)
    }
}

pub(crate) fn founder_setting(key: &str) -> bool {
    matches!(
        key.split('.').next().unwrap_or_default(),
        "requireChangeInfo" | "anonBan" | "anonDelete" | "anonPin" | "anonPromote"
    )
}

impl App {
    // The title is only a way to resolve Telegram rights, never the actor for
    // history, receipts, settings or private messages. Do not retain it.
    pub(crate) async fn anonymous_grant(
        &self,
        m: &Value,
        cmd: &Value,
        cfg: &Value,
    ) -> Result<bool> {
        let Some(needed) = Required::anonymous(text(&cmd["name"])) else {
            return Ok(false);
        };
        let group = num(&m["chat"]["id"]);
        if group >= 0
            || m["sender_chat"]["id"] != group
            || m["sender_chat"]["type"] != m["chat"]["type"]
            || !matches!(text(&m["chat"]["type"]), "supergroup" | "group")
            || [
                "forward_origin",
                "forward_date",
                "via_bot",
                "edit_date",
                "guest_bot_caller_user",
                "guest_bot_caller_chat",
                "sender_business_bot",
            ]
            .iter()
            .any(|key| !m[key].is_null())
            || m["is_automatic_forward"] == true
        {
            return Ok(false);
        }
        let signature = text(&m["author_signature"]);
        let fallback = needed.default_grants(cfg);
        if signature.trim().is_empty() {
            return Ok(fallback);
        }
        if signature.trim() != signature
            || signature.chars().count() > 16
            || signature.chars().any(char::is_control)
        {
            return Ok(false);
        }
        let response = self
            .api
            .call(
                "getChatAdministrators",
                json!({"chat_id":group,"return_bots":true}),
            )
            .await?;
        let Some(all) = response.as_array() else {
            return Ok(false);
        };
        if all.is_empty()
            || all.iter().any(|a| {
                num(&a["user"]["id"]) <= 0
                    || !matches!(text(&a["status"]), "creator" | "administrator")
            })
        {
            return Ok(false);
        }
        let mut candidates = all.iter().filter(|a| a["custom_title"] == signature);
        let Some(only) = candidates.next() else {
            return Ok(fallback);
        };
        if candidates.next().is_some() {
            return Ok(fallback);
        }
        if only["is_anonymous"] != true
            || only["user"]["is_bot"] == true
            || needed.verify(only).is_err()
        {
            return Ok(false);
        }
        let id = num(&only["user"]["id"]);
        let member = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        Ok(member["user"]["id"] == id
            && member["is_anonymous"] == true
            && member["user"]["is_bot"] != true
            && member["custom_title"] == signature
            && member["status"] == only["status"]
            && needed.verify(&member).is_ok())
    }
}
