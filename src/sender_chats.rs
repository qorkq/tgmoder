//! Sender chats are separate from users. A permanent Telegram sender ban can
//! affect every channel of one owner. Limited sanctions stay local, so the bot
//! never has to guess whether an external ban is safe to remove when they expire.
use crate::{
    app::{App, Context, num, text},
    audit::Event,
    channel_roles::sender,
    moderation::{escape, restriction_key, timestamp},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use tgmoderator::storage::Store;

#[path = "sender_actions.rs"]
mod actions;
#[path = "sender_warnings.rs"]
mod warnings;

pub(crate) const NATIVE_WARNING: &str = "⚠️ Telegram запретит владельцу писать в эту группу от имени любого из его каналов. Личный аккаунт останется доступен.";
const STALE: &str = "Кнопка устарела. Проверьте текущее ограничение канала.";
pub(crate) const UNKNOWN: &str =
    "Укажите ID канала, от имени которого писали в этой группе, или ответьте на его сообщение.";
const PROTECTED: &str = "Нельзя применить это действие к каналу группы или каналу с ролью.";
const BUSY: &str = "Нельзя изменить ограничение канала, пока выполняется предыдущая команда.";

fn identity(group: i64, id: i64) -> String {
    format!("sender-seen:{group}:{id}")
}

fn compact(title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        "Канал".into()
    } else {
        title.chars().take(80).collect()
    }
}

fn observe(db: &Store, group: i64, channel: &Value, now: i64) -> Result<Value> {
    let id = num(&channel["id"]);
    ensure!(
        channel["type"] == "channel" && group < 0 && id < 0 && id != group,
        "{UNKNOWN}"
    );
    let target = json!({"id":id,"channel":true,"title":compact(text(&channel["title"])),
        "username":text(&channel["username"]).to_ascii_lowercase()});
    let key = identity(group, id);
    let known = db.get(&key, now)?;
    if known["item"] != target || now.saturating_sub(num(&known["at"])) >= 86400 {
        db.put(&key, &json!({"item":target,"at":now}), now + 30 * 86400)?;
    }
    Ok(target)
}

fn qualified(record: &Value, group: i64, id: i64) -> bool {
    record["channel"] == true
        && record["id"] == id
        && record["group"] == group
        && group != id
        && id < 0
}

pub(crate) fn label(item: &Value) -> String {
    format!(
        "📢 {} [<code>{}</code>]",
        escape(&compact(text(&item["title"]))),
        num(&item["id"])
    )
}

pub(crate) fn impact(kind: &str, seconds: i64) -> &'static str {
    match (kind, seconds) {
        ("ban", 0) => NATIVE_WARNING,
        ("unban", _) => {
            "Разблокировка в Telegram может вернуть владельцу возможность писать от имени всех его каналов."
        }
        ("kick", _) => "Бот будет удалять сообщения выбранного канала 30 секунд.",
        ("mute" | "ban", _) => "Бот будет удалять сообщения только выбранного канала.",
        _ => "Бот перестанет удалять сообщения выбранного канала.",
    }
}

impl App {
    // Use this before executing delegated commands, and for edits and guest
    // calls. Telegram's fake sender user must never be treated as the author.
    pub(crate) async fn intercept_sender(&self, m: &Value, now: i64) -> Result<bool> {
        let group = num(&m["chat"]["id"]);
        let Some(id) = sender(m, group) else {
            return Ok(false);
        };
        observe(&self.store, group, &m["sender_chat"], now)?;
        let ticket = self.store.get(&restriction_key(group, id), now)?;
        if !qualified(&ticket, group, id)
            || ticket["native"] == true
            || !matches!(text(&ticket["action"]), "mute" | "ban")
            || (num(&ticket["until"]) > 0 && num(&ticket["until"]) <= now)
        {
            return Ok(false);
        }
        let mid = num(&m["message_id"]);
        ensure!(mid > 0, "Недопустимый ID сообщения.");
        self.api
            .call("deleteMessage", json!({"chat_id":group,"message_id":mid}))
            .await?;
        self.store.finish_deletions(group, &[mid], None)?;
        Ok(true)
    }
}

impl Context<'_> {
    // Resolve only channels seen *in this group*. A stale or reassigned
    // username is checked against Telegram again immediately before use.
    pub(crate) fn known_sender(&self, raw: &str) -> Result<Option<Value>> {
        let group = self.group();
        let (id, handle) = if let Some(h) = raw.strip_prefix('@') {
            if h.is_empty() || !self.store.by_username(group, h)?.is_null() {
                return Ok(None);
            }
            let Some(id) = self.store.channel_handle(group, h, self.now)? else {
                return Ok(None);
            };
            (id, h.to_ascii_lowercase())
        } else if raw.starts_with('-') {
            let id = raw
                .parse::<i64>()
                .ok()
                .filter(|v| *v < 0 && *v != group && *v > -(1_i64 << 52))
                .ok_or_else(|| anyhow::anyhow!(UNKNOWN))?;
            (id, String::new())
        } else {
            return Ok(None);
        };
        let known = self.store.get(&identity(group, id), self.now)?;
        let prior = self.store.get(&restriction_key(group, id), self.now)?;
        let target = if known["item"]["id"] == id && known["item"]["channel"] == true {
            &known["item"]
        } else if qualified(&prior, group, id) {
            &prior
        } else if num(&self.store.member(group, id)?["warns"]) > 0 {
            return Ok(Some(
                json!({"channel":true,"id":id,"title":"Канал","previous":null}),
            ));
        } else {
            bail!("{UNKNOWN}")
        };
        Ok(Some(
            json!({"channel":true,"id":id,"title":target["title"],"username":target["username"],
            "name":handle,"previous":prior["stamp"]}),
        ))
    }

    fn has_channel_role(&self, id: i64) -> Result<bool> {
        Ok(self
            .store
            .channel_staff(self.group(), self.now)?
            .iter()
            .any(|grant| grant["id"] == id))
    }

    // Only the native API may restrict other channels belonging to the owner.
    // Local mutes and temporary bans require permission to delete messages.
    async fn sender_checks(&self, item: &Value, kind: &str, native: bool) -> Result<()> {
        let group = self.group();
        let id = num(&item["id"]);
        ensure!(
            group < 0 && id < 0 && group != id && item["channel"] == true,
            "{UNKNOWN}"
        );
        let actor = self.actor();
        ensure!(
            actor > 0,
            "Для ограничения канала отправьте команду от своего имени."
        );
        self.verify_channel_handle(item).await?;
        self.verify_sender_rights(id, group, kind, native).await
    }

    async fn verify_channel_handle(&self, item: &Value) -> Result<()> {
        let id = num(&item["id"]);
        let alias = text(&item["name"]);
        if !alias.is_empty() {
            let found = self
                .api
                .call("getChat", json!({"chat_id":format!("@{alias}")}))
                .await?;
            ensure!(
                found["type"] == "channel"
                    && found["id"] == id
                    && text(&found["username"]).eq_ignore_ascii_case(alias),
                "Укажите ID канала. Имя пользователя изменилось."
            );
        }
        Ok(())
    }

    async fn verify_sender_rights(
        &self,
        id: i64,
        group: i64,
        kind: &str,
        native: bool,
    ) -> Result<()> {
        if !native && matches!(kind, "unmute" | "unban") {
            return Ok(());
        }
        let (chat, bot) = tokio::try_join!(
            self.api.call("getChat", json!({"chat_id":group})),
            self.api.call(
                "getChatMember",
                json!({"chat_id":group,"user_id":self.bot["id"]})
            )
        )?;
        ensure!(
            chat["id"] == group && matches!(text(&chat["type"]), "supergroup" | "group"),
            "{UNKNOWN}"
        );
        let rights = bot["status"] == "creator"
            || (bot["status"] == "administrator"
                && if native {
                    bot["can_restrict_members"] == true
                } else {
                    bot["can_delete_messages"] == true
                });
        ensure!(
            bot["user"]["id"] == self.bot["id"] && rights,
            "Дайте боту право удалять сообщения и ограничивать участников."
        );
        if native {
            ensure!(
                chat["type"] == "supergroup",
                "Для блокировки канала нужна супергруппа."
            );
        }
        if !matches!(kind, "unmute" | "unban") {
            ensure!(
                chat["linked_chat_id"] != id && !self.has_channel_role(id)?,
                "{PROTECTED}"
            );
        }
        Ok(())
    }

    pub(crate) async fn apply_sender(
        &self,
        item: &Value,
        kind: &str,
        seconds: i64,
        reason: &str,
        automatic: bool,
        job: Option<&str>,
    ) -> Result<Value> {
        let id = num(&item["id"]);
        let group = self.group();
        ensure!(
            group < 0 && id < 0 && group != id && item["channel"] == true,
            "{UNKNOWN}"
        );
        ensure!(
            matches!(kind, "ban" | "mute" | "kick" | "unban" | "unmute")
                && (0..=365 * 86400).contains(&seconds),
            "{STALE}"
        );
        let key = restriction_key(group, id);
        let before = self.store.get(&key, self.now)?;
        let native =
            (kind == "ban" && seconds == 0) || (kind == "unban" && before["native"] == true);
        let undo = matches!(kind, "unmute" | "unban");
        if undo {
            ensure!(
                qualified(&before, group, id) && before["action"] == kind[2..],
                "{STALE}"
            );
        } else {
            ensure!(
                before["native"] != true,
                "Нельзя заменить бессрочный бан канала. Сначала снимите его командой /unban."
            );
            ensure!(
                before["action"] != "ban" || kind == "ban",
                "Нельзя заменить бан канала мутом. Сначала снимите бан."
            );
            ensure!(
                kind != "kick" || before.is_null(),
                "Нельзя сократить действующее ограничение канала."
            );
        }
        if automatic {
            if native {
                let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
                ensure!(
                    chat["id"] == group
                        && chat["linked_chat_id"] != id
                        && chat["type"] == "supergroup",
                    "{PROTECTED}"
                );
            }
            ensure!(
                !undo
                    && !self.has_channel_role(id)?
                    && self.message["sender_chat"]["id"] == id
                    && self.message["sender_chat"]["type"] == "channel"
                    && self.message["is_automatic_forward"] != true,
                "{PROTECTED}"
            );
        } else {
            self.sender_checks(item, kind, native).await?;
            ensure!(before["stamp"] == item["previous"], "{STALE}");
        }
        if let Some(run) = job {
            let active = self.store.get(run, 0)?;
            ensure!(
                active["stop"] != true
                    && active["actor"] == self.actor()
                    && active["group"] == group,
                "{STALE}"
            );
        }
        ensure!(self.store.get(&key, self.now)? == before, "{STALE}");
        let lock = format!("sender-lock:{group}:{id}");
        ensure!(self.store.get(&lock, self.now)?.is_null(), "{BUSY}");
        let stamp = format!("{:032x}", rand::random::<u128>());
        self.store.put(&lock, &json!(stamp), self.now + 120)?;
        let duration = if kind == "kick" { 30 } else { seconds };
        let until = if duration > 0 { self.now + duration } else { 0 };
        let action = if kind == "kick" { "mute" } else { kind };
        let reason = reason.trim().chars().take(700).collect::<String>();
        let state = json!({"channel":true,"id":id,"group":group,"title":item["title"],"username":item["username"],
            "stamp":stamp,"action":action,"until":until,"issued":self.now,"reason":reason,
            "moderator":if automatic{id}else{self.actor()},"native":native});
        let change = async {
            if native {
                let method = if undo {
                    "unbanChatSenderChat"
                } else {
                    "banChatSenderChat"
                };
                let result = self
                    .api
                    .call(method, json!({"chat_id":group,"sender_chat_id":id}))
                    .await?;
                ensure!(result == true, "Telegram не подтвердил действие.");
            }
            if undo {
                ensure!(self.store.remove_state(&key, &before)?, "{STALE}");
            } else {
                self.store.put(&key, &state, until)?;
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        self.store.remove_state(&lock, &json!(stamp))?;
        change?;
        let source = if automatic {
            "Автомодерация".to_string()
        } else {
            format!("Модератор {}", self.actor())
        };
        let details = match (action, native) {
            ("ban", true) => "Бан канала в Telegram",
            ("ban", false) => "Временная блокировка сообщений канала",
            ("unban", _) => "Канал разблокирован",
            ("unmute", _) => "Мут канала снят",
            _ => "Мут канала",
        };
        let mut line = format!(
            "{source}\n{details} · {} [{id}]",
            compact(text(&item["title"]))
        );
        if until > 0 {
            line.push_str(&format!("\nСрок — {duration} с."));
        }
        if !reason.is_empty() {
            line.push_str(&format!("\nПричина — {reason}"));
        }
        self.event(
            if automatic {
                Event::Automatic
            } else {
                Event::Manual
            },
            &line,
        )
        .await;
        Ok(state)
    }
}

impl Context<'_> {
    pub(crate) async fn automatic_sender(&self, hit: &Value) -> Result<()> {
        let item = observe(
            self.store,
            self.group(),
            &self.message["sender_chat"],
            self.now,
        )?;
        let id = num(&item["id"]);
        if self.has_channel_role(id)? {
            return Ok(());
        }
        let kind = text(&hit["action"]);
        let seconds = num(&hit["seconds"]);
        if kind == "warn" {
            return self
                .sender_warning(
                    &json!({"item":item,"command":"warn","seconds":seconds,
                "reason":hit["reason"],"automatic":true,"silent":hit["silent"]}),
                    false,
                )
                .await;
        }
        let result = self
            .apply_sender(&item, kind, seconds, text(&hit["reason"]), true, None)
            .await?;
        if hit["silent"] != true {
            self.sender_receipt(&result, false, "").await?;
        }
        Ok(())
    }
}
