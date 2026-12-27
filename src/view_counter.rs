//! Native Telegram view counts belong to channel posts. A protected audit
//! entry must never be reused as a public post. Only create a new copy after
//! the administrator confirms the two destinations in the source group.
use crate::{
    app::{App, Context, num, text},
    cleanup::is_service,
    moderation::escape,
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

const STALE: &str = "Кнопка устарела. Запросите счётчик командой /views ещё раз.";
const SETUP: &str = "Для счётчика подключите закрытый канал событий без группы обсуждения и без запрета пересылки. Для статистики сообщений отправьте /views 7.";
const RIGHTS: &str = "Для счётчика нужно быть администратором этой группы.";
const UNSUPPORTED: &str = "Это сообщение нельзя опубликовать со счётчиком просмотров.";

fn copyable(m: &Value, group: i64) -> bool {
    num(&m["message_id"]) > 0
        && m["chat"]["id"].as_i64().is_none_or(|id| id == group)
        && m["has_protected_content"] != true
        && m["is_automatic_forward"] != true
        && !is_service(m)
        && ![
            "paid_media",
            "giveaway",
            "giveaway_winners",
            "invoice",
            "widget",
            "poll",
            "checklist",
            "story",
        ]
        .iter()
        .any(|key| !m[*key].is_null())
}

impl Context<'_> {
    async fn counter_channel(&self) -> Result<Value> {
        let id = num(&self.config["logChat"]);
        ensure!(id < 0 && id != self.group(), "{SETUP}");
        let channel = self
            .check_log(id, None)
            .await
            .map_err(|_| anyhow::anyhow!(SETUP))?;
        ensure!(
            channel["has_protected_content"] != true && channel["linked_chat_id"].is_null(),
            "{SETUP}"
        );
        let bot = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":id,"user_id":self.bot["id"]}),
            )
            .await?;
        ensure!(
            bot["user"]["id"] == self.bot["id"]
                && bot["status"] == "administrator"
                && bot["can_post_messages"] == true,
            "Дайте боту право публиковать сообщения в канале событий."
        );
        Ok(channel)
    }

    pub(crate) async fn request_counter(&self) -> Result<()> {
        ensure!(matches!(self.role, "owner" | "admin"), "{RIGHTS}");
        let group = self.group();
        let reply = &self.message["reply_to_message"];
        let source = if reply.is_object() {
            ensure!(
                copyable(reply, group) && self.chat["has_protected_content"] != true,
                "{UNSUPPORTED}"
            );
            num(&reply["message_id"])
        } else {
            0
        };
        let destination = self.counter_channel().await?;
        let title = escape(text(&destination["title"]));
        let nonce = format!("{:024x}", rand::random::<u128>() >> 32);
        let what = if source > 0 {
            "копию выбранного сообщения"
        } else {
            "запись «👀 Просмотры»"
        };
        let body = format!(
            "👀 <b>Счётчик просмотров</b>\n\nСоздать {what} в закрытом канале событий «{title}» и переслать сюда? Запись останется в канале, а название канала будет видно в группе.\n\nСчётчик Telegram учитывает просмотры всех пересланных копий. Он не показывает имена читателей."
        );
        let mut payload = json!({"parse_mode":"HTML","reply_markup":{"inline_keyboard":[[
            {"text":"Отмена","callback_data":format!("counter:{nonce}:no")},
            {"text":"👀 Опубликовать","callback_data":format!("counter:{nonce}:yes")}
        ]]}});
        if source > 0 {
            payload["reply_parameters"] = json!({"message_id":source});
        }
        let sent = self.send(&body, payload).await?;
        ensure!(
            sent["chat"]["id"] == group && num(&sent["message_id"]) > 0,
            "{STALE}"
        );
        let thread = if self.message["is_topic_message"] == true {
            num(&self.message["message_thread_id"])
        } else {
            0
        };
        self.store.put(&format!("counter:{nonce}"),&json!({"group":group,"actor":self.actor(),"message":sent["message_id"],
            "source":source,"thread":thread,"channel":destination["id"],"link":self.config["logLink"],
            "edit":reply["edit_date"]}),self.now+120)
    }

    async fn publish_counter(&self, state: &Value) -> Result<()> {
        let group = self.group();
        let source = num(&state["source"]);
        let dest = num(&state["channel"]);
        let original = if source > 0 {
            self.api
                .call(
                    "copyMessage",
                    json!({"chat_id":dest,"from_chat_id":group,"message_id":source,
                "disable_notification":true}),
                )
                .await?
        } else {
            self.api
                .send(
                    dest,
                    json!({"text":"👀 Просмотры","disable_notification":true}),
                )
                .await?
        };
        let mid = num(&original["message_id"]);
        ensure!(mid > 0, "Telegram не подтвердил создание записи в канале.");
        let mut body = json!({"chat_id":group,"from_chat_id":dest,"message_id":mid,
            "disable_notification":true});
        if num(&state["thread"]) > 0 {
            body["message_thread_id"] = state["thread"].clone();
        }
        let current = self.store.config(group)?;
        let result = if current["logLink"] == state["link"] && current["logChat"] == dest {
            self.api.call("forwardMessage", body).await
        } else {
            Err(anyhow::anyhow!(STALE))
        };
        match result {
            Ok(msg) if num(&msg["message_id"]) > 0 => Ok(()),
            _ => {
                // Only this newly created post can be removed. The user's
                // message and all other entries in the audit channel stay intact.
                let _ = self
                    .api
                    .call("deleteMessage", json!({"chat_id":dest,"message_id":mid}))
                    .await;
                bail!("Telegram не подтвердил пересылку. Проверьте канал и группу перед повтором.")
            }
        }
    }
}

impl App {
    pub(crate) async fn counter_button(&self, q: &Value, now: i64) -> Result<String> {
        let m = &q["message"];
        let uid = num(&q["from"]["id"]);
        let group = num(&m["chat"]["id"]);
        let Some((nonce, op)) = text(&q["data"])
            .strip_prefix("counter:")
            .and_then(|v| v.split_once(':'))
        else {
            bail!("{STALE}")
        };
        ensure!(
            group < 0
                && uid > 0
                && nonce.len() == 24
                && nonce.bytes().all(|b| b.is_ascii_hexdigit())
                && matches!(op, "yes" | "no"),
            "{STALE}"
        );
        let key = format!("counter:{nonce}");
        let state = self.store.get(&key, now)?;
        ensure!(
            state["group"] == group
                && state["actor"] == uid
                && state["message"] == m["message_id"]
                && num(&state["message"]) > 0,
            "{STALE}"
        );
        if op == "no" {
            ensure!(self.store.consume_preview(&key, &state, now)?, "{STALE}");
            self.edit(m, json!({"text":"Публикация отменена."})).await?;
            return Ok(String::new());
        }
        let chat = self.panel_chat(group, uid).await?;
        let role = self.role(group, uid).await?;
        ensure!(matches!(role.as_str(), "owner" | "admin"), "{RIGHTS}");
        let config = self.config(group)?;
        ensure!(
            config["logChat"] == state["channel"] && config["logLink"] == state["link"],
            "{STALE}"
        );
        if num(&state["source"]) > 0 {
            let reply = &m["reply_to_message"];
            ensure!(
                chat["has_protected_content"] != true
                    && copyable(reply, group)
                    && reply["message_id"] == state["source"]
                    && reply["edit_date"] == state["edit"],
                "{UNSUPPORTED}"
            );
        }
        let ctx = self.context(&chat, &q["from"], m, &config, &role, now);
        ctx.counter_channel().await?;
        ensure!(self.store.consume_preview(&key, &state, now)?, "{STALE}");
        if let Err(e) = ctx.publish_counter(&state).await {
            let _=self.edit(m,json!({"text":"Публикация не подтверждена. Перед повтором проверьте канал и группу."})).await;
            return Err(e);
        }
        self.edit(m, json!({"text":"👀 Запись со счётчиком опубликована."}))
            .await?;
        Ok(String::new())
    }
}
