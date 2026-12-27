//! Time zone selection is bound to the same editor, administrator, chat and
//! prompt as other settings. Never persist coordinates or the submitted text.
use crate::{
    App, num,
    panel::{pending, view},
    text,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tgmoderator::zone::{Zone, lookup};

fn pick<'a>(cfg: &Value, ru: &'a str, en: &'a str) -> &'a str {
    if cfg["lang"] == "en" { en } else { ru }
}

pub fn keyboard(cfg: &Value) -> Value {
    let title = pick(
        cfg,
        "📍 Отправить моё местоположение",
        "📍 Share my location",
    );
    json!({"keyboard":[[{"text":title,"request_location":true}],[{"text":"/cancel"}]],"resize_keyboard":true,"one_time_keyboard":true})
}

impl App {
    pub(crate) async fn close_location_keyboard(&self, user: i64, body: &str) -> Result<()> {
        self.api
            .send(
                user,
                json!({"text":body,"reply_markup":{"remove_keyboard":true}}),
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn set_group_zone(
        &self,
        chat: &Value,
        actor: &Value,
        zone: Zone,
        now: i64,
    ) -> Result<Value> {
        let group = num(&chat["id"]);
        let next = zone.apply(&self.config(group)?);
        self.store.save(group, &next, now)?;
        self.schedule_repeats(group, &next, now)?;
        self.settings_note(chat, actor, &next, "timezone", now)
            .await;
        Ok(next)
    }

    pub(crate) async fn edit_zone(
        &self,
        chat: &Value,
        state: &Value,
        m: &Value,
        now: i64,
    ) -> Result<()> {
        let group = num(&chat["id"]);
        let id = num(&m["chat"]["id"]);
        let uid = num(&m["from"]["id"]);
        let dm = id == uid && m["chat"]["type"] == "private";
        let cfg = self.config(group)?;
        let key = pending(id, uid);
        let candidates = if m["location"].is_object() {
            ensure!(dm, "Выберите точку на карте в личном чате с ботом.");
            Zone::at_point(&m["location"]).into_iter().collect()
        } else {
            lookup(text(&m["text"]))
        };
        match candidates.as_slice() {
            [] => {
                let tip = pick(
                    &cfg,
                    "Не удалось определить часовой пояс. Попробуйте другой город или введите смещение от UTC, например +3. Для отмены — /cancel.",
                    "I couldn't find that time zone. Try another city or send a UTC offset such as +3. Use /cancel to go back.",
                );
                let mut payload = json!({"text":tip});
                if dm {
                    payload["reply_markup"] = keyboard(&cfg);
                }
                if m["is_topic_message"] == true {
                    payload["message_thread_id"] = m["message_thread_id"].clone();
                }
                self.api.send(id, payload).await?;
            }
            [zone] => {
                let next = self
                    .set_group_zone(chat, &m["from"], zone.clone(), now)
                    .await?;
                self.store.remove_state(&key, state)?;
                if dm {
                    let msg = pick(
                        &cfg,
                        "Сохранил часовой пояс группы.",
                        "Group time zone saved.",
                    );
                    self.close_location_keyboard(id, msg).await?;
                }
                let mut payload = view(chat, &next, "timezone");
                if m["is_topic_message"] == true {
                    payload["message_thread_id"] = m["message_thread_id"].clone();
                }
                self.api.send(id, payload).await?;
            }
            many => {
                if dm && state["selection"].is_null() {
                    self.close_location_keyboard(
                        id,
                        pick(
                            &cfg,
                            "Нашёл несколько городов с этим названием.",
                            "I found several cities with that name.",
                        ),
                    )
                    .await?;
                }
                let names: Vec<_> = many.iter().filter_map(Zone::id).collect();
                let mut rows: Vec<_> = many
                    .iter()
                    .enumerate()
                    .take(30)
                    .map(|(i, z)| {
                        let label = format!(
                            "{} · {}",
                            z.format(now, "%H:%M"),
                            z.id().unwrap_or_default()
                        );
                        json!([{"text":label,"callback_data":format!("zone:{group}:{i}")}])
                    })
                    .collect();
                rows.push(json!([{"text":pick(&cfg,"Отмена","Cancel"),"callback_data":format!("zone:{group}:cancel")}]));
                let mut payload = json!({"text":pick(&cfg,"Какой часовой пояс подойдёт? Слева указано местное время.","Which time zone should I use? The local time is shown on the left."),"reply_markup":{"inline_keyboard":rows}});
                if m["is_topic_message"] == true {
                    payload["message_thread_id"] = m["message_thread_id"].clone();
                }
                let sent = self.api.send(id, payload).await?;
                let mut choices = state.clone();
                choices["selection"] = sent["message_id"].clone();
                choices["candidates"] = json!(names);
                self.store.replace_state(&key, state, &choices, now + 600)?;
            }
        }
        Ok(())
    }

    pub(crate) async fn zone_choice(
        &self,
        chat: &Value,
        q: &Value,
        choice: &str,
        now: i64,
    ) -> Result<String> {
        const OLD: &str = "Этот выбор уже недоступен. Откройте настройки часового пояса заново.";
        let group = num(&chat["id"]);
        let m = &q["message"];
        let key = pending(num(&m["chat"]["id"]), num(&q["from"]["id"]));
        let state = self.store.get(&key, now)?;
        ensure!(
            state["chat"] == group
                && state["key"] == "timezone"
                && state["op"] == "e"
                && state["selection"].is_i64()
                && state["selection"] == m["message_id"],
            OLD
        );
        let next = if choice == "cancel" {
            self.config(group)?
        } else {
            let i = choice
                .parse::<usize>()
                .ok()
                .filter(|i| *i < 30)
                .context(OLD)?;
            let zone = state["candidates"][i]
                .as_str()
                .and_then(Zone::named)
                .context(OLD)?;
            self.set_group_zone(chat, &q["from"], zone, now).await?
        };
        self.store.remove_state(&key, &state)?;
        self.edit(m, view(chat, &next, "timezone")).await?;
        Ok(String::new())
    }
}
