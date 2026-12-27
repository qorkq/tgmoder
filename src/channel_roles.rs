//! Telegram identifies a sender channel, not the human who posted through it.
//! These grants use a separate namespace and a small set of group-only actions.
//! They cannot open private reports, delegate rights or change group settings.
use crate::{
    app::{App, Context, num, text},
    audit::Event,
    moderation::{escape, timestamp},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use tgmoderator::commands;

const ROLES: [&str; 4] = ["moderator", "muter", "cleaner", "helper"];
const STALE: &str = "Кнопка устарела. Снова ответьте командой на сообщение канала.";
const DENIED: &str = "Нельзя изменить роль канала без соответствующих прав в группе.";
const ROLE_ERROR: &str = "Каналу доступны только /mod, /muter, /cleaner и /helper. Для снятия роли используйте /unmod, /unmuter, /uncleaner или /unhelper.";

fn storage(group: i64, channel: i64, role: &str) -> String {
    format!("channel-role:{group}:{channel}:{role}")
}

fn label(role: &str) -> &'static str {
    match role {
        "moderator" => "Модератор",
        "muter" => "Ограничитель",
        "cleaner" => "Очиститель",
        _ => "Помощник",
    }
}

fn description(role: &str) -> &'static str {
    match role {
        "moderator" => "Бан, исключение, мут, предупреждения и управление реакциями.",
        "muter" => "Мут, снятие мута и ограничение реакций.",
        "cleaner" => "Удаление сообщений и реакций.",
        _ => "Канал появится в списке команды. Прав на наказания эта роль не даёт.",
    }
}

fn can_use(role: &str, command: &str) -> bool {
    matches!(
        command,
        "ban"
            | "unban"
            | "kick"
            | "mute"
            | "unmute"
            | "warn"
            | "unwarn"
            | "rmute"
            | "runmute"
            | "rdel"
            | "rdelall"
            | "del"
    ) && commands::allowed(&json!({"name":command,"role":role})) == true
}

pub(crate) fn sender(m: &Value, group: i64) -> Option<i64> {
    let s = &m["sender_chat"];
    let id = s["id"].as_i64()?;
    (group < 0
        && id < 0
        && id != group
        && s["type"] == "channel"
        && m["is_automatic_forward"] != true
        && m["guest_bot_caller_chat"].is_null()
        && m["guest_bot_caller_user"].is_null()
        && m["chat"]["id"].as_i64().is_none_or(|v| v == group))
    .then_some(id)
}

impl Context<'_> {
    async fn channel_authority(&self, role: &str, grant: bool) -> Result<()> {
        ensure!(
            self.actor() > 0 && self.message["sender_chat"].is_null() && ROLES.contains(&role),
            "{DENIED}"
        );
        let m = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":self.group(),"user_id":self.actor()}),
            )
            .await?;
        ensure!(m["user"]["id"] == self.actor(), "{DENIED}");
        if m["status"] == "creator"
            || (crate::app::present(&m)
                && self.store.member(self.group(), self.actor())?["role"] == "cofounder")
        {
            return Ok(());
        }
        let needed = match role {
            "moderator" => m["can_restrict_members"] == true && m["can_delete_messages"] == true,
            "muter" => m["can_restrict_members"] == true,
            "cleaner" => m["can_delete_messages"] == true,
            _ => true,
        };
        ensure!(
            m["status"] == "administrator" && (!grant || needed),
            "{DENIED}"
        );
        Ok(())
    }

    pub(crate) async fn channel_grant(&self, cmd: &Value) -> Result<bool> {
        let name = text(&cmd["name"]);
        let pair = commands::role_shortcut(name);
        if pair.is_none() && !matches!(name, "role" | "unrole") {
            return Ok(false);
        }
        let reply = &self.message["reply_to_message"];
        let group = self.group();
        let raw = text(&cmd["args"]).trim();
        let revoke_id = if pair.is_some_and(|(_, revoke)| revoke) && reply.is_null() {
            raw.parse::<i64>().ok().filter(|n| *n < 0 && *n != group)
        } else {
            None
        };
        let Some(channel) = sender(reply, group).or(revoke_id) else {
            if reply["sender_chat"].is_object() {
                self.send(
                    "Ответьте на сообщение, отправленное напрямую от имени канала.",
                    json!({}),
                )
                .await?;
                return Ok(true);
            }
            return Ok(false);
        };
        ensure!(
            matches!(text(&self.chat["type"]), "supergroup" | "group")
                && self.message["forward_origin"].is_null()
                && self.message["forward_date"].is_null()
                && self.message["via_bot"].is_null()
                && self.message["text"].is_string(),
            "{DENIED}"
        );
        let Some((role, remove)) = pair.filter(|(role, _)| ROLES.contains(role)) else {
            self.send(ROLE_ERROR, json!({})).await?;
            return Ok(true);
        };
        self.channel_authority(role, !remove).await?;
        let key = storage(group, channel, role);
        let before = self.store.get(&key, self.now)?;
        if remove {
            if !raw.is_empty() && revoke_id.is_none() {
                self.send("Для снятия роли ответьте на сообщение канала без дополнительных параметров или укажите ID канала.",json!({})).await?;
                return Ok(true);
            }
            if before.is_null() || !self.store.remove_state(&key, &before)? {
                self.send("У канала нет этой роли.", json!({})).await?;
            } else {
                self.event(
                    Event::Permissions,
                    &format!(
                        "Снята роль «{}» у канала {channel}. Администратор {}",
                        label(role),
                        self.actor()
                    ),
                )
                .await;
                self.send(
                    &format!(
                        "➰ Снята роль «{}» у канала <b>{}</b> [<code>{channel}</code>].",
                        label(role),
                        escape(text(&before["title"]))
                    ),
                    json!({"parse_mode":"HTML"}),
                )
                .await?;
            }
            return Ok(true);
        }
        let (seconds, note) = if raw.is_empty() || raw == "0" {
            (0, "")
        } else if let Some((seconds, note)) = commands::duration(raw).filter(|(s, _)| *s > 0) {
            (seconds, note)
        } else {
            self.send("Укажите срок от 30 секунд до 365 дней, например /mod 2ч. Для бессрочной роли укажите 0.",json!({})).await?;
            return Ok(true);
        };
        if !before.is_null() && raw.is_empty() {
            self.send(
                "У канала уже есть эта роль. Чтобы изменить срок, укажите его явно.",
                json!({}),
            )
            .await?;
            return Ok(true);
        }
        let title = text(&reply["sender_chat"]["title"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let title = if title.is_empty() {
            channel.to_string()
        } else {
            title.chars().take(128).collect()
        };
        let duration = if seconds == 0 {
            "без срока".into()
        } else {
            format!(
                "до {}",
                timestamp(self.now + i64::from(seconds), num(&self.config["timezone"]))
            )
        };
        let token = format!("{:024x}", rand::random::<u128>() >> 32);
        let note = note.chars().take(300).collect::<String>();
        let why = if note.is_empty() {
            String::new()
        } else {
            format!("\n<b>Причина:</b> {}", escape(&note))
        };
        let body = format!(
            "📢 <b>Роль для канала</b>\n\n{} [<code>{channel}</code>]\n<b>Роль:</b> {} · {duration}{why}\n{}\n\nTelegram передаёт боту имя канала. Роль смогут использовать все, кто может писать от его имени. Подтвердите назначение в течение двух минут.",
            escape(&title),
            label(role),
            description(role)
        );
        let sent=self.send(&body,json!({"parse_mode":"HTML","reply_parameters":{"message_id":reply["message_id"]},"reply_markup":{"inline_keyboard":[[
            {"text":"Отмена","callback_data":format!("chrole:{token}:no")},
            {"text":"✔️ Назначить","callback_data":format!("chrole:{token}:yes")}
        ]]}})).await?;
        ensure!(
            sent["chat"]["id"] == group && num(&sent["message_id"]) > 0,
            "{STALE}"
        );
        let until = if seconds > 0 {
            self.now + i64::from(seconds)
        } else {
            0
        };
        self.store.put(&format!("chrole:{token}"),&json!({"actor":self.actor(),"group":group,"message":sent["message_id"],
                "id":channel,"title":title,"role":role,"until":until,"previous":before["revision"],"command":name}),self.now+120)?;
        Ok(true)
    }
}

impl App {
    pub(crate) async fn confirm_channel_role(&self, q: &Value, now: i64) -> Result<String> {
        let m = &q["message"];
        let group = num(&m["chat"]["id"]);
        let uid = num(&q["from"]["id"]);
        let Some((token, op)) = text(&q["data"])
            .strip_prefix("chrole:")
            .and_then(|v| v.split_once(':'))
        else {
            bail!("{STALE}")
        };
        ensure!(
            group < 0
                && uid > 0
                && token.len() == 24
                && token.bytes().all(|c| c.is_ascii_hexdigit())
                && matches!(op, "yes" | "no"),
            "{STALE}"
        );
        let temp = format!("chrole:{token}");
        let draft = self.store.get(&temp, now)?;
        let channel = num(&draft["id"]);
        ensure!(
            draft["group"] == group
                && draft["actor"] == uid
                && draft["message"] == m["message_id"]
                && channel < 0
                && channel != group
                && num(&draft["message"]) > 0,
            "{STALE}"
        );
        if op == "no" {
            ensure!(self.store.consume_preview(&temp, &draft, now)?, "{STALE}");
            self.edit(m, json!({"text":"Назначение отменено."})).await?;
            return Ok(String::new());
        }
        let cfg = self.config(group)?;
        let role = text(&draft["role"]);
        let ctx = self.context(&m["chat"], &q["from"], m, &cfg, "admin", now);
        ctx.channel_authority(role, true).await?;
        ensure!(
            self.store
                .get(&crate::moderation::restriction_key(group, channel), now)?
                .is_null()
                && self
                    .store
                    .get(&format!("sender-lock:{group}:{channel}"), now)?
                    .is_null(),
            "Нельзя назначить роль каналу с действующим ограничением."
        );
        let key = storage(group, channel, role);
        let until = num(&draft["until"]);
        ensure!(
            (until == 0 || until > now)
                && self.store.get(&key, now)?["revision"] == draft["previous"]
                && self.store.consume_preview(&temp, &draft, now)?,
            "{STALE}"
        );
        self.store.put(&key,&json!({"channel":true,"id":channel,"role":role,"title":draft["title"],"revision":token,"expires":until}),until)?;
        ctx.event(
            Event::Permissions,
            &format!(
                "Каналу {channel} назначена роль «{}». Администратор {uid}",
                label(role)
            ),
        )
        .await;
        let duration = if until == 0 {
            "без срока".into()
        } else {
            format!("до {}", timestamp(until, num(&cfg["timezone"])))
        };
        self.edit(m,json!({"text":format!("➰ <b>Назначена роль «{}»</b>\n\n📢 {} [<code>{channel}</code>]\n⏱ {duration}",label(role),escape(text(&draft["title"]))),"parse_mode":"HTML"})).await?;
        Ok(String::new())
    }

    pub(crate) async fn channel_action(
        &self,
        m: &Value,
        cmd: &Value,
        cfg: &Value,
        now: i64,
    ) -> Result<bool> {
        let group = num(&m["chat"]["id"]);
        let Some(id) = sender(m, group) else {
            return Ok(false);
        };
        if !matches!(text(&m["chat"]["type"]), "group" | "supergroup")
            || m["forward_origin"].is_object()
            || m["forward_date"].is_number()
            || m["via_bot"].is_object()
            || m["edit_date"].is_number()
            || m["text"]
                .as_str()
                .is_none_or(|s| !s.trim_start().starts_with(['/', '!', '.']))
        {
            return Ok(false);
        }
        let name = text(&cmd["name"]);
        for role in ROLES {
            if !can_use(role, name) {
                continue;
            }
            let grant = self.store.get(&storage(group, id, role), now)?;
            if grant["id"] != id || grant["role"] != role || grant["channel"] != true {
                continue;
            }
            let ctx = self.context(&m["chat"], &m["sender_chat"], m, cfg, role, now);
            if !ctx.allowed(name) {
                continue;
            }
            if ctx.command(cmd).await? {
                if cfg["deleteCommands"] == true {
                    self.api
                        .call(
                            "deleteMessage",
                            json!({"chat_id":group,"message_id":m["message_id"]}),
                        )
                        .await?;
                }
                return Ok(true);
            }
        }
        Ok(false)
    }
}
