//! Follow-up actions for successfully delivered recurring posts.
use super::{job_key, render, slot};
use crate::app::{App, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

fn can_pin(member: &Value) -> bool {
    member["status"] == "creator"
        || (member["status"] == "administrator" && member["can_pin_messages"] == true)
}

impl App {
    pub(crate) async fn authorize_post_pin(
        &self,
        chat: i64,
        live: &Value,
        next: &mut Value,
        key: &str,
    ) -> Result<()> {
        let Some(n) = ["repeatPin", "repeatEnabled"]
            .into_iter()
            .find_map(|p| key.strip_prefix(p).and_then(slot))
        else {
            return Ok(());
        };
        if next[format!("repeatPin{n}")] != true {
            if let Some(obj) = next.as_object_mut() {
                obj.remove(&format!("repeatPinBy{n}"));
            }
            return Ok(());
        }
        if key.starts_with("repeatEnabled") && next[key] != true {
            return Ok(());
        }
        let actor = num(&live["user"]["id"]);
        ensure!(
            actor > 0 && can_pin(live),
            "Для автозакрепления вам нужно право закреплять сообщения."
        );
        let bot = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":chat,"user_id":self.bot["id"]}),
            )
            .await?;
        ensure!(
            bot["user"]["id"] == self.bot["id"] && can_pin(&bot),
            "Разрешите боту закреплять сообщения в этой группе."
        );
        next[format!("repeatPinBy{n}")] = json!(actor);
        Ok(())
    }

    pub(super) async fn pin_scheduled(
        &self,
        chat: i64,
        n: usize,
        mid: i64,
        cfg: &Value,
    ) -> Result<()> {
        let who = num(&cfg[format!("repeatPinBy{n}")]);
        ensure!(who > 0 && mid > 0, "Включите закрепление заново.");
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":who}))
            .await?;
        ensure!(
            live["user"]["id"] == who && can_pin(&live),
            "У администратора изменились права."
        );
        self.check_panel_member(chat, who, &live)?;
        let latest = self.config(chat)?;
        ensure!(
            latest[format!("repeatPin{n}")] == true
                && super::active(&latest, n)
                && latest[format!("repeatPinBy{n}")] == who
                && self.store.get(&job_key(chat, n), 0)?["last"][0] == mid,
            "Расписание или права изменились."
        );
        let pinned = self
            .api
            .call(
                "pinChatMessage",
                json!({
                    "chat_id":chat, "message_id":mid,
                    "disable_notification":latest[format!("repeatSilent{n}")] == true
                }),
            )
            .await?;
        ensure!(pinned == true, "Telegram не подтвердил закрепление.");
        Ok(())
    }

    pub(crate) fn post_details(&self, chat: i64, cfg: &Value, page: &str) -> Result<Option<Value>> {
        let Some(n) = page.strip_prefix("repeat_").and_then(slot) else {
            return Ok(None);
        };
        let Some(mut card) = render(chat, cfg, page) else {
            return Ok(None);
        };
        let job = self.store.get(&job_key(chat, n), 0)?;
        let mut body = text(&card["text"]).to_owned();
        if job["partial"] == true {
            body.push_str("\n\n⚠️ Telegram принял только часть последнего поста. Предыдущий пост сохранён. Проверьте вложения и текст перед следующей отправкой.");
        } else if job["pinFailed"] == true && cfg[format!("repeatPin{n}")] == true {
            body.push_str("\n\n⚠️ Последний пост опубликован без закрепления. Проверьте права бота и администратора, который включил закрепление.");
        }
        if let Some(due) = job["next"].as_i64().filter(|t| *t > 0) {
            let zone = tgmoderator::zone::Zone::from(cfg);
            body.push_str(&format!(
                "\n\nБлижайшая отправка — <b>{}</b> по времени группы.",
                zone.format(due, "%d.%m.%Y в %H:%M")
            ));
        } else if job["mode"] == "messages" {
            let needed = (num(&job["interval"]) - num(&job["count"])).max(0);
            body.push_str(&format!("\n\nСообщений до отправки — <b>{needed}</b>."));
        } else if job["next"] == 0 {
            body.push_str("\n\n⏸ В заданных границах больше нет дат для отправки.");
        }
        card["text"] = json!(body);
        Ok(Some(card))
    }
}
