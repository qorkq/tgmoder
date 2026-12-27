//! Durable, opt-out notifications for scheduled night mode transitions.
//! The restrictions themselves are evaluated per message, never by this timer.
use crate::{App, api, num, text};
use anyhow::Result;
use serde_json::{Value, json};
use tgmoderator::night::Window;

const MAX_DELAY: i64 = 5 * 60;

fn job(chat: i64, cfg: &Value, now: i64) -> Option<Value> {
    if cfg["nightNotices"] != true || !matches!(text(&cfg["night"]), "media" | "delete") {
        return None;
    }
    let n = Window::new(cfg);
    let (at, start) = n.next_change(now)?;
    Some(
        json!({"group":chat,"at":at,"start":start,"plan":[cfg["night"],n.start,n.end,n.zone.signature(),n.days]}),
    )
}

fn notice(cfg: &Value, start: bool) -> Value {
    let en = cfg["lang"] == "en";
    let msg = if start {
        let n = Window::new(cfg);
        let end = format!("{:02}:{:02}", n.end / 3600, n.end / 60 % 60);
        match (en, cfg["night"] == "media") {
            (false, true) => format!(
                "🌙 До {end} в группе можно писать только текстом. Вложения и стикеры я удалю."
            ),
            (false, false) => {
                format!("🌙 До {end} в группе тихие часы. Новые сообщения участников я удалю.")
            }
            (true, true) => {
                format!("🌙 Text only until {end}. I'll remove attachments and stickers.")
            }
            (true, false) => {
                format!("🌙 Quiet hours until {end}. I'll remove new messages from members.")
            }
        }
    } else if en {
        "☀️ Night mode has ended. The usual group rules apply again.".to_string()
    } else {
        "☀️ Ночной режим закончился. Снова действуют обычные правила группы.".to_string()
    };
    let mut body = json!({"text":msg,"disable_notification":true});
    if num(&cfg["defaultTopic"]) > 0 {
        body["message_thread_id"] = cfg["defaultTopic"].clone();
    }
    body
}

impl App {
    pub(crate) fn schedule_night(&self, chat: i64, cfg: &Value, now: i64) -> Result<()> {
        if chat >= 0 {
            return Ok(());
        }
        let key = format!("night:{chat}");
        // Read deadlines in the past too. A restart may fall exactly on a boundary.
        let prior = self.store.get(&key, 0)?;
        if let Some(next) = job(chat, cfg, now) {
            if prior["group"] != chat || prior["plan"] != next["plan"] || num(&prior["at"]) <= 0 {
                self.store.put(&key, &next, num(&next["at"]))?;
            }
        } else if !prior.is_null() {
            self.store.remove_state(&key, &prior)?;
        }
        Ok(())
    }

    pub(crate) async fn sweep_night(&self, now: i64) -> Result<()> {
        for (key, old) in self.store.due("night:", now)? {
            let chat = num(&old["group"]);
            if chat >= 0 || key != format!("night:{chat}") {
                self.store.remove_state(&key, &old)?;
                continue;
            }
            let cfg = self.config(chat)?;
            let Some(next) = job(chat, &cfg, now) else {
                self.store.remove_state(&key, &old)?;
                continue;
            };
            // Advance before the network call. An uncertain delivery must not
            // result in a duplicate after a restart or concurrent config edit.
            let at = num(&old["at"]);
            let deadline = num(&next["at"]);
            if !self.store.replace_state(&key, &old, &next, deadline)? {
                continue;
            }
            if !(0..=MAX_DELAY).contains(&now.saturating_sub(at))
                || old["plan"] != next["plan"]
                || old["start"] == next["start"]
                || job(chat, &cfg, at - 1).as_ref() != Some(&old)
            {
                continue;
            }
            let body = notice(&cfg, old["start"] == true);
            if let Err(e) = self.api.send(chat, body).await {
                if let Some(wait) = api::retry_after(&e) {
                    let retry = now.saturating_add(wait.max(1));
                    if retry < deadline && retry <= at + MAX_DELAY {
                        self.store.replace_state(&key, &next, &old, retry)?;
                    }
                } else {
                    eprintln!("Не удалось отправить уведомление о ночном режиме. {e}");
                }
            }
        }
        Ok(())
    }
}
