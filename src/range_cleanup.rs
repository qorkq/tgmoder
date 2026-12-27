//! /delall + /delallgo select both endpoints. /multidel accepts a count
//! or a reply and reuses the same single-use confirmation as group settings.
use super::{CONFIRM_SECONDS, button, screen};
use crate::app::{App, Context, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

pub(super) fn topic(m: &Value) -> i64 {
    if m["is_topic_message"] == true {
        num(&m["message_thread_id"])
    } else {
        0
    }
}

impl App {
    pub(crate) async fn range_command(&self, ctx: &Context<'_>, cmd: &Value) -> Result<()> {
        let chat = ctx.group();
        let actor = ctx.actor();
        let now = ctx.now;
        let m = ctx.message;
        let mid = num(&m["message_id"]);
        let t = topic(m);
        let name = text(&cmd["name"]);
        let args = text(&cmd["args"]).trim();
        if !ctx.allowed(name) || !matches!(ctx.role, "owner" | "admin") {
            ctx.send(
                "Для очистки чата нужны права администратора Telegram на удаление сообщений.",
                json!({}),
            )
            .await?;
            return Ok(());
        }
        self.cleanup_rights(chat, actor).await?;
        let anchor = &m["reply_to_message"];
        let reply = num(&anchor["message_id"]);
        let key = format!("range:{chat}:{actor}:{t}");
        if reply > 0
            && (reply >= mid
                || anchor["chat"]["id"].as_i64().is_some_and(|id| id != chat)
                || (anchor["is_topic_message"] == true && topic(anchor) != t))
        {
            ctx.send("Выберите сообщение в этой же теме.", json!({}))
                .await?;
            return Ok(());
        }
        let (first, last, limit) = match (name, args) {
            ("delall", "") if reply > 0 => {
                self.store.put(&key, &json!(reply), now + 600)?;
                ctx.send("🗑 Начало диапазона выбрано. В течение 10 минут ответьте на последнее сообщение командой /delallgo. Перед удалением я покажу количество сообщений.",json!({})).await?;
                return Ok(());
            }
            ("delall", "go") | ("delallgo", "") if reply > 0 => {
                let start = num(&self.store.get(&key, now)?);
                if start <= 0 || start > reply {
                    ctx.send("Сначала ответьте командой /delall на первое сообщение диапазона в этой теме.",json!({})).await?;
                    return Ok(());
                }
                (start, reply, None)
            }
            ("multidel", "") if reply > 0 => (reply, mid - 1, None),
            ("multidel", n)
                if reply == 0 && n.parse::<i64>().is_ok_and(|v| (1..=10_000).contains(&v)) =>
            {
                (1, mid - 1, Some(n.parse()?))
            }
            _ => {
                ctx.send("Ответьте /delall на первое сообщение и /delallgo на последнее. Для удаления последних сообщений укажите число от 1 до 10 000, например /multidel 20. Можно ответить /purge на первое сообщение.",json!({})).await?;
                return Ok(());
            }
        };
        let snapshot = if last < first {
            Value::Null
        } else {
            self.store
                .scoped_preview(chat, t, now, first, last, limit)?
        };
        let count = num(&snapshot["count"]);
        if count == 0 {
            ctx.send(
                "За последние 48 часов я не видел подходящих сообщений в этой теме.",
                json!({}),
            )
            .await?;
            return Ok(());
        }
        let nonce = format!("{:024x}", rand::random::<u128>() >> 32);
        let mut yes = button(
            "🗑 Подтвердить удаление",
            format!("clean:{chat}:confirm:{nonce}"),
        );
        yes["style"] = json!("danger");
        let no = button("✖️ Отмена", format!("clean:{chat}:cancel:{nonce}"));
        let body = format!(
            "⚠️ <b>Подтвердите удаление</b>\n\nСообщений в этой теме за последние 48 часов — <b>{count}</b>.\nДиапазон — с <code>{}</code> по <code>{}</code>.\n\nНовые сообщения останутся в чате. Отменить удаление нельзя. На подтверждение есть 2 минуты.",
            snapshot["first"], snapshot["last"]
        );
        let review = ctx
            .send(&body, screen(&body, vec![vec![yes], vec![no]]))
            .await?;
        let review_id = num(&review["message_id"]);
        ensure!(
            review_id > 0 && review["chat"]["id"] == chat,
            "Не удалось показать подтверждение."
        );
        let state =
            json!({"chat":chat,"actor":actor,"nonce":nonce,"snapshot":snapshot,"command":name});
        self.store.put(
            &format!("cleanup:{chat}:{review_id}"),
            &state,
            now + CONFIRM_SECONDS,
        )?;
        if name != "multidel" {
            self.store.remove(&key)?;
        }
        Ok(())
    }
}
