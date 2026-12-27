//! Pin operations respect the topic in which the command was issued.
//! Removing all pins always requires confirmation from the same administrator.
use super::{Context, Result, message_url, num, text};
use crate::{app::App, rich_text};
use anyhow::{bail, ensure};
use serde_json::{Value, json};

const STALE: &str = "Кнопка устарела. Отправьте /unpinall заново.";

fn scope(message: &Value) -> Result<i64> {
    if message["is_topic_message"] == true {
        let topic = num(&message["message_thread_id"]);
        ensure!(topic > 0, "Нельзя определить тему для этой команды.");
        Ok(topic)
    } else if message["chat"]["is_forum"] == true {
        Ok(-1)
    } else {
        Ok(0)
    }
}

fn operation(group: i64, topic: i64) -> (&'static str, Value) {
    match topic {
        -1 => (
            "unpinAllGeneralForumTopicMessages",
            json!({"chat_id":group}),
        ),
        0 => ("unpinAllChatMessages", json!({"chat_id":group})),
        _ => (
            "unpinAllForumTopicMessages",
            json!({"chat_id":group,"message_thread_id":topic}),
        ),
    }
}

impl Context<'_> {
    pub(super) async fn send_as_bot(&self, args: &str) -> Result<()> {
        let reply = &self.message["reply_to_message"];
        let id = reply["message_id"].as_i64().filter(|id| *id > 0);
        let rich = rich_text::post(self.message, args);
        if rich.body.trim().is_empty() {
            let Some(mid) = id else {
                return self.action_reply("Напишите текст после /send или ответьте на сообщение, которое хотите опубликовать.").await;
            };
            self.copy_post(mid, false, rich.protected).await?;
        } else {
            let mut extra = json!({});
            if rich.protected {
                extra["protect_content"] = json!(true);
            }
            if rich.entities.is_empty() {
                extra["parse_mode"] = json!("HTML");
            } else {
                extra["entities"] = json!(rich.entities);
            }
            if let Some(id) = id {
                extra["reply_parameters"] = json!({"message_id":id});
            }
            self.send(&rich.body, extra).await?;
        }
        Ok(())
    }

    async fn copy_post(&self, mid: i64, silent: bool, protected: bool) -> Result<i64> {
        ensure!(
            self.message["reply_to_message"]["has_protected_content"] != true,
            "Сообщение защищено от копирования."
        );
        let mut body = json!({"chat_id":self.group(),"from_chat_id":self.group(),"message_id":mid,"disable_notification":silent});
        if protected {
            body["protect_content"] = json!(true);
        }
        let topic = scope(self.message)?;
        if topic > 0 {
            body["message_thread_id"] = json!(topic);
        }
        let sent = self.api.call("copyMessage", body).await?;
        let message = num(&sent["message_id"]);
        ensure!(
            message > 0,
            "Telegram не вернул ID опубликованного сообщения."
        );
        Ok(message)
    }

    async fn add_pin(&self, cmd: &str, args: &str) -> Result<()> {
        let reply = &self.message["reply_to_message"];
        let silent = cmd == "spin";
        let rich = rich_text::post(self.message, args);
        let message_id = if let Some(mid) = reply["message_id"].as_i64().filter(|id| *id > 0)
            && (cmd == "pin" || rich.body.trim().is_empty())
        {
            if cmd == "pin" {
                if rich.protected && reply["has_protected_content"] != true {
                    return self.action_reply("Защиту можно задать при отправке. Используйте /npin <protected> для новой копии.").await;
                }
                mid
            } else {
                self.copy_post(mid, silent, rich.protected).await?
            }
        } else if !rich.body.trim().is_empty() {
            let mut options = json!({"disable_notification":silent});
            if rich.protected {
                options["protect_content"] = json!(true);
            }
            if !rich.entities.is_empty() {
                options["entities"] = json!(rich.entities);
            }
            num(&self.send(&rich.body, options).await?["message_id"])
        } else {
            return self
                .action_reply(&format!(
                    "Ответьте на сообщение или напишите текст после /{cmd}."
                ))
                .await;
        };
        ensure!(
            message_id > 0,
            "Telegram не вернул ID сообщения для закрепления."
        );
        let mut params = json!({"chat_id":self.group(),"message_id":message_id});
        if cmd != "pin" {
            params["disable_notification"] = json!(silent);
        }
        if self
            .api
            .call("pinChatMessage", params)
            .await
            .is_ok_and(|v| v == true)
        {
            self.store
                .finish_deletions(self.group(), &[message_id], Some(0))?;
        } else {
            self.send("Не удалось закрепить сообщение. Проверьте право на закрепление.",json!({"reply_parameters":{"message_id":message_id,"allow_sending_without_reply":true}})).await?;
        }
        Ok(())
    }

    async fn confirm_clear_pins(&self) -> Result<()> {
        let topic = scope(self.message)?;
        let place = match topic {
            -1 => "в общей теме",
            0 => "во всей группе",
            _ => "в этой теме",
        };
        let key = format!("unpin:{:032x}", rand::random::<u128>());
        let button =
            |title: &str, op: &str| json!({"text":title,"callback_data":format!("{key}:{op}")});
        let msg=self.send(&format!("📌 Снять все закрепления {place}?\n\nСами сообщения останутся на месте."),
            json!({"reply_markup":{"inline_keyboard":[[button("✅ Снять все","yes"),button("❌ Отмена","no")]]}})).await?;
        let mid = num(&msg["message_id"]);
        ensure!(mid > 0, "{STALE}");
        self.store.put(
            &key,
            &json!({"group":self.group(),"user":self.actor(),"mid":mid,"topic":topic}),
            self.now + 120,
        )?;
        Ok(())
    }

    pub(super) async fn pinned_command(&self, cmd: &str, args: &str) -> Result<()> {
        match cmd {
            "pin" | "npin" | "spin" => return self.add_pin(cmd, args).await,
            "unpinall" => return self.confirm_clear_pins().await,
            _ => {}
        }
        let group = self.group();
        let info = self.api.call("getChat", json!({"chat_id":group})).await?;
        let pinned = &info["pinned_message"];
        if let Some(mid) = pinned["message_id"].as_i64().filter(|n| *n > 0) {
            self.store.finish_deletions(group, &[mid], Some(0))?;
        }
        let reply = &self.message["reply_to_message"];
        let direct = cmd == "unpin" && reply["message_id"].is_i64();
        let selected = if direct { reply } else { pinned };
        let Some(id) = selected["message_id"].as_i64().filter(|n| *n > 0) else {
            return self
                .action_reply("В группе нет закреплённых сообщений.")
                .await;
        };
        let topic = scope(self.message)?;
        let target = selected["message_thread_id"]
            .as_i64()
            .filter(|_| selected["is_topic_message"] == true);
        if (topic > 0 && target != Some(topic)) || (topic == -1 && target.is_some()) {
            return self.action_reply("Последний доступный закреп находится в другой теме. Для снятия конкретного закрепления ответьте на сообщение командой /unpin.").await;
        }
        let mut body = json!({"chat_id":group,"message_id":id});
        match cmd {
            "pinned" => {
                let link =
                    message_url(self.chat, id).unwrap_or_else(|| "Закреплённое сообщение".into());
                self.send(
                    &format!("📌 {link}"),
                    json!({"reply_parameters":{"message_id":id}}),
                )
                .await?;
            }
            "editpin" => {
                if args.is_empty() {
                    return self
                        .action_reply("Напишите новый текст после /editpin.")
                        .await;
                }
                if pinned["from"]["id"] != self.bot["id"] {
                    return self
                        .action_reply("Я могу редактировать только свои сообщения.")
                        .await;
                }
                let caption = !pinned["text"].is_string();
                let rich = rich_text::post(self.message, args);
                if rich.protected && pinned["has_protected_content"] != true {
                    return self
                        .action_reply("Защиту можно задать только при отправке новой публикации.")
                        .await;
                }
                if rich.body.trim().is_empty() {
                    return self
                        .action_reply("Напишите новый текст после /editpin.")
                        .await;
                }
                if caption && rich.body.encode_utf16().count() > 1024 {
                    return self
                        .action_reply("Подпись к медиа должна быть не длиннее 1024 символов.")
                        .await;
                }
                rich.apply_to(&mut body, caption);
                if pinned["reply_markup"]["inline_keyboard"].is_array() {
                    body["reply_markup"] = pinned["reply_markup"].clone();
                }
                self.api
                    .formatted(
                        if caption {
                            "editMessageCaption"
                        } else {
                            "editMessageText"
                        },
                        body,
                    )
                    .await?;
            }
            "delpin" => {
                self.api.call("deleteMessage", body).await?;
            }
            "repin" | "unpin" => {
                self.api.call("unpinChatMessage", body.clone()).await?;
                if cmd == "repin" {
                    body["disable_notification"] = json!(false);
                    if self.api.call("pinChatMessage", body).await.is_err() {
                        self.send(
                            "Сообщение откреплено, но повторно закрепить его не удалось.",
                            json!({"reply_parameters":{"message_id":id}}),
                        )
                        .await?;
                    }
                }
            }
            _ => bail!("Укажите действие с закреплённым сообщением."),
        }
        Ok(())
    }
}

impl App {
    pub(crate) async fn unpin_callback(&self, q: &Value, now: i64) -> Result<String> {
        let (key, op) = text(&q["data"]).rsplit_once(':').unwrap_or_default();
        let snapshot = self.store.get(key, now)?;
        let m = &q["message"];
        let group = num(&m["chat"]["id"]);
        let actor = num(&q["from"]["id"]);
        ensure!(
            matches!(op, "yes" | "no")
                && group < 0
                && actor > 0
                && snapshot["user"] == actor
                && snapshot["group"] == group
                && snapshot["mid"] == m["message_id"]
                && snapshot["topic"] == scope(m)?,
            "{STALE}"
        );
        let role = self.role(group, actor).await?;
        let cfg = self.config(group)?;
        let ctx = self.context(&m["chat"], &q["from"], m, &cfg, &role, now);
        if op == "yes" {
            ctx.require_authority("unpinall").await?;
        }
        ensure!(self.store.consume_preview(key, &snapshot, now)?, "{STALE}");
        if op == "yes" {
            let (method, params) = operation(group, num(&snapshot["topic"]));
            if let Err(e) = self.api.call(method, params).await {
                let _=self.edit(m,json!({"text":"Не удалось снять закрепления. Проверьте права бота и повторите /unpinall."})).await;
                return Err(e);
            }
            ctx.log(&format!("📌 Сняты все закрепления. Инициатор — {actor}."))
                .await;
        }
        self.edit(m,json!({"text":if op=="yes"{"✅ Закрепления сняты. Сообщения сохранены."}else{"Действие отменено."},"reply_markup":{"inline_keyboard":[]}})).await?;
        Ok(String::new())
    }
}
