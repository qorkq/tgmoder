//! A callback can refer only to the message that originally carried its button.
//! Telegram callback data contains a random reference, never the popup text.
use crate::app::{App, Context, num, text};
use crate::rich_text::RichText;
use anyhow::{Result, ensure};
use serde_json::{Value, json};

const EXPIRED: &str = "Кнопка устарела. Вызовите команду заново.";
const MAX_AGE: i64 = 48 * 3600;

pub(super) struct Buttons {
    pub(super) keyboard: Value,
    token: String,
    actions: Vec<Value>,
}

impl Buttons {
    pub(super) fn prepare(input: &Value) -> Self {
        let mut keyboard = input.clone();
        let mut actions = Vec::new();
        let mut token = String::new();
        for row in keyboard.as_array_mut().into_iter().flatten() {
            for b in row.as_array_mut().into_iter().flatten() {
                let Some(action) = b.get_mut("action").map(Value::take) else {
                    continue;
                };
                if token.is_empty() {
                    token = format!("{:032x}", rand::random::<u128>());
                }
                let op = if action == "del" { "dismiss" } else { "popup" };
                *b = json!({"text":b["text"],"callback_data":format!("{op}:{token}:{}",actions.len())});
                actions.push(action);
            }
        }
        Self {
            keyboard,
            token,
            actions,
        }
    }

    pub(super) fn remember(&self, ctx: &Context<'_>, dest: i64, messages: &[i64]) -> Result<()> {
        if self.actions.is_empty() || messages.is_empty() {
            return Ok(());
        }
        let lifetime = if self.actions.iter().any(Value::is_object) {
            30 * 86400
        } else {
            MAX_AGE
        };
        ctx.store.put(&format!("response-buttons:{}",self.token),
            &json!({"destination":dest,"actor":ctx.actor(),"created":ctx.now,
                "messages":messages,"actions":self.actions,"title":ctx.chat["title"],"group":ctx.group()}),
            ctx.now+lifetime)
    }
}

impl App {
    pub(crate) async fn response_button(&self, query: &Value, now: i64) -> Result<String> {
        let mut data = text(&query["data"]).split(':');
        let op = data.next().unwrap_or_default();
        let token = data.next().unwrap_or_default();
        let index = data
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(usize::MAX);
        ensure!(
            token.len() == 32
                && token.bytes().all(|b| b.is_ascii_hexdigit())
                && index < 100
                && data.next().is_none(),
            "{EXPIRED}"
        );
        let key = format!("response-buttons:{token}");
        let ticket = self.store.get(&key, now)?;
        let dest = num(&query["message"]["chat"]["id"]);
        let id = num(&query["message"]["message_id"]);
        let uid = num(&query["from"]["id"]);
        let pieces = ticket["messages"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        ensure!(
            ticket["destination"] == dest
                && id > 0
                && pieces.last() == Some(&json!(id))
                && (dest < 0 || uid == dest),
            "{EXPIRED}"
        );
        let action = &ticket["actions"][index];
        if op == "popup"
            && let Some(raw) = action["popup"].as_str()
        {
            let chat = json!({"id":ticket["group"],"title":ticket["title"]});
            let expanded = RichText::from(raw).expand(&query["from"], &chat);
            return Ok(expanded.body.chars().take(200).collect());
        }
        ensure!(
            op == "dismiss" && action == "del" && now < num(&ticket["created"]) + MAX_AGE,
            "{EXPIRED}"
        );
        if ticket["actor"] != uid {
            ensure!(dest < 0, "{EXPIRED}");
            let live = self
                .api
                .call("getChatMember", json!({"chat_id":dest,"user_id":uid}))
                .await?;
            ensure!(
                live["user"]["id"] == uid
                    && (live["status"] == "creator"
                        || (live["status"] == "administrator"
                            && live["can_delete_messages"] == true)),
                "Убрать ответ может вызвавший его участник или администратор с правом удаления."
            );
        }
        // Re-read after checking administrator rights. Never trust IDs sent in
        // callback_data, even when they appear to belong to the same chat.
        ensure!(self.store.get(&key, now)? == ticket, "{EXPIRED}");
        if pieces.len() == 1 {
            self.api
                .call("deleteMessage", json!({"chat_id":dest,"message_id":id}))
                .await?;
        } else {
            self.api
                .call(
                    "deleteMessages",
                    json!({"chat_id":dest,"message_ids":pieces}),
                )
                .await?;
        }
        self.store.remove_state(&key, &ticket)?;
        Ok("Ответ удалён.".into())
    }
}
