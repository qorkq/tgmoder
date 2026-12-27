//! Events and message copies have separate consent. A log failure should
//! never prevent deletion, restore a ban or hold up a guard decision.
use crate::app::{App, Context, num, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Event {
    Manual,
    Automatic,
    Deletion,
    Permissions,
    Admission,
    Join,
    Leave,
    Ticket,
    Settings,
    Open,
    Evidence,
}
use Event::*;

const EVENTS: &[(Event, &str, &str, &str, bool)] = &[
    (
        Manual,
        "manual",
        "👮 Действия модераторов",
        "👮 Moderator actions",
        true,
    ),
    (
        Automatic,
        "automatic",
        "🤖 Автоматические наказания",
        "🤖 Automatic penalties",
        true,
    ),
    (
        Deletion,
        "deletion",
        "🗑 Удаление сообщений",
        "🗑 Message deletion",
        true,
    ),
    (
        Permissions,
        "permissions",
        "🛡 Роли и разрешения",
        "🛡 Roles and permissions",
        true,
    ),
    (
        Admission,
        "admission",
        "🧠 Капча и заявки",
        "🧠 Captchas and requests",
        true,
    ),
    (Join, "join", "📥 Вступления", "📥 Members joining", false),
    (Leave, "leave", "📤 Выходы", "📤 Members leaving", false),
    (Ticket, "reports", "🆘 Жалобы", "🆘 Reports", false),
    (
        Settings,
        "settings",
        "⚙️ Изменения настроек",
        "⚙️ Settings changes",
        false,
    ),
    (
        Open,
        "open",
        "🔓 Открытие настроек",
        "🔓 Settings opened",
        false,
    ),
    (
        Evidence,
        "evidence",
        "📎 Копии нарушений",
        "📎 Copies of violations",
        false,
    ),
];

fn enabled(cfg: &Value, kind: Event) -> bool {
    let Some(&(_, key, _, _, default)) = EVENTS.iter().find(|(k, ..)| *k == kind) else {
        return false;
    };
    cfg["logEvents"][key].as_bool().unwrap_or(default)
}

fn destination(cfg: &Value, group: i64) -> Option<i64> {
    cfg["logChat"].as_i64().filter(|v| *v < 0 && *v != group)
}

pub(crate) fn private_channel(channel: &Value, id: i64) -> bool {
    channel["type"] == "channel"
        && channel["id"] == id
        && channel["username"].is_null()
        && channel["active_usernames"]
            .as_array()
            .is_none_or(Vec::is_empty)
}

fn page(group: i64, cfg: &Value, drop: Option<&str>) -> Value {
    let en = cfg["lang"] == "en";
    let tr = |ru: &'static str, eng: &'static str| if en { eng } else { ru };
    let mut body = String::from(tr(
        "🔍 <b>Канал событий</b>\n\nПодключите канал, которым вы владеете. Назначьте бота администратором с правом публиковать сообщения. Для журнала действий лучше выбрать закрытый канал.",
        "🔍 <b>Log channel</b>\n\nConnect a channel you own. Make the bot an administrator with permission to post. A private channel is recommended.",
    ));
    let mut rows = vec![];
    let button = |title: &str, op: &str| json!({"text":title,"callback_data":format!("{op}:{group}:logChat")});
    let back = |title: &str, section: &str| json!({"text":title,"callback_data":format!("s:{group}:{section}")});
    if let Some(dest) = destination(cfg, group) {
        body.push_str(&format!(
            "\n\n{} <code>{dest}</code>",
            tr("Канал", "Channel")
        ));
        let action = |title: &str, key: &str| json!({"text":title,"callback_data":format!("audit:{group}:{dest}.{key}")});
        if cfg["logPublic"] == true {
            body.push_str(tr("\n⚠️ Публичный канал. Сюда поступают записи о событиях, но копии сообщений отключены.", "\n⚠️ Public channel. Only event records are sent. Message copies are disabled."));
        }
        if let Some(ticket) = drop {
            body.push_str(tr(
                "\n\nОтключить канал? Отправленные записи останутся в нём.",
                "\n\nDisconnect this channel? Previously sent messages will stay there.",
            ));
            rows.push(json!([
                json!({"text":tr("Отмена","Cancel"),"callback_data":format!("audit:{group}:cancel.{ticket}")}),
                json!({"text":tr("Отключить","Disconnect"),"callback_data":format!("audit:{group}:drop.{ticket}")})
            ]));
        } else {
            body.push_str(tr("\n\nВыберите события для журнала. Копии сообщений, удалённых фильтрами, по умолчанию выключены. Команды /log и /logdel работают отдельно.",
                "\n\nChoose which events to log. Copies of filtered messages are off by default. /log and /logdel work independently."));
            for &(kind, key, ru, eng, _) in EVENTS {
                let active = enabled(cfg, kind);
                let label = format!("{} {}", tr(ru, eng), if active { "✅" } else { "❌" });
                rows.push(json!([action(
                    &label,
                    &format!("{key}.{}", if active { "off" } else { "on" })
                )]));
            }
            rows.push(json!([
                button(tr("🔄 Сменить канал", "🔄 Change channel"), "e"),
                action(tr("Отключить", "Disconnect"), "ask")
            ]));
        }
    } else {
        rows.push(json!([button(
            tr("➕ Добавить Канал Событий", "➕ Add log channel"),
            "e"
        )]));
    }
    rows.push(json!([back(tr("🔙 Назад", "🔙 Back"), "more")]));
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

pub(crate) fn render(group: i64, cfg: &Value, section: &str) -> Option<Value> {
    (section == "log").then(|| page(group, cfg, None))
}

impl Context<'_> {
    pub(crate) async fn log(&self, body: &str) {
        self.event(Manual, body).await;
    }

    pub(crate) async fn event(&self, kind: Event, body: &str) {
        self.post_event(kind, body).await;
    }

    fn event_text(&self, body: &str) -> String {
        let title = text(&self.chat["title"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let header = if title.is_empty() {
            self.group().to_string()
        } else {
            format!("{title} · {}", self.group())
        };
        format!("{header}\n{body}").chars().take(4096).collect()
    }

    async fn post_event(&self, kind: Event, body: &str) -> Option<i64> {
        let dest = destination(self.config, self.group()).filter(|_| enabled(self.config, kind))?;
        let task = async {
            self.check_log(dest, Some(kind)).await?;
            self.api.send(dest,json!({"text":self.event_text(body),"disable_notification":true,"protect_content":true,
                "link_preview_options":{"is_disabled":true}})).await
        };
        match tokio::time::timeout(Duration::from_secs(3), task).await {
            Ok(Ok(sent)) if sent["chat"]["id"] == dest => {
                sent["message_id"].as_i64().filter(|v| *v > 0)
            }
            Ok(Ok(_)) => None,
            Ok(Err(e)) => {
                eprintln!("Не удалось записать событие: {e}");
                None
            }
            Err(_) => {
                eprintln!("Время отправки записи в журнал истекло.");
                None
            }
        }
    }

    fn join_line(&self) -> String {
        format!(
            "📥 Вступление · {} [{}]",
            crate::moderation::name(self.user),
            self.actor()
        )
    }

    fn entry_key(&self) -> String {
        format!("join-log:{}:{}", self.group(), self.actor())
    }

    pub(crate) async fn log_join(&self) {
        let key = self.entry_key();
        let _ = self.store.remove(&key);
        let Some(dest) = destination(self.config, self.group()) else {
            return;
        };
        let mid = self.post_event(Join, &self.join_line()).await;
        if self.config["captcha"] == true && enabled(self.config, Admission) && self.role == "user"
        {
            // A subscription check can delay the group captcha. Only keep
            // the message reference, never a copy of the user's answer.
            let record = json!({"dest":dest,"mid":mid,"link":self.config["logLink"]});
            if let Err(e) = self.store.put(&key, &record, self.now + 86400) {
                eprintln!("Не удалось связать капчу с записью о вступлении: {e}");
            }
        }
    }

    pub(crate) fn join_receipt(&self) -> Value {
        let key = self.entry_key();
        let saved = self.store.get(&key, self.now).unwrap_or_default();
        let _ = self.store.remove_state(&key, &saved);
        saved
    }

    pub(crate) fn merges_captcha(&self, state: &Value) -> bool {
        let record = &state["entry"];
        state["request"] == false
            && record.is_object()
            && enabled(self.config, Admission)
            && destination(self.config, self.group()).is_some_and(|id| record["dest"] == id)
            && record["link"] == self.config["logLink"]
    }

    pub(crate) async fn log_captcha(&self, state: &Value, description: &str) {
        if !self.merges_captcha(state)
            || state["chat"]["id"] != self.group()
            || state["user"]["id"] != self.actor()
        {
            return;
        }
        let entry = &state["entry"];
        let dest = num(&entry["dest"]);
        let mid = num(&entry["mid"]);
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
        if mid <= 0 || !enabled(self.config, Join) {
            ctx.event(Admission, &standalone).await;
            return;
        }
        let line = ctx.event_text(&format!("{}\n{status}", ctx.join_line()));
        let update = async {
            ctx.check_log(dest, Some(Admission)).await?;
            ensure!(
                enabled(&ctx.store.config(ctx.group())?, Join),
                "Записи о вступлении отключены."
            );
            ctx.api
                .call(
                    "editMessageText",
                    json!({"chat_id":dest,"message_id":mid,
                "text":line,"link_preview_options":{"is_disabled":true}}),
                )
                .await
        };
        match tokio::time::timeout(Duration::from_secs(3), update).await {
            Ok(Ok(_)) => {}
            // An uneditable or deleted post needs a fresh result. Never
            // publish a second message for an ambiguous transport failure.
            Ok(Err(e)) if crate::api::rejected(&e, "editMessageText", 400) => {
                ctx.event(Admission, &standalone).await
            }
            Ok(Err(e)) => eprintln!("Не удалось обновить запись о вступлении: {e}"),
            Err(_) => eprintln!("Время обновления записи о вступлении истекло."),
        }
    }

    // A channel can change owner or become public after it was linked.
    // None is an explicit /log or /logdel, independent of automatic evidence.
    pub(crate) async fn check_log(&self, dest: i64, kind: Option<Event>) -> Result<Value> {
        let group = self.group();
        let linked = num(&self.config["logLinkedBy"]);
        let owner = if linked > 0 {
            linked
        } else if num(&self.config["logOwner"]) > 0 {
            num(&self.config["logOwner"])
        } else {
            // Previously linked channels predate the stored owner ID.
            let admins = self
                .api
                .call("getChatAdministrators", json!({"chat_id":dest}))
                .await?;
            admins
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["status"] == "creator")
                .map(|a| num(&a["user"]["id"]))
                .unwrap_or_default()
        };
        ensure!(owner > 0, "Не удалось проверить владельца канала событий.");
        let (channel, admin, source) = tokio::try_join!(
            self.api.call("getChat", json!({"chat_id":dest})),
            self.api
                .call("getChatMember", json!({"chat_id":dest,"user_id":owner})),
            self.api
                .call("getChatMember", json!({"chat_id":group,"user_id":owner}))
        )?;
        let auto = kind == Some(Evidence);
        let copy = auto || kind.is_none();
        let current = self.store.config(group)?;
        ensure!(
            destination(&current, group) == Some(dest)
                && current["logLink"] == self.config["logLink"]
                && kind.is_none_or(|event| enabled(&current, event)),
            "Канал событий изменился."
        );
        ensure!(
            channel["id"] == dest
                && channel["type"] == "channel"
                && (private_channel(&channel, dest) || (!copy && current["logPublic"] == true)),
            "Для копий сообщений нужен закрытый канал."
        );
        ensure!(
            admin["status"] == "creator"
                && admin["user"]["id"] == owner
                && source["user"]["id"] == owner,
            "Владелец канала событий изменился."
        );
        let founder = source["status"] == "creator";
        let delegated =
            crate::app::present(&source) && self.store.member(group, owner)?["role"] == "cofounder";
        let allowed = source["status"] == "administrator"
            && (current["requireChangeInfo"] == false || source["can_change_info"] == true);
        ensure!(
            if auto {
                founder && current["logOwner"] == owner
            } else {
                founder || delegated || allowed
            },
            "Владелец канала больше не управляет группой."
        );
        Ok(channel)
    }

    pub(crate) async fn copy_log(&self, source: &Value, automatic: bool) -> Result<()> {
        let Some(dest) = destination(self.config, self.group()) else {
            bail!("Сначала настройте канал событий в /settings.");
        };
        let id = num(&source["message_id"]);
        ensure!(
            id > 0
                && source["has_protected_content"] != true
                && self.chat["has_protected_content"] != true
                && source["chat"]["id"]
                    .as_i64()
                    .is_none_or(|v| v == self.group()),
            "Это сообщение нельзя скопировать."
        );
        self.check_log(dest, automatic.then_some(Evidence)).await?;
        self.api
            .call(
                "copyMessage",
                json!({"chat_id":dest,"from_chat_id":self.group(),"message_id":id,
            "disable_notification":true,"protect_content":true}),
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn copy_violation(&self, mid: i64) {
        if enabled(self.config, Evidence)
            && self.message["message_id"] == mid
            && self.message["chat"]["id"] == self.group()
            && self.message["has_protected_content"] != true
            && !matches!(
                tokio::time::timeout(Duration::from_secs(3), self.copy_log(self.message, true))
                    .await,
                Ok(Ok(()))
            )
        {
            eprintln!("Не удалось сохранить копию нарушения.");
        }
    }
}

impl App {
    pub(crate) async fn audit_callback(
        &self,
        q: &Value,
        chat: &Value,
        operation: &str,
        now: i64,
    ) -> Result<String> {
        let group = num(&chat["id"]);
        let actor = num(&q["from"]["id"]);
        let (target, op) = operation.split_once('.').unwrap_or_default();
        let mut cfg = self.config(group)?;
        let stale = "Кнопка устарела. Снова откройте канал событий.";
        let dest = destination(&cfg, group).ok_or_else(|| anyhow::anyhow!(stale))?;
        let key = format!("log-disconnect:{group}:{actor}");
        let snapshot = |nonce: &str| {
            json!({"token":nonce,"link":cfg["logLink"],"target":dest,
            "chat":q["message"]["chat"]["id"],"mid":q["message"]["message_id"]})
        };
        if matches!(target, "drop" | "cancel") {
            ensure!(
                op.len() == 16 && self.store.consume_preview(&key, &snapshot(op), now)?,
                "{stale}"
            );
            if target == "cancel" {
                self.edit(&q["message"], page(group, &cfg, None)).await?;
                return Ok(String::new());
            }
            for field in [
                "logChat",
                "logEvents",
                "logOwner",
                "logLinkedBy",
                "logPublic",
                "logLink",
            ] {
                cfg[field] = Value::Null;
            }
        } else {
            ensure!(target.parse::<i64>().ok() == Some(dest), "{stale}");
            if op == "ask" {
                let token = format!("{:016x}", rand::random::<u64>());
                self.store.put(&key, &snapshot(&token), now + 180)?;
                self.edit(&q["message"], page(group, &cfg, Some(&token)))
                    .await?;
                return Ok(String::new());
            }
            let (field, value) = op.split_once('.').unwrap_or_default();
            let Some(&(kind, _, _, _, _)) = EVENTS.iter().find(|(_, key, _, _, _)| field == *key)
            else {
                bail!("Кнопка устарела.")
            };
            ensure!(matches!(value, "on" | "off"), "Кнопка устарела.");
            if field == "evidence" && value == "on" {
                ensure!(
                    self.role(group, actor).await? == "owner",
                    "Настройка доступна только владельцу группы."
                );
                let channel = self.api.call("getChat", json!({"chat_id":dest})).await?;
                ensure!(
                    private_channel(&channel, num(&cfg["logChat"])),
                    "Укажите закрытый канал для копий сообщений."
                );
                let owner = self
                    .api
                    .call("getChatMember", json!({"chat_id":dest,"user_id":actor}))
                    .await?;
                ensure!(
                    owner["user"]["id"] == actor && owner["status"] == "creator",
                    "Укажите канал, которым вы владеете."
                );
            }
            if field == "evidence" {
                cfg["logOwner"] = if value == "on" {
                    json!(actor)
                } else {
                    Value::Null
                };
            }
            let active = value == "on";
            if active == enabled(&cfg, kind) {
                self.edit(&q["message"], page(group, &cfg, None)).await?;
                return Ok(String::new());
            }
            cfg["logEvents"][field] = json!(active);
        }
        self.store.save(group, &cfg, now)?;
        self.edit(&q["message"], page(group, &cfg, None)).await?;
        Ok(String::new())
    }

    pub(crate) async fn settings_opened(
        &self,
        chat: &Value,
        uid: i64,
        message: &Value,
        cfg: &Value,
        now: i64,
    ) {
        let group = num(&chat["id"]);
        let mid = num(&message["message_id"]);
        let target = num(&message["chat"]["id"]);
        if uid <= 0
            || mid <= 0
            || !matches!(target,x if x==group||x==uid)
            || !enabled(cfg, Open)
            || destination(cfg, group).is_none()
        {
            return;
        }
        // Returning from nested pages uses the same callback as opening a
        // new panel. Do not flood the audit log with navigation events.
        let key = format!("panel-open:{group}:{uid}:{target}:{mid}");
        if self.store.get(&key, now).is_ok_and(|seen| seen == true) {
            return;
        }
        let where_ = if target == group {
            "в группе"
        } else {
            "в личном чате"
        };
        let actor = json!({"id":uid});
        let ctx = self.context(chat, &actor, message, cfg, "admin", now);
        if ctx
            .post_event(
                Open,
                &format!("🔓 Администратор {uid} открыл настройки {where_}."),
            )
            .await
            .is_some()
        {
            let _ = self.store.put(&key, &json!(true), now + 900);
        }
    }

    pub(crate) async fn settings_note(
        &self,
        chat: &Value,
        user: &Value,
        cfg: &Value,
        field: &str,
        now: i64,
    ) {
        if enabled(cfg, Settings) && destination(cfg, num(&chat["id"])).is_some() {
            let key = field.split(['.', ':']).next().unwrap_or_default();
            let field = tgmoderator::settings::field_label(key).unwrap_or_else(|| {
                match key {
                    "resp" => "Персональные команды",
                    "roleset" => "Свои роли",
                    "joinBlock" | "joinAccess" | "joinBlockTime" => "Блокировки → Вход в группу",
                    "leaveBlock" | "leaveBlockTime" => "Блокировки → Выход из группы",
                    "quickBlock" | "quickBlockTime" | "quickWindow" => "Блокировки → Быстрый выход",
                    "period" => "Настройки наказания",
                    _ if key.starts_with("captcha") => "Капча",
                    _ if key.starts_with("guard") => "Бот-страж",
                    _ if key.starts_with("repeat") => "Повторяющиеся сообщения",
                    _ if key.starts_with("bind_") => "Команды и автоответы",
                    _ => "Модерация группы",
                }
                .to_owned()
            });
            self.context(chat, user, &Value::Null, cfg, "admin", now)
                .event(
                    Settings,
                    &format!(
                        "⚙️ Администратор {} изменил настройку «{field}».",
                        user["id"]
                    ),
                )
                .await;
        }
    }
}
