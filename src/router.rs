use crate::{
    app::{App, Context, admin, num, present, render, text},
    panel,
};
use anyhow::Result;
use serde_json::{Value, json};
use tgmoderator::{commands, settings};

fn is_service(m: &Value) -> bool {
    [
        "new_chat_members",
        "left_chat_member",
        "group_chat_created",
        "supergroup_chat_created",
        "new_chat_title",
        "new_chat_photo",
        "delete_chat_photo",
        "pinned_message",
        "video_chat_started",
        "video_chat_ended",
        "forum_topic_created",
        "forum_topic_edited",
        "forum_topic_closed",
        "forum_topic_reopened",
        "message_auto_delete_timer_changed",
        "migrate_from_chat_id",
        "migrate_to_chat_id",
        "boost_added",
    ]
    .iter()
    .any(|key| !m[*key].is_null())
}
fn mapped_command(m: &Value, config: &Value, bot: &Value) -> Value {
    let file = m["sticker"]["file_unique_id"]
        .as_str()
        .or_else(|| m["animation"]["file_unique_id"].as_str());
    let magic = file.and_then(|id| config["magic"][id].as_str());
    let content = magic
        .map(|s| format!("/{s}"))
        .unwrap_or_else(|| text(&m["text"]).to_owned());
    let mut cmd = commands::parse(
        &json!({"text":content,"username":bot["username"],"hasReply":m["reply_to_message"].is_object()}),
    );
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

impl App {
    fn is_bound_media(&self, m: &Value) -> bool {
        let media = m["sticker"]["file_unique_id"]
            .as_str()
            .or_else(|| m["animation"]["file_unique_id"].as_str());
        media.is_some_and(|key| {
            self.store
                .config(num(&m["chat"]["id"]))
                .is_ok_and(|config| config["magic"][key].is_string())
        })
    }

    pub async fn update(&self, u: &Value, now: i64) -> Result<()> {
        if let Some(q) = u.get("callback_query") {
            let response = self.callback(q, now).await;
            let (answer, alert) = match response {
                Ok(s) => (s, false),
                Err(e) => {
                    eprintln!("Обработка кнопки: {e}");
                    (public_error(&e), true)
                }
            };
            self.api.call("answerCallbackQuery",json!({"callback_query_id":q["id"],"text":answer.chars().take(180).collect::<String>(),"show_alert":alert})).await?;
        } else if let Some(event) = u.get("my_chat_member") {
            let chat = &event["chat"];
            let id = num(&chat["id"]);
            if id < 0
                && chat["type"] != "channel"
                && !present(&event["old_chat_member"])
                && present(&event["new_chat_member"])
            {
                self.api.send(id, panel::intro(id)).await?;
            }
        } else if let Some(event) = u.get("chat_member") {
            let chat = &event["chat"];
            if chat["type"] == "channel" {
                return Ok(());
            }
            let new = &event["new_chat_member"];
            let old = &event["old_chat_member"];
            if present(old) != present(new) {
                self.membership(chat, &new["user"], &event["from"], present(new), now)
                    .await?;
            }
        } else if let Some(req) = u.get("chat_join_request") {
            let chat = &req["chat"];
            let config = self.config(num(&chat["id"]))?;
            self.context(chat, &req["from"], req, &config, "user", now)
                .request(req)
                .await?;
        } else if let Some(m) = u.get("message").or_else(|| u.get("edited_message")) {
            let edited = u.get("edited_message").is_some();
            if let Err(error) = self.message(m, edited, now).await {
                if !edited
                    && (m["chat"]["type"] == "private"
                        || text(&m["text"]).trim_start().starts_with(['/', '!', '.'])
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
        inviter: &Value,
        joined: bool,
        now: i64,
    ) -> Result<()> {
        let id = num(&chat["id"]);
        let uid = num(&user["id"]);
        if uid == 0 || user["id"] == self.bot["id"] {
            return Ok(());
        }
        let config = self.config(id)?;
        let local = self.store.member(id, uid)?;
        let role = local["role"].as_str().unwrap_or("user");
        let ctx = self.context(chat, user, inviter, &config, role, now);
        if joined {
            ctx.joined(inviter).await
        } else {
            ctx.left().await
        }
    }

    async fn message(&self, m: &Value, edited: bool, now: i64) -> Result<()> {
        let chat = &m["chat"];
        let id = num(&chat["id"]);
        let user = &m["from"];
        let uid = num(&user["id"]);
        let by_channel = m["sender_chat"].is_object();
        if id == 0 || (edited && id > 0) || m["sender_chat"]["id"] == id {
            return Ok(());
        }
        if id < 0 && is_service(m) {
            for who in m["new_chat_members"].as_array().into_iter().flatten() {
                self.membership(chat, who, user, true, now).await?;
            }
            if let Some(left) = m.get("left_chat_member") {
                self.membership(chat, left, user, false, now).await?;
            }
            if self.store.config(id)?["deleteService"] == true {
                self.api
                    .call(
                        "deleteMessage",
                        json!({"chat_id":id,"message_id":m["message_id"]}),
                    )
                    .await?;
            }
            return Ok(());
        }
        if (!by_channel && (uid == 0 || user["is_bot"] == true))
            || m["is_automatic_forward"] == true
        {
            if m["is_automatic_forward"] == true {
                self.store
                    .put(&format!("post:{id}:{}", m["message_id"]), &json!(true), 0)?;
            }
            return Ok(());
        }
        if !edited && !by_channel && self.editing(m, now).await? {
            return Ok(());
        }
        let config = self.config(id)?;
        let cmd = if by_channel || edited {
            Value::Null
        } else {
            mapped_command(m, &config, &self.bot)
        };
        let name = text(&cmd["name"]);
        if id > 0 {
            if name == "start"
                && let Some(group) = text(&cmd["args"])
                    .strip_prefix("settings_")
                    .and_then(|v| v.parse().ok())
            {
                return self.private_panel(uid, group).await;
            }
            let en = self.store.get(&format!("language:{uid}"), now)? == "en";
            let payload = match name {
                "help" => settings::help(if en { "main_en" } else { "main" }),
                "settings" if en => {
                    json!({"text":"Send /settings in a group you administer, then choose the private chat option."})
                }
                "settings" => {
                    json!({"text":"Откройте /settings в группе, где вы администратор, и нажмите «Открыть в личке бота»."})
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
                self.store.observe(id, user, now, "message")?;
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
        let ctx = self.context(chat, user, m, &config, &role, now);
        let thread = m["message_thread_id"]
            .as_i64()
            .or_else(|| m["reply_to_message"]["message_id"].as_i64())
            .unwrap_or(0);
        let discussion = m["reply_to_message"]["is_automatic_forward"] == true
            || (thread > 0 && self.store.get(&format!("post:{id}:{thread}"), now)? == true);
        if ctx.filter(edited, discussion).await? || name.is_empty() {
            return Ok(());
        }
        if ctx.route_command(&cmd).await? && config["deleteCommands"] == true {
            self.api
                .call(
                    "deleteMessage",
                    json!({"chat_id":id,"message_id":m["message_id"]}),
                )
                .await?;
        }
        Ok(())
    }
}

fn public_error(error: &anyhow::Error) -> String {
    let s = error.to_string();
    if [
        "Telegram ",
        "Кнопка ",
        "Участник ",
        "Настройки ",
        "Укажите ",
        "Добавьте ",
        "Недопустимый ",
        "Нельзя ",
        "Нет доступа ",
        "Пользователь ",
        "Эта кнопка ",
        "Откройте ",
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
        if overridden && !admin(self.role) {
            self.send("У вас нет прав на эту команду.", json!({}))
                .await?;
            return Ok(true);
        }
        match name {
            "settings" => {
                if !self.allowed(name) {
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
            "help" => {
                self.api
                    .send(chat, settings::help(if en { "main_en" } else { "main" }))
                    .await?;
            }
            "rules" | "link" => {
                let value = text(&self.config[name]);
                let fallback = if name == "rules" {
                    "Правила группы пока не заданы.".to_owned()
                } else if let Some(handle) = self.chat["username"].as_str() {
                    format!("https://t.me/{handle}")
                } else {
                    "Ссылка не задана. Укажите её в /settings.".to_owned()
                };
                self.send(if value.is_empty() { &fallback } else { value }, json!({}))
                    .await?;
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
            "report" | "admin" => self.report(cmd).await?,
            _ => {
                if self.command(cmd).await? {
                    return Ok(true);
                }
                let Some(template) = self.config["custom"][name].as_str() else {
                    return Ok(false);
                };
                self.send(&render(template, self.user, self.chat), json!({}))
                    .await?;
            }
        }
        Ok(true)
    }

    async fn report(&self, cmd: &Value) -> Result<()> {
        if self.config["reports"] != true {
            return Ok(());
        }
        let group = self.group();
        let key = format!("report:{group}:{}", self.actor());
        if !self.store.get(&key, self.now)?.is_null() {
            return Ok(());
        }
        let mid = self.message["reply_to_message"]["message_id"]
            .as_i64()
            .unwrap_or(num(&self.message["message_id"]));
        let link = if let Some(username) = self.chat["username"].as_str() {
            format!("https://t.me/{username}/{mid}")
        } else if let Some(s) = group.to_string().strip_prefix("-100") {
            format!("https://t.me/c/{s}/{mid}")
        } else {
            format!("Сообщение {mid}")
        };
        let msg = format!(
            "🆘 Жалоба · {}\nОт {} ({})\n{link}\n{}",
            text(&self.chat["title"]),
            text(&self.user["first_name"]),
            self.actor(),
            text(&cmd["args"]).chars().take(1000).collect::<String>()
        );
        let staff = num(&self.config["staffChat"]);
        if staff < 0 && staff != group {
            self.api.send(staff, json!({"text":msg})).await?;
        } else {
            let admins = self
                .api
                .call("getChatAdministrators", json!({"chat_id":group}))
                .await?;
            let mut sent = false;
            for a in admins
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["user"]["is_bot"] != true)
                .take(10)
            {
                sent |= self
                    .api
                    .send(num(&a["user"]["id"]), json!({"text":msg}))
                    .await
                    .is_ok();
            }
            if !sent {
                self.send(
                    "Администраторам нужно открыть чат с ботом или настроить группу персонала.",
                    json!({}),
                )
                .await?;
                return Ok(());
            }
        }
        self.store.put(&key, &json!(true), self.now + 60)?;
        self.send("✅ Жалоба передана модераторам.", json!({}))
            .await?;
        Ok(())
    }
}
