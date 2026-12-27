//! Telegram administrators may have only a subset of privileges. Local roles
//! are explicitly delegated through the bot and checked independently.
use crate::app::{Context, text};
use anyhow::{Result, ensure};
use serde_json::json;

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
        let ban = matches!(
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
        );
        let delete = matches!(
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
        );
        let pin = matches!(
            name,
            "pin" | "npin" | "spin" | "unpin" | "unpinall" | "repin" | "editpin" | "delpin"
        );
        if !ban && !delete && !pin {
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
            live["user"]["id"] == self.actor()
                && matches!(text(&live["status"]), "creator" | "administrator"),
            "Нельзя выполнить действие. Права администратора изменились."
        );
        if live["status"] == "creator" {
            return Ok(());
        }
        ensure!(
            !ban || live["can_restrict_members"] == true,
            "Нельзя ограничивать участников без соответствующего права в Telegram."
        );
        ensure!(
            !delete || live["can_delete_messages"] == true,
            "Нельзя удалять сообщения без соответствующего права в Telegram."
        );
        ensure!(
            !pin || live["can_pin_messages"] == true,
            "Нельзя менять закрепы без соответствующего права в Telegram."
        );
        Ok(())
    }
}
