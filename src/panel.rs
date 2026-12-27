//! Admin panels may live in the group or a private chat. A callback is only
//! a navigation hint. We re-fetch the user's current rights on every mutation.
use crate::app::{App, admin, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::{commands, settings};

fn pending(chat: i64, user: i64) -> String {
    format!("edit:{chat}:{user}")
}

pub fn choose(chat: i64, bot: &Value) -> Value {
    let username = text(&bot["username"]);
    json!({"text":"Где вы хотите открыть меню настроек?", "reply_markup":{"inline_keyboard":[
        [{"text":"👥 Открыть здесь","callback_data":format!("s:{chat}:main")}],
        [{"text":"👤 Открыть в личке бота","url":format!("https://t.me/{username}?start=settings_{chat}")}]
    ]}})
}

pub fn intro(id: i64) -> Value {
    json!({"text":"Чтобы настроить меня, используйте команду /settings или нажмите соответствующую кнопку.",
      "reply_markup":{"inline_keyboard":[[
        {"text":"🇷🇺 Languages","callback_data":format!("s:{id}:lang")},
        {"text":"⚙ Настройки","callback_data":format!("s:{id}:choose")}
    ]]}})
}

impl App {
    async fn panel_chat(&self, group: i64, user: i64) -> Result<Value> {
        ensure!(
            group < 0 && admin(&self.role(group, user).await?),
            "Настройки доступны только администраторам этой группы."
        );
        let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
        ensure!(
            matches!(text(&chat["type"]), "group" | "supergroup"),
            "Выберите группу для управления."
        );
        Ok(chat)
    }

    pub async fn private_panel(&self, user: i64, group: i64) -> Result<()> {
        let chat = self.panel_chat(group, user).await?;
        self.api
            .send(
                user,
                settings::settings(&chat, &self.config(group)?, "main"),
            )
            .await?;
        Ok(())
    }

    pub async fn editing(&self, m: &Value, now: i64) -> Result<bool> {
        let id = num(&m["chat"]["id"]);
        let uid = num(&m["from"]["id"]);
        let key = pending(id, uid);
        let state = self.store.get(&key, now)?;
        let value = text(&m["text"]);
        if state.is_null() || value.is_empty() {
            return Ok(false);
        }
        let command = commands::parse(&json!({"text":value,"username":self.bot["username"]}));
        let name = text(&command["name"]);
        if matches!(name, "cancel" | "start" | "settings" | "help") {
            self.store.remove(&key)?;
            if name == "cancel" {
                self.api
                    .send(id, json!({"text":"Изменение отменено."}))
                    .await?;
                return Ok(true);
            }
            return Ok(false);
        }
        let group = num(&state["chat"]);
        ensure!(group == id || uid == id, "Откройте настройки заново.");
        if group == id && m["reply_to_message"]["message_id"] != state["prompt"] {
            return Ok(false);
        }
        let chat = self.panel_chat(group, uid).await?;
        let field = text(&state["key"]);
        let (config, page) = match settings::change(&self.config(group)?, field, Some(value)) {
            Ok(data) => data,
            Err(error) => {
                self.api.send(id, json!({"text":error})).await?;
                return Ok(true);
            }
        };
        if matches!(field, "logChat" | "staffChat" | "requiredChannel") && num(&config[field]) != 0
        {
            let target = num(&config[field]);
            ensure!(
                target != group,
                "Укажите другой чат. Для этих настроек нужна отдельная группа или канал."
            );
            let member = self
                .api
                .call("getChatMember", json!({"chat_id":target,"user_id":uid}))
                .await?;
            ensure!(
                matches!(text(&member["status"]), "creator" | "administrator"),
                "Укажите группу или канал, где у вас есть права администратора."
            );
            let me = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":target,"user_id":self.bot["id"]}),
                )
                .await?;
            ensure!(
                me["status"] == "administrator"
                    && (field == "requiredChannel" || me["can_post_messages"] != false),
                "Добавьте бота в указанный чат как администратора и проверьте его права."
            );
        }
        self.store.save(group, &config, now)?;
        self.store.remove(&key)?;
        self.api
            .send(id, settings::settings(&chat, &config, &page))
            .await?;
        Ok(true)
    }

    async fn edit(&self, msg: &Value, mut payload: Value) -> Result<()> {
        payload["chat_id"] = msg["chat"]["id"].clone();
        payload["message_id"] = msg["message_id"].clone();
        self.api.call("editMessageText", payload).await?;
        Ok(())
    }

    pub async fn callback(&self, q: &Value, now: i64) -> Result<String> {
        let data = text(&q["data"]);
        let m = &q["message"];
        let user = &q["from"];
        let uid = num(&user["id"]);
        let id = num(&m["chat"]["id"]);
        ensure!(
            id != 0 && uid > 0 && m["from"]["id"] == self.bot["id"],
            "Эта кнопка устарела."
        );
        if let Some(page) = data.strip_prefix("h:") {
            if id == uid && m["chat"]["type"] == "private" && matches!(page, "home" | "home_en") {
                self.store.put(
                    &format!("language:{uid}"),
                    &json!(if page == "home_en" { "en" } else { "ru" }),
                    0,
                )?;
            }
            let payload = match page {
                "home" | "home_en" => settings::home(&self.bot, page.ends_with("_en")),
                _ => settings::help(page),
            };
            self.edit(m, payload).await?;
            return Ok(String::new());
        }
        let mut parts = data.splitn(3, ':');
        let op = parts.next().unwrap_or_default();
        let group = parts
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or_default();
        let key = parts.next().unwrap_or_default();
        ensure!(
            group < 0
                && (group == id || ((op == "c" || id == uid) && m["chat"]["type"] == "private")),
            "Кнопка недоступна в этом чате."
        );
        let config = self.config(group)?;
        if op == "c" {
            let chat = json!({"id":group});
            return self
                .context(&chat, user, m, &config, "user", now)
                .captcha_answer(data)
                .await;
        }
        if op == "inactive" {
            let role = self.role(group, uid).await?;
            ensure!(admin(&role), "Только для администраторов.");
            let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
            self.context(&chat, user, m, &config, &role, now)
                .inactive_callback(data)
                .await?;
            return Ok(String::new());
        }
        let chat = self.panel_chat(group, uid).await?;
        let state = pending(id, uid);
        match op {
            "x" => {
                self.store.remove(&state)?;
                self.api
                    .call(
                        "deleteMessage",
                        json!({"chat_id":id,"message_id":m["message_id"]}),
                    )
                    .await?;
            }
            "s" => {
                self.store.remove(&state)?;
                let payload = if key == "choose" {
                    choose(group, &self.bot)
                } else {
                    settings::settings(&chat, &config, key)
                };
                self.edit(m, payload).await?;
            }
            "t" => {
                let (next, page) =
                    settings::change(&config, key, None).map_err(anyhow::Error::msg)?;
                self.store.save(group, &next, now)?;
                self.store.remove(&state)?;
                self.edit(m, settings::settings(&chat, &next, &page))
                    .await?;
            }
            "e" => {
                let Some(prompt) = settings::prompt(key, &config) else {
                    return Ok("Выберите параметр заново.".into());
                };
                let mut payload = json!({"text":prompt});
                if id == group {
                    payload["reply_markup"] = json!({"force_reply":true,"input_field_placeholder":"Ответьте на это сообщение"});
                    if m["is_topic_message"] == true {
                        payload["message_thread_id"] = m["message_thread_id"].clone();
                    }
                }
                let sent = self.api.send(id, payload).await?;
                self.store.put(
                    &state,
                    &json!({"key":key,"chat":group,"prompt":sent["message_id"]}),
                    now + 600,
                )?;
            }
            _ => return Ok("Кнопка устарела. Откройте меню заново.".into()),
        }
        Ok(String::new())
    }
}
