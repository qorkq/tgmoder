use crate::{
    app::{App, Context, admin, num, present, text},
    panel,
};
use anyhow::Result;
use serde_json::{Value, json};
use tgmoderator::{bindings, commands, settings};

use crate::cleanup::is_service;
// Telegram entity offsets count UTF-16 code units. Only replace a complete
// first argument. A mention inside a reason must never change the target.
fn mention_target(m: &Value) -> Option<String> {
    let source = text(&m["text"]);
    let (_, args) = source.trim_start().split_once(char::is_whitespace)?;
    let args = args.trim_start();
    let start = source.len() - args.len();
    let offset = source[..start].encode_utf16().count() as i64;
    let entity = m["entities"]
        .as_array()?
        .iter()
        .find(|e| e["type"] == "text_mention" && e["offset"] == offset)?;
    let id = num(&entity["user"]["id"]);
    let mut remaining = num(&entity["length"]);
    if id <= 0 || remaining <= 0 {
        return None;
    }
    let mut rest = args;
    while remaining > 0 {
        let c = rest.chars().next()?;
        remaining -= c.len_utf16() as i64;
        rest = &rest[c.len_utf8()..];
    }
    if remaining != 0 || (!rest.is_empty() && !rest.starts_with(char::is_whitespace)) {
        return None;
    }
    Some(format!("{}{id}{rest}", &source[..start]))
}

fn mapped_command(m: &Value, config: &Value, bot: &Value) -> Value {
    if let Some(code) = crate::backup::forwarded(m, bot) {
        return json!({"name":"restore","args":code});
    }
    if settings::is_forwarded(m) {
        return Value::Null;
    }
    let file = m["sticker"]["file_unique_id"]
        .as_str()
        .or_else(|| m["animation"]["file_unique_id"].as_str());
    let magic = file
        .filter(|_| config["magicOn"] != false)
        .and_then(|id| config["magic"][id].as_str());
    let content = magic
        .map(|s| format!("/{s}"))
        .unwrap_or_else(|| text(&m["text"]).to_owned());
    let content = bindings::expand(config, &content);
    let mut cmd = commands::parse(
        &json!({"text":content,"username":bot["username"],"hasReply":m["reply_to_message"].is_object()}),
    );
    if (commands::role_shortcut(text(&cmd["name"])).is_some()
        || matches!(
            text(&cmd["name"]),
            "mute"
                | "admin"
                | "unadmin"
                | "rmute"
                | "runmute"
                | "rdel"
                | "rdelall"
                | "unmute"
                | "ban"
                | "unban"
                | "kick"
                | "warn"
                | "unwarn"
                | "warns"
                | "role"
                | "unrole"
                | "mod"
                | "unmod"
                | "free"
                | "unfree"
                | "info"
                | "infopvt"
        ))
        && magic.is_none()
        && (m["reply_to_message"].is_null() || cmd["name"] == "rdel")
        && let Some(substituted) = mention_target(m)
    {
        cmd = commands::parse(
            &json!({"text":bindings::expand(config, &substituted),"username":bot["username"]}),
        );
    }
    if cmd.is_null()
        && content.split_whitespace().any(|part| {
            part.trim_matches([',', '!', '.', ':'])
                .eq_ignore_ascii_case("@admin")
        })
    {
        cmd = json!({"name":"report","args":content});
    }
    cmd
}

fn upgrade_pair(m: &Value) -> Option<(i64, i64)> {
    if [
        "forward_origin",
        "forward_date",
        "guest_bot_caller_user",
        "guest_bot_caller_chat",
        "via_bot",
        "text",
        "caption",
    ]
    .iter()
    .any(|key| !m[*key].is_null())
        || m["is_automatic_forward"] == true
    {
        return None;
    }
    let id = m["chat"]["id"].as_i64()?;
    match (
        text(&m["chat"]["type"]),
        m["migrate_from_chat_id"].as_i64(),
        m["migrate_to_chat_id"].as_i64(),
    ) {
        ("group", None, Some(next)) => Some((id, next)),
        ("supergroup", Some(previous), None) => Some((previous, id)),
        _ => None,
    }
}

impl App {
    fn is_bound_media(&self, m: &Value) -> bool {
        let media = m["sticker"]["file_unique_id"]
            .as_str()
            .or_else(|| m["animation"]["file_unique_id"].as_str());
        media.is_some_and(|key| {
            self.store
                .config(num(&m["chat"]["id"]))
                .is_ok_and(|config| config["magicOn"] != false && config["magic"][key].is_string())
        })
    }

    pub async fn update(&self, u: &Value, now: i64) -> Result<()> {
        self.store.expire_roles(now)?;
        self.store.expire_warnings(now)?;
        if let Some((old, new)) = upgrade_pair(&u["message"]) {
            if self.store.upgrade_group(old, new)? {
                self.schedule_repeats(new, &self.config(new)?, now)?;
            }
            return Ok(());
        }
        let source = [
            "message",
            "edited_message",
            "chat_member",
            "my_chat_member",
            "chat_join_request",
        ]
        .into_iter()
        .find_map(|kind| u[kind]["chat"]["id"].as_i64());
        if let Some(group) = source
            && group < 0
            && self.store.upgraded_to(group)?.is_some()
        {
            return Ok(());
        }
        if let Some(q) = u.get("callback_query") {
            let response = self.callback(q, now).await;
            let (answer, alert) = match response {
                Ok(s) => (s, text(&q["data"]).starts_with("popup:")),
                Err(e) => {
                    eprintln!("Обработка кнопки: {e}");
                    (public_error(&e), true)
                }
            };
            self.api.call("answerCallbackQuery",json!({"callback_query_id":q["id"],"text":answer.chars().take(200).collect::<String>(),"show_alert":alert})).await?;
        } else if let Some(event) = u.get("my_chat_member") {
            let chat = &event["chat"];
            let id = num(&chat["id"]);
            if id < 0 && chat["type"] != "channel" {
                let member = &event["new_chat_member"];
                if member["status"] != "administrator" || member["can_restrict_members"] != true {
                    self.store.pause_instant(id, None)?;
                }
                if member["status"] != "administrator" || member["can_delete_messages"] != true {
                    self.store.clear_invite_gates(id)?;
                }
                if present(&event["new_chat_member"]) {
                    self.store.remember_group(id, num(&event["from"]["id"]))?;
                    if member["status"] == "administrator"
                        && event["old_chat_member"]["status"] != "administrator"
                    {
                        self.track_population(id, now)?;
                    }
                } else {
                    self.store.forget_group(id, None)?;
                    self.store.remove(&format!("population:{id}"))?;
                    self.stop_repeats(id, now)?;
                    self.store.revoke_channel_grants(id)?;
                }
            }
            if id < 0
                && chat["type"] != "channel"
                && !present(&event["old_chat_member"])
                && present(&event["new_chat_member"])
            {
                self.api.send(id, panel::intro(id)).await?;
            }
        } else if let Some(event) = u.get("chat_member") {
            let chat = &event["chat"];
            self.store.remove(&format!(
                "subscription-ok:{}:{}",
                num(&chat["id"]),
                num(&event["new_chat_member"]["user"]["id"])
            ))?;
            if chat["type"] == "channel" {
                return Ok(());
            }
            let new = &event["new_chat_member"];
            let old = &event["old_chat_member"];
            let (group, person) = (num(&chat["id"]), num(&new["user"]["id"]));
            if (old["status"] == "creator") != (new["status"] == "creator") {
                self.store.pause_instant(group, None)?;
            }
            if matches!(text(&new["status"]), "administrator" | "creator")
                && new["user"]["is_bot"] != true
            {
                self.store.remember_group(group, person)?;
            } else if matches!(text(&old["status"]), "administrator" | "creator") || !present(new) {
                self.store.forget_group(group, Some(person))?;
            }
            self.reconcile_restriction(group, person, new, now).await?;
            if present(old) != present(new) {
                let member = if present(new) { new } else { old };
                self.membership(
                    chat,
                    &new["user"],
                    event,
                    present(new),
                    text(&member["status"]),
                    now,
                )
                .await?;
            }
        } else if let Some(req) = u.get("chat_join_request") {
            let chat = &req["chat"];
            let config = self.admission_config(num(&chat["id"]), now)?;
            self.context(chat, &req["from"], req, &config, "user", now)
                .request(req)
                .await?;
        } else if let Some(m) = u.get("message").or_else(|| u.get("edited_message")) {
            let edited = u.get("edited_message").is_some();
            if edited {
                self.invalidate_scan(m)?;
            }
            if let Err(error) = self.message(m, edited, now).await {
                if !edited
                    && (m["chat"]["type"] == "private"
                        || text(&m["text"])
                            .trim_start()
                            .starts_with(commands::PREFIXES)
                        || self.is_bound_media(m))
                {
                    let _ = self
                        .api
                        .send(num(&m["chat"]["id"]), json!({"text":public_error(&error)}))
                        .await;
                }
                return Err(error);
            }
        }
        Ok(())
    }

    async fn membership(
        &self,
        chat: &Value,
        user: &Value,
        event: &Value,
        joined: bool,
        status: &str,
        now: i64,
    ) -> Result<()> {
        let id = num(&chat["id"]);
        let uid = num(&user["id"]);
        if uid == 0 || user["id"] == self.bot["id"] {
            return Ok(());
        }
        let config = self.admission_config(id, now)?;
        let local = self.store.member(id, uid)?;
        let role = match status {
            "creator" => "owner",
            "administrator" => "admin",
            _ => local["role"].as_str().unwrap_or("user"),
        };
        let role = if role == "free"
            && !crate::member_cards::exemptions::skips_checks(&self.store, id, uid)?
        {
            "user"
        } else {
            role
        };
        let ctx = self.context(chat, user, event, &config, role, now);
        if joined {
            ctx.joined(&event["from"]).await
        } else {
            ctx.left().await
        }
    }

    async fn linked_post(&self, m: &Value, now: i64) -> Result<()> {
        let chat = &m["chat"];
        let id = num(&chat["id"]);
        let mid = num(&m["message_id"]);
        if mid <= 0 || id >= 0 {
            return Ok(());
        }
        let key = format!("post:{id}:{mid}");
        let seen = self.store.get(&key, now)?;
        if seen == true || seen == "deleted" {
            return Ok(());
        }
        let config = self.config(id)?;
        let target = json!({"chat_id":id,"message_id":mid});
        if config["discussionAction"] == "delete" {
            // Telegram forwards an album as several messages. Each must be
            // deleted individually, even when only one post was published.
            self.api.call("deleteMessage", target).await?;
            self.store.put(&key, &json!("deleted"), now + 172800)?;
            return Ok(());
        }
        // Every item can appear as a reply target. Remember each one for
        // comment-only groups, but comment and unpin once per album.
        self.store.put(&key, &json!(true), 0)?;
        if let Some(album) = m["media_group_id"].as_str().filter(|s| !s.is_empty()) {
            let album_key = format!("post-album:{id}:{album}");
            if !self.store.get(&album_key, now)?.is_null() {
                return Ok(());
            }
            // Reserve before the first API call to avoid duplicate replies
            // when an update is replayed after an uncertain network result.
            self.store.put(&album_key, &json!(mid), now + 172800)?;
        }
        if config["discussionAction"] == "unpin"
            && let Err(e) = self.api.call("unpinChatMessage", target).await
        {
            eprintln!("Не удалось открепить публикацию: {e}");
        }
        if config["commentOn"] == true && settings::comment_ready(&config) {
            crate::templates::send(
                &self.api,
                id,
                &config,
                "commentText",
                crate::rich_text::configured(&config, "commentText", &m["sender_chat"], chat),
                "all",
                Some(mid),
            )
            .await?;
        }
        Ok(())
    }

    async fn anonymous_command(&self, m: &Value, now: i64) -> Result<()> {
        let chat = &m["chat"];
        let id = num(&chat["id"]);
        if id >= 0
            || !matches!(text(&chat["type"]), "group" | "supergroup")
            || m["forward_origin"].is_object()
            || m["via_bot"].is_object()
        {
            return Ok(());
        }
        let config = self.config(id)?;
        let cmd = mapped_command(m, &config, &self.bot);
        if self.anonymous_grant(m, &cmd, &config).await? {
            let ctx = self.context(chat, &m["sender_chat"], m, &config, "admin", now);
            if ctx.route_command(&cmd).await? {
                ctx.clean_command(text(&cmd["name"])).await;
            }
        }
        Ok(())
    }

    fn is_discussion(&self, m: &Value, now: i64) -> Result<bool> {
        let id = num(&m["chat"]["id"]);
        let thread = m["message_thread_id"]
            .as_i64()
            .or_else(|| m["reply_to_message"]["message_id"].as_i64())
            .unwrap_or(0);
        Ok(m["reply_to_message"]["is_automatic_forward"] == true
            || (thread > 0 && self.store.get(&format!("post:{id}:{thread}"), now)? == true))
    }

    async fn message(&self, m: &Value, edited: bool, now: i64) -> Result<()> {
        let chat = &m["chat"];
        let id = num(&chat["id"]);
        let user = &m["from"];
        let uid = num(&user["id"]);
        let by_channel = m["sender_chat"].is_object();
        if id == 0 || (edited && id > 0) {
            return Ok(());
        }
        if m["guest_bot_caller_user"].is_object() || m["guest_bot_caller_chat"].is_object() {
            // Only run content filters. A guest bot cannot issue commands, edit
            // a pending setting, or act for an anonymous administrator.
            if id < 0 {
                let mut guest = m.clone();
                guest["sender_chat"] = m["guest_bot_caller_chat"].clone();
                guest["from"] = m["guest_bot_caller_user"].clone();
                if guest["sender_chat"].is_object() || num(&guest["from"]["id"]) > 0 {
                    let config = self.config(id)?;
                    if !edited {
                        self.track_message(&guest, &config, now)?;
                    }
                    if guest["sender_chat"]["type"] == "channel" {
                        // This projection can only be filtered, never used for commands.
                        guest["guest_bot_caller_chat"] = Value::Null;
                        if self.intercept_sender(&guest, now).await? {
                            return Ok(());
                        }
                    }
                    let caller = if guest["sender_chat"].is_object() {
                        Value::Null
                    } else {
                        self.store.member(id, num(&guest["from"]["id"]))?
                    };
                    let role = caller["role"].as_str().unwrap_or("user");
                    self.context(chat, &guest["from"], &guest, &config, role, now)
                        .filter(edited, self.is_discussion(m, now)?)
                        .await?;
                }
            }
            return Ok(());
        }
        if id < 0 && is_service(m) {
            self.keep_pin(id, &m["pinned_message"])?;
            for who in m["new_chat_members"].as_array().into_iter().flatten() {
                if let Some(uid) = who["id"].as_i64()
                    && num(&m["message_id"]) > 0
                {
                    self.store
                        .put(&format!("joinmsg:{id}:{uid}"), &m["message_id"], now + 3600)?;
                }
                self.membership(chat, who, m, true, "", now).await?;
            }
            if let Some(left) = m.get("left_chat_member") {
                self.membership(chat, left, m, false, "", now).await?;
            }
            let config = self.config(id)?;
            self.service_cleanup(m, &config, now).await?;
            return Ok(());
        }
        if m["is_automatic_forward"] == true {
            if !edited {
                self.linked_post(m, now).await?;
            }
            return Ok(());
        }
        if m["sender_chat"]["id"] == id {
            if !edited {
                self.anonymous_command(m, now).await?;
            }
            return Ok(());
        }
        if !by_channel && (uid <= 0 || user["is_bot"] == true) {
            return Ok(());
        }
        if id > 0 && id == uid && chat["type"] == "private" && !by_channel {
            self.store.put(&format!("private:{uid}"), &json!(true), 0)?;
            if (!edited && self.trusted_forward_input(m, now).await?)
                || (!edited && self.list_message(m, now).await?)
                || self.trial_introduction(m, now).await?
                || self.selected_group(m, now).await?
                || self.private_post(m, now).await?
            {
                return Ok(());
            }
        }
        if !edited
            && !by_channel
            && (self.invite_input(m, now).await? || self.editing(m, now).await?)
        {
            return Ok(());
        }
        let config = self.config(id)?;
        if id < 0 && !edited {
            self.track_message(m, &config, now)?;
        }
        if by_channel && id < 0 && self.intercept_sender(m, now).await? {
            return Ok(());
        }
        if by_channel && !edited && id < 0 && m["text"].is_string() {
            let channel_cmd = mapped_command(m, &config, &self.bot);
            if self.channel_action(m, &channel_cmd, &config, now).await? {
                return Ok(());
            }
        }
        let cmd = if by_channel || edited {
            Value::Null
        } else {
            mapped_command(m, &config, &self.bot)
        };
        let name = text(&cmd["name"]);
        if id > 0 {
            if id == uid
                && chat["type"] == "private"
                && name == "start"
                && let Some(token) = text(&cmd["args"]).strip_prefix("verify_")
            {
                return self.open_verification(user, token, now).await;
            }
            if id == uid
                && chat["type"] == "private"
                && name == "start"
                && let Some(token) = text(&cmd["args"]).strip_prefix("perms_")
            {
                return self.open_permissions(uid, token, now).await;
            }
            if name == "start"
                && let Some(group) = text(&cmd["args"])
                    .strip_prefix("settings_")
                    .and_then(|v| v.parse().ok())
            {
                return self.private_panel(uid, group, now).await;
            }
            let en = self.store.get(&format!("language:{uid}"), now)? == "en";
            let payload = match name {
                "start" if cmd["args"] == "help" || cmd["args"] == "help_en" => {
                    settings::help(if cmd["args"] == "help_en" || en {
                        "main_en"
                    } else {
                        "main"
                    })
                }
                "start" if matches!(text(&cmd["args"]), "support" | "support_en") => {
                    settings::help(if en || cmd["args"] == "support_en" {
                        "support_en"
                    } else {
                        "support"
                    })
                }
                "support" => settings::help(if en { "support_en" } else { "support" }),
                "help" => settings::help(if en { "main_en" } else { "main" }),
                "lang" => match text(&cmd["args"]).trim().to_lowercase().as_str() {
                    language @ ("ru" | "en") => {
                        self.store
                            .put(&format!("language:{uid}"), &json!(language), 0)?;
                        settings::home(&self.bot, language == "en")
                    }
                    _ => settings::help("languages"),
                },
                "cancel" => {
                    json!({"text":if en {"There is no pending input."} else {"Сейчас я не жду ввода."},"reply_markup":{"remove_keyboard":true}})
                }
                "settings" | "pvtconfig" | "groups" | "status" => {
                    self.my_groups(uid, 0, now).await?
                }
                "ownedgroups" => self.group_directory(uid, 0, now, true).await?,
                "umh" | "pro" | "unpro" => {
                    crate::group_status::free_access(self.my_groups(uid, 0, now).await?, en)
                }
                "start" => settings::home(&self.bot, en),
                _ if self.bot["mirror_of"].is_string()
                    && text(&m["text"]).trim_start().starts_with('/') =>
                {
                    return Ok(());
                }
                _ => settings::home(&self.bot, en),
            };
            self.api.send(id, payload).await?;
            return Ok(());
        }
        let role = if by_channel {
            "user".to_owned()
        } else {
            if !edited {
                self.store.observe(
                    id,
                    user,
                    now,
                    if name.is_empty() {
                        "message"
                    } else {
                        "command"
                    },
                )?;
            }
            if name.is_empty() {
                self.store.member(id, uid)?["role"]
                    .as_str()
                    .unwrap_or("user")
                    .to_owned()
            } else {
                self.role(id, uid).await?
            }
        };
        if !name.is_empty() && admin(&role) {
            self.store.remember_group(id, uid)?;
        }
        let ctx = self.context(chat, user, m, &config, &role, now);
        // Rich messages participate in content checks but never become bot
        // commands, even when the first paragraph starts with a slash.
        let visible = tgmoderator::article::projected(m);
        let checked = Context {
            message: &visible,
            ..ctx
        };
        let discussion = self.is_discussion(m, now)?;
        if checked.filter(edited, discussion).await? {
            return Ok(());
        }
        if !edited
            && !by_channel
            && matches!(role.as_str(), "user" | "free")
            && ctx.presentation_message().await?
        {
            return Ok(());
        }
        if name.is_empty() {
            if !edited && !by_channel {
                self.repeat_message(id, &config, now)?;
                checked.notify_mentions().await;
                if let Err(e) = ctx.editing_tip().await {
                    eprintln!("Не удалось проверить подсказку к правке: {e}");
                }
            }
            if !edited
                && !by_channel
                && let Some(trigger) = bindings::trigger(
                    &config,
                    visible["text"]
                        .as_str()
                        .unwrap_or_else(|| text(&visible["caption"])),
                )
            {
                ctx.respond("replies", trigger).await?;
            }
            return Ok(());
        }
        if matches!(
            name,
            "magic" | "unmagic" | "topic_default" | "topic_captcha" | "topic_welcome"
        ) && admin(&role)
        {
            self.panel_chat(id, uid).await?;
        }
        let handled = if name == "multisend" {
            if admin(&role) {
                ctx.send(
                    "Для публикации в нескольких группах отправьте /multisend в личный чат бота.",
                    json!({}),
                )
                .await?;
            }
            true
        } else if matches!(name, "free" | "unfree")
            && self.sender_exception_command(&ctx, &cmd).await?
        {
            true
        } else if name == "blacklist" {
            if admin(&role) {
                self.open_group_lists(id, uid, now).await?;
                ctx.sent_privately().await?;
            }
            true
        } else if matches!(
            name,
            "groups" | "ownedgroups" | "status" | "umh" | "pro" | "unpro"
        ) {
            self.send_group_status(&ctx, name).await?;
            true
        } else if name == "reload" {
            self.reload_group(&ctx).await?;
            true
        } else if name == "backup" {
            self.create_backup(&ctx).await?;
            true
        } else if name == "restore" {
            self.restore_preview(&ctx, text(&cmd["args"]).trim())
                .await?;
            true
        } else if matches!(name, "lang" | "whosettings") {
            self.group_preferences(&ctx, &cmd).await?;
            true
        } else if matches!(
            name,
            "silence" | "unsilence" | "protection" | "unprotection"
        ) {
            self.mode_command(&ctx, &cmd).await?;
            true
        } else if matches!(name, "block" | "unblock") {
            self.media_block_command(&ctx, &cmd).await?;
            true
        } else if crate::personal::handles(name) {
            self.personal_command(&ctx, &cmd).await?;
            true
        } else if crate::rosters::handles(name) {
            self.roster_command(&ctx, &cmd).await?;
            true
        } else if crate::multi::action(name).is_some() {
            ctx.multi_command(&cmd).await?;
            true
        } else if name == "pvtconfig" {
            if ctx.allowed("settings") {
                self.private_panel(uid, id, now).await?;
                ctx.send(
                    "<i>Отправил настройки в наш личный чат.</i>",
                    json!({"parse_mode":"HTML"}),
                )
                .await?;
            } else {
                ctx.send(
                    "Настройки доступны только администраторам группы.",
                    json!({}),
                )
                .await?;
            }
            true
        } else if matches!(name, "delall" | "delallgo" | "multidel") {
            self.range_command(&ctx, &cmd).await?;
            true
        } else {
            ctx.route_command(&cmd).await?
        };
        if handled {
            ctx.clean_command(name).await;
        }
        Ok(())
    }
}

pub(crate) fn public_error(error: &anyhow::Error) -> String {
    let s = error.to_string();
    if [
        "Telegram ",
        "Для Cloudflare Turnstile ",
        "Для Google reCAPTCHA ",
        "Для hCaptcha ",
        "Ограничение скоро",
        "Кнопка ",
        "Убрать ответ ",
        "Можно создать до 20 ролей.",
        "Сейчас ход ",
        "Выбрать игру ",
        "В группе включён режим тишины.",
        "Проверка ещё не пройдена.",
        "Участник ",
        "Настройки ",
        "Копия недоступна",
        "Пришлите одно ",
        "Публикация уже ",
        "Опрос может запустить ",
        "Опрос больше недоступен.",
        "Прикрепите новый опрос.",
        "К опросу нельзя прикрепить ",
        "Предпросмотр доступен автору опроса ",
        "Сообщение изменилось.",
        "Сообщение защищено от копирования.",
        "Для опроса нужна отдельная публикация",
        "Выберите не более ",
        "Выберите хотя бы один день ",
        "Настройка доступна ",
        "Для снятия предупреждений ",
        "Для этого правила ",
        "Сначала разрешите участникам ",
        "Чтобы включить это правило, ",
        "Снятие отдельного варна ",
        "Этот варн уже снят ",
        crate::moderation::BASIC_MUTE,
        crate::moderation::BASIC_TIMED_BAN,
        crate::moderation::BASIC_UNBAN,
        "Не удалось определить тип группы.",
        "Для защиты нужна ",
        "Для мгновенных банов ",
        "Для ограничения канала ",
        "Для блокировки канала ",
        "Для счётчика ",
        "Это сообщение нельзя опубликовать со счётчиком",
        "Для отключения режима ",
        "Дайте боту ",
        "Назначьте бота ",
        "Команда доступна ",
        "Укажите ",
        "Добавьте ",
        "Недопустимый ",
        "Нельзя ",
        "Нет доступа ",
        "Пользователь ",
        "Эта кнопка ",
        "Эта проверка ",
        "Пробная проверка ",
        "Список администраторов недоступен.",
        "Список изменился.",
        "Этот выбор уже недоступен.",
        "Оставьте хотя бы один день ",
        "В списке уже 100 каналов.",
        "Сначала откройте личный чат с ботом",
        "Keep at least one day",
        "Список предупреждений пуст.",
        "Список уже подключён",
        "Код списка ",
        "Название уже занято",
        "В списке может быть",
        "Проверьте ID",
        "Не удалось подключить список.",
        "Получен неполный список администраторов.",
        "Проверка уже ",
        "Эта проверка завершилась или предназначена другому участнику.",
        "Эта проверка открывается из исходного сообщения.",
        "Недействительная проверка.",
        "Откройте ",
        "Переводчик занят",
        "Проверка медиа сейчас недоступна",
        "Сначала подключите локальную",
    ]
    .into_iter()
    .any(|p| s.starts_with(p))
    {
        s
    } else {
        "Не удалось выполнить действие. Проверьте права бота и повторите попытку.".into()
    }
}

impl Context<'_> {
    async fn route_command(&self, cmd: &Value) -> Result<bool> {
        let chat = self.group();
        let name = text(&cmd["name"]);
        let en = self.config["lang"] == "en";
        let overridden = self.config["adminOnly"]
            .as_array()
            .is_some_and(|list| list.iter().any(|x| x == name));
        let mode = match name {
            "rules" => "accessRules",
            "staff" => "accessStaff",
            "me" => "accessMe",
            "link" => "accessLink",
            "translate" => "accessTranslate",
            _ => "",
        };
        let access = text(&self.config[mode]);
        if (overridden && !admin(self.role))
            || access == "off"
            || (access == "admin" && !admin(self.role) && self.role != "moderator")
        {
            self.send("У вас нет прав на эту команду.", json!({}))
                .await?;
            return Ok(true);
        }
        match name {
            "settings" => {
                if !self.allowed(name)
                    || (self.role == "admin"
                        && self.config["requireChangeInfo"] == true
                        && self
                            .api
                            .call(
                                "getChatMember",
                                json!({"chat_id":chat, "user_id":self.actor()}),
                            )
                            .await?["can_change_info"]
                            != true
                        && self.store.member(chat, self.actor())?["role"] != "cofounder")
                {
                    self.send(
                        "Настройки доступны только администраторам группы.",
                        json!({}),
                    )
                    .await?;
                } else {
                    self.api.send(chat, panel::choose(chat, self.bot)).await?;
                }
            }
            "start" => {
                self.api.send(chat, panel::intro(chat)).await?;
            }
            "help" | "support" => {
                let (label, page) = match (name, en) {
                    ("support", true) => ("Support", "support_en"),
                    ("support", false) => ("Помощь с ботом", "support"),
                    (_, true) => ("Command reference", "help_en"),
                    (_, false) => ("Справочник команд и примеры", "help"),
                };
                self.send(
                    &format!(
                        r#"<a href="https://t.me/{}?start={page}">{label}</a>"#,
                        text(&self.bot["username"])
                    ),
                    json!({"parse_mode":"HTML","link_preview_options":{"is_disabled":true}}),
                )
                .await?;
            }
            "cancel" => {
                let key = format!("invite-input:{chat}:{}", self.actor());
                let waiting = !self.store.get(&key, self.now)?.is_null();
                self.store.remove(&key)?;
                let body = match (waiting, en) {
                    (true, false) => "Ввод отменён.",
                    (false, false) => "Сейчас я не жду ввода.",
                    (true, true) => "Input cancelled.",
                    (false, true) => "There is no pending input.",
                };
                self.send(body, json!({})).await?;
            }
            "translate" => self.translate(text(&cmd["args"])).await?,
            "topic_default" | "topic_captcha" | "topic_welcome" => {
                if !self.allowed(name) {
                    self.send("У вас нет прав на эту команду.", json!({}))
                        .await?;
                    return Ok(true);
                }
                let topic =
                    if self.message["is_topic_message"] == true && text(&cmd["args"]) != "reset" {
                        self.message["message_thread_id"]
                            .as_i64()
                            .filter(|n| *n > 0)
                    } else {
                        None
                    };
                let mut config = self.config.clone();
                if name == "topic_welcome" {
                    let (destination, answer) = match text(&cmd["args"]).trim() {
                        "reset" => (None, "Приветствия снова используют общую настройку темы."),
                        "general" => (Some(0), "Приветствия будут приходить в общий чат."),
                        "" if topic.is_some() => (topic, "Приветствия будут приходить в эту тему."),
                        _ => {
                            self.send("Отправьте /topic_welcome в нужной теме. Для общего чата используйте /topic_welcome general, для сброса — /topic_welcome reset.",json!({})).await?;
                            return Ok(true);
                        }
                    };
                    config["welcomeTopic"] = json!(destination);
                    self.store.save(chat, &config, self.now)?;
                    self.send(answer, json!({})).await?;
                    return Ok(true);
                }
                let captcha = name == "topic_captcha";
                config[if captcha {
                    "captchaTopic"
                } else {
                    "defaultTopic"
                }] = json!(topic);
                self.store.save(chat, &config, self.now)?;
                self.send(
                    if captcha && topic.is_some() {
                        "Капча для новых участников будет приходить в эту тему."
                    } else if captcha {
                        "Капча для новых участников будет приходить в общий чат."
                    } else if topic.is_some() {
                        "Уведомления группы будут приходить в эту тему."
                    } else {
                        "Уведомления группы будут приходить в общий чат."
                    },
                    json!({}),
                )
                .await?;
            }
            "rules" => {
                let private = self.config["accessRules"] == "private";
                let topic = if !private && self.message["is_topic_message"] == true {
                    self.message["message_thread_id"].as_i64()
                } else {
                    None
                };
                let mut rules =
                    crate::rich_text::configured(self.config, "rules", self.user, self.chat);
                if rules.body.trim().is_empty()
                    && !self.config["attachments"]["rules"].is_object()
                    && rules.article.is_none()
                {
                    let protected = rules.protected;
                    let linked = self.config["buttons"]["rules"]
                        .as_array()
                        .is_some_and(|rows| !rows.is_empty());
                    let label = match (en, linked) {
                        (true, true) => "Group rules",
                        (true, false) => "No rules have been published yet.",
                        (false, true) => "Правила чата",
                        (false, false) => "Правила пока не опубликованы.",
                    };
                    rules = crate::rich_text::RichText::stored(
                        label,
                        &json!([{"type":"bold","offset":0,"length":label.encode_utf16().count()}]),
                    );
                    rules.protected = protected;
                }
                let dest = if private { self.actor() } else { chat };
                let result = crate::templates::send_observed(
                    self.api,
                    (dest, topic),
                    self.config,
                    "rules",
                    rules,
                    "all",
                    |sent| self.track_reply(dest, sent, "rulesNoticeAfter"),
                )
                .await;
                if !private {
                    result?;
                } else if result.is_err() {
                    self.ask_to_start().await?;
                } else {
                    self.sent_privately().await?;
                }
            }
            "link" => self.link_command(text(&cmd["args"])).await?,
            "unlink" => self.unlink_command(text(&cmd["args"])).await?,
            "magic" | "unmagic" => {
                let response = if !self.allowed(name) {
                    "У вас нет прав на эту команду.".to_owned()
                } else {
                    match bindings::magic(self.config, self.message, cmd) {
                        Ok(config) => {
                            self.store.save(chat, &config, self.now)?;
                            if name == "magic" {
                                "Команда привязана.".to_owned()
                            } else {
                                "Привязка удалена.".to_owned()
                            }
                        }
                        Err(reason) => reason,
                    }
                };
                self.send(&response, json!({})).await?;
            }
            "fileid" => {
                let r = &self.message["reply_to_message"];
                let file = r["sticker"]["file_unique_id"]
                    .as_str()
                    .or_else(|| r["animation"]["file_unique_id"].as_str());
                self.send(
                    file.unwrap_or("Ответьте этой командой на стикер или GIF."),
                    json!({}),
                )
                .await?;
            }
            "report" => self.report(cmd).await?,
            "admin" if self.role != "owner" && text(&cmd["target"]).is_empty() => {
                self.report(cmd).await?
            }
            _ => {
                if self.command(cmd).await? {
                    return Ok(true);
                }
                if !self.config["custom"][name].is_string() {
                    return Ok(false);
                }
                self.respond("custom", name).await?;
            }
        }
        Ok(true)
    }
}
