use crate::{api::Api, settings};
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};
use tgmoderator::{commands, engine, storage::Store};

pub struct App {
    pub api: Api,
    pub store: Store,
    pub bot: Value,
}

pub struct Context<'a> {
    pub api: &'a Api,
    pub store: &'a Store,
    pub bot: &'a Value,
    pub user: &'a Value,
    pub chat: &'a Value,
    pub message: &'a Value,
    pub config: &'a Value,
    pub role: &'a str,
    pub now: i64,
}

pub fn num(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}
pub fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn admin(role: &str) -> bool {
    matches!(role, "owner" | "admin" | "cofounder")
}
pub fn present(member: &Value) -> bool {
    matches!(
        text(&member["status"]),
        "creator" | "administrator" | "member"
    ) || (member["status"] == "restricted" && member["is_member"] == true)
}

pub fn render(template: &str, user: &Value, chat: &Value) -> String {
    let name = text(&user["first_name"]);
    let username = user["username"]
        .as_str()
        .map(|u| format!("@{u}"))
        .unwrap_or_else(|| name.to_owned());
    let id = user["id"].to_string();
    let mut out = String::new();
    let mut rest = template;
    // Do not interpret braces supplied by users as new substitutions.
    while let Some((head, tail)) = rest.split_once('{') {
        out.push_str(head);
        let replacement = [
            ("name}", name),
            ("username}", username.as_str()),
            ("id}", &id),
            ("group}", text(&chat["title"])),
        ]
        .into_iter()
        .find(|(k, _)| tail.starts_with(k));
        if let Some((k, val)) = replacement {
            out.push_str(val);
            rest = &tail[k.len()..]
        } else {
            out.push('{');
            rest = tail
        }
    }
    out.push_str(rest);
    out.chars().take(4096).collect()
}

pub fn permissions(enabled: bool) -> Value {
    let mut p = json!({});
    for what in [
        "send_messages",
        "send_audios",
        "send_documents",
        "send_photos",
        "send_videos",
        "send_video_notes",
        "send_voice_notes",
        "send_polls",
        "send_other_messages",
        "add_web_page_previews",
        "change_info",
        "invite_users",
        "pin_messages",
        "manage_topics",
        "react_to_messages",
        "edit_tag",
    ] {
        p[format!("can_{what}")] = json!(enabled);
    }
    p
}

impl App {
    pub fn config(&self, id: i64) -> Result<Value> {
        let saved = self.store.config(id)?;
        let mut config = settings::defaults();
        if let (Some(base), Some(other)) = (config.as_object_mut(), saved.as_object()) {
            base.extend(other.clone());
        }
        Ok(config)
    }

    pub fn context<'a>(
        &'a self,
        chat: &'a Value,
        user: &'a Value,
        message: &'a Value,
        config: &'a Value,
        role: &'a str,
        now: i64,
    ) -> Context<'a> {
        Context {
            api: &self.api,
            store: &self.store,
            bot: &self.bot,
            user,
            chat,
            message,
            config,
            role,
            now,
        }
    }

    pub async fn role(&self, group: i64, id: i64) -> Result<String> {
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        ensure!(
            present(&live) && live["user"]["id"] == id,
            "Участник больше не состоит в группе."
        );
        Ok(match text(&live["status"]) {
            "creator" => "owner".into(),
            "administrator" => "admin".into(),
            _ => self.store.member(group, id)?["role"]
                .as_str()
                .unwrap_or("user")
                .to_owned(),
        })
    }
}

impl Context<'_> {
    pub fn group(&self) -> i64 {
        num(&self.chat["id"])
    }
    pub fn actor(&self) -> i64 {
        num(&self.user["id"])
    }
    pub fn allowed(&self, name: &str) -> bool {
        if self.config["adminOnly"]
            .as_array()
            .is_some_and(|names| names.iter().any(|n| n == name))
            && !admin(self.role)
        {
            return false;
        }
        commands::allowed(&json!({"name":name,"role":self.role})) == true
    }

    pub async fn send(&self, content: &str, mut extra: Value) -> Result<Value> {
        let dest = self.message["chat"]["id"]
            .as_i64()
            .unwrap_or_else(|| self.group());
        if self.message["is_topic_message"] == true && self.message["message_thread_id"].is_number()
        {
            extra["message_thread_id"] = self.message["message_thread_id"].clone();
        }
        extra["text"] = json!(content.chars().take(4096).collect::<String>());
        self.api.send(dest, extra).await
    }

    pub async fn log(&self, body: &str) {
        let dest = num(&self.config["logChat"]);
        if dest < 0 && dest != self.group() {
            let msg = format!("{} · {}\n{body}", text(&self.chat["title"]), self.group());
            if let Err(e) = self
                .api
                .send(
                    dest,
                    json!({"text":msg.chars().take(4096).collect::<String>()}),
                )
                .await
            {
                eprintln!("Не удалось записать событие: {e}");
            }
        }
    }

    async fn sanction(&self, id: i64, action: &str, seconds: i64) -> Result<String> {
        ensure!(
            seconds == 0 || (30..=31_536_000).contains(&seconds),
            "Укажите срок от 30 секунд до 365 дней."
        );
        let mut body = json!({"chat_id":self.group(),"user_id":id});
        // Short restrictions must still be at least 30 seconds in the future
        // when Telegram receives them, even after slow membership lookups.
        let until = if seconds > 0 {
            chrono::Utc::now().timestamp() + seconds.max(35)
        } else {
            0
        };
        let label = match action {
            "mute" | "unmute" => {
                body["permissions"] = permissions(action == "unmute");
                body["use_independent_chat_permissions"] = json!(true);
                if action == "mute" {
                    body["until_date"] = json!(until)
                }
                self.api.call("restrictChatMember", body).await?;
                if action == "mute" {
                    "🔇 Ограничен"
                } else {
                    "🔊 Ограничения сняты"
                }
            }
            "ban" => {
                body["until_date"] = json!(until);
                self.api.call("banChatMember", body).await?;
                "🚫 Заблокирован"
            }
            "kick" | "unban" => {
                // unbanChatMember without only_if_banned kicks a present user and
                // leaves them free to rejoin, without a two-step permanent ban.
                body["only_if_banned"] = json!(action == "unban");
                self.api.call("unbanChatMember", body).await?;
                if action == "kick" {
                    "👢 Исключён"
                } else {
                    "✅ Разблокирован"
                }
            }
            _ => bail!("Неизвестный тип наказания."),
        };
        let suffix = if seconds > 0 && matches!(action, "mute" | "ban") {
            format!(" на {seconds} с")
        } else {
            String::new()
        };
        Ok(format!("{label}{suffix} · {id}"))
    }

    pub async fn punish(
        &self,
        id: i64,
        action: &str,
        seconds: i64,
        reason: &str,
    ) -> Result<String> {
        let chat = self.group();
        ensure!(id > 0 && self.bot["id"] != id, "Недопустимый получатель.");
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":id}))
            .await?;
        let local = self.store.member(chat, id)?;
        ensure!(
            live["user"]["id"] == id
                && !matches!(text(&live["status"]), "creator" | "administrator")
                && matches!(text(&local["role"]), "" | "user" | "free"),
            "Нельзя применить действие к сотруднику группы."
        );
        if matches!(action, "kick" | "mute" | "warn") {
            ensure!(present(&live), "Пользователь не состоит в группе.")
        }
        if local.is_null() && present(&live) {
            self.store.observe(chat, &live["user"], self.now, "seen")?;
        }
        let mut summary = if matches!(action, "warn" | "unwarn") {
            let limit = num(&self.config["warnLimit"]).max(1);
            let n = if action == "warn" {
                let expires = if seconds > 0 { self.now + seconds } else { 0 };
                self.store
                    .add_warning(
                        chat,
                        id,
                        self.actor(),
                        self.now,
                        expires,
                        &reason.chars().take(700).collect::<String>(),
                    )?
                    .1
            } else {
                self.store.remove_latest_warning(chat, id)?;
                num(&self.store.member(chat, id)?["warns"])
            };
            let mut answer = format!("❗ Предупреждения · {id} · {n}/{limit}");
            if action == "warn" && n >= limit {
                let outcome = self
                    .sanction(
                        id,
                        text(&self.config["warnAction"]),
                        num(&self.config["duration"]),
                    )
                    .await;
                match outcome {
                    Ok(s) => {
                        self.store.reset_warnings(chat, id, limit)?;
                        answer.push_str(&format!("\n{s}"));
                    }
                    Err(e) => answer.push_str(&format!("\nНе удалось применить наказание. {e}")),
                }
            }
            answer
        } else {
            self.sanction(id, action, seconds).await?
        };
        if !reason.is_empty() {
            summary.push_str(&format!(
                "\nПричина — {}",
                reason.chars().take(700).collect::<String>()
            ));
        }
        let source = if self.actor() == id {
            "Автомодерация".to_string()
        } else {
            format!("Модератор {}", self.actor())
        };
        self.log(&format!("{source}\n{summary}")).await;
        Ok(summary)
    }

    async fn decision(
        &self,
        join: bool,
        edited: bool,
        count: i64,
        duplicate: bool,
        discussion: bool,
    ) -> Result<Value> {
        let uid = self.actor();
        let data = if join {
            json!({"from":self.user})
        } else {
            self.message.clone()
        };
        let mut input = json!({"message":data,"config":self.config,"username":self.bot["username"],
            "now":self.now,"floodCount":count,"duplicate":duplicate,"edited":edited,"join":join,"isDiscussion":discussion});
        if data["sender_chat"].is_null() && (!join || self.config["checkJoin"] != false) {
            if self.config["avatar"] != "off"
                && let Ok(v) = self
                    .api
                    .call("getUserProfilePhotos", json!({"user_id":uid,"limit":1}))
                    .await
            {
                input["hasAvatar"] = json!(num(&v["total_count"]) > 0);
            }
            let channel = num(&self.config["requiredChannel"]);
            if channel < 0
                && self.config["subscription"] != "off"
                && let Ok(v) = self
                    .api
                    .call("getChatMember", json!({"chat_id":channel,"user_id":uid}))
                    .await
            {
                input["subscribed"] = json!(present(&v));
            }
            if self.config["checkInvite"] != "off" {
                input["invited"] = self.store.member(self.group(), uid)?["invited"].clone();
            }
        }
        Ok(engine::evaluate(&input))
    }

    pub async fn check_profile(&self) -> Result<bool> {
        let hit = self.decision(true, false, 0, false, false).await?;
        if hit.is_null() || hit["action"] == "delete" {
            return Ok(false);
        }
        self.automatic(&hit).await?;
        Ok(true)
    }

    async fn automatic(&self, hit: &Value) -> Result<()> {
        let result = self
            .punish(
                self.actor(),
                text(&hit["action"]),
                num(&hit["seconds"]),
                text(&hit["reason"]),
            )
            .await?;
        if self.config["silent"] != true {
            let mut notice = json!({"text":result});
            if let Some(topic) = self.config["defaultTopic"].as_i64() {
                notice["message_thread_id"] = topic.into();
            }
            self.api.send(self.group(), notice).await?;
        }
        Ok(())
    }

    pub async fn filter(&self, edited: bool, discussion: bool) -> Result<bool> {
        let chat = self.group();
        let channel = self.message["sender_chat"]["id"].as_i64();
        if self.role != "user"
            || channel == Some(chat)
            || self.message["is_automatic_forward"] == true
        {
            return Ok(false);
        }
        let (count, duplicate) = if edited {
            (0, false)
        } else {
            self.store
                .record(chat, self.message, num(&self.config["floodWindow"]))?
        };
        let hit = if edited && self.config["deleteEdited"] == true {
            json!({"delete":true,"action":"delete","reason":"Редактирование сообщения"})
        } else {
            self.decision(false, edited, count, duplicate, discussion)
                .await?
        };
        if hit.is_null() {
            return Ok(false);
        }
        // Ordinary messages need no Telegram lookup until a rule matches.
        if channel.is_none() {
            let member = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":chat,"user_id":self.actor()}),
                )
                .await?;
            if member["user"]["id"] != self.actor()
                || matches!(text(&member["status"]), "creator" | "administrator")
            {
                return Ok(false);
            }
        }
        let mid = self.message["message_id"]
            .as_i64()
            .context("Нет ID сообщения")?;
        // Deleting content and restricting its sender require different rights.
        // Failure of one operation must not suppress the other.
        let deletion = if hit["delete"] == true {
            self.api
                .call("deleteMessage", json!({"chat_id":chat,"message_id":mid}))
                .await
                .map(|_| ())
        } else {
            Ok(())
        };
        if let Some(sender) = channel {
            if matches!(text(&hit["action"]), "ban" | "kick" | "mute") {
                if hit["action"] == "ban" {
                    self.api
                        .call(
                            "banChatSenderChat",
                            json!({"chat_id":chat,"sender_chat_id":sender}),
                        )
                        .await?;
                } else if hit["delete"] != true {
                    self.api
                        .call("deleteMessage", json!({"chat_id":chat,"message_id":mid}))
                        .await?;
                }
            }
            self.log(&format!(
                "Сообщение канала {sender} · {}",
                text(&hit["reason"])
            ))
            .await;
        } else if hit["action"] != "delete" {
            self.automatic(&hit).await?;
        } else if deletion.is_ok() {
            self.log(&format!(
                "Удалено сообщение {mid} · {} · {}",
                self.actor(),
                text(&hit["reason"])
            ))
            .await;
        }
        deletion?;
        Ok(true)
    }
}
