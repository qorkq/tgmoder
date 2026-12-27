//! Private, opt-in publishing to groups the sender administers. A saved copy
//! sent back to the author is the immutable preview and the only send source.
use crate::{
    app::{App, num, text},
    moderation::escape,
    panel,
};
use anyhow::{Context as _, Result, bail, ensure};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use tgmoderator::commands;

const PAGE: i64 = 6;
const MAX: usize = 20;
const WAIT: i64 = 600;
const RUN: &str = "multisend-job:";
const STALE: &str = "Кнопка устарела. Начните заново через /multisend.";

fn nonce() -> String {
    format!("{:016x}", rand::random::<u64>())
}
fn draft(actor: i64) -> String {
    format!("multisend:{actor}")
}
fn run(actor: i64) -> String {
    format!("{RUN}{actor}")
}
fn pending(actor: i64) -> String {
    format!("await-post:{actor}")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn label(group: &Value) -> String {
    format!(
        "{} [<code>{}</code>]",
        escape(text(&group["title"])),
        group["id"]
    )
}

fn button(d: &Value, title: &str, op: &str) -> Value {
    json!({"text":title,"callback_data":format!("post:{}:{op}",text(&d["nonce"]))})
}

fn dialog(d: &Value, final_status: Option<&str>) -> Value {
    let targets = list(&d["selected"]);
    let mut rows = vec![];
    let mut body = String::from("📣 <b>Публикация в группах</b>\n\n");
    match text(&d["stage"]) {
        "pick" => {
            body.push_str(&format!("Выберите группы для сообщения выше. Выбрано {} из {MAX}.\n\nЕсли нужной группы нет, откройте в ней /settings и обновите список.",targets.len()));
            for (i, candidate) in list(&d["choices"]).iter().enumerate() {
                let mark = if targets.iter().any(|g| g["id"] == candidate["id"]) {
                    "✅"
                } else {
                    "▫️"
                };
                rows.push(json!([button(
                    d,
                    &format!("{mark} {}", text(&candidate["title"])),
                    &format!("g{i}")
                )]));
            }
            let mut nav = vec![];
            if num(&d["page"]) > 0 {
                nav.push(button(d, "‹", "prev"));
            }
            nav.push(button(d, "🔄 Обновить", "refresh"));
            if d["more"] == true {
                nav.push(button(d, "›", "next"));
            }
            rows.push(json!(nav));
            let silent = if d["quiet"] == true {
                "🔕 Без звука"
            } else {
                "🔔 Со звуком"
            };
            rows.push(json!([button(d, silent, "quiet")]));
            rows.push(json!([button(
                d,
                if d["protected"] == true {
                    "🔒 Защита от пересылки включена"
                } else {
                    "🔓 Запретить пересылку"
                },
                "protect"
            )]));
            if !targets.is_empty() {
                rows.push(json!([button(d, "Далее →", "review")]));
            }
            rows.push(json!([button(d, "Отмена", "cancel")]));
        }
        "review" => {
            body.push_str("Опубликовать сообщение выше в этих группах?\n");
            if d["protected"] == true {
                body.push_str("\n🔒 В группах будет запрещена пересылка и сохранение.\n");
            }
            for chat in targets {
                body.push_str(&format!("\n• {}", label(chat)));
            }
            body.push_str(if d["quiet"] == true {
                "\n\n🔕 Уведомления без звука."
            } else {
                "\n\n🔔 Обычные уведомления."
            });
            rows.push(json!([
                button(d, "🔙 Изменить", "back"),
                button(d, "✅ Опубликовать", "send")
            ]));
            rows.push(json!([button(d, "Отмена", "cancel")]));
        }
        _ => {
            body.push_str(final_status.unwrap_or("Отправляю сообщения…"));
            body.push('\n');
            for (i, target) in targets.iter().enumerate() {
                let icon = d["results"][i].as_str().unwrap_or("▫️");
                body.push_str(&format!("\n{icon} {}", label(target)));
            }
            if final_status.is_none() {
                rows.push(json!([button(d, "⏹ Остановить", "stop")]));
            }
            if list(&d["results"]).iter().any(|x| x == "❔") {
                body.push_str(
                    "\n\n❔ Не получено подтверждение Telegram. Перед повтором проверьте группу.",
                );
            }
        }
    }
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

fn message(d: &Value) -> Value {
    json!({"chat":{"id":d["actor"]},"message_id":d["panel"]})
}

impl App {
    async fn publish_candidate(&self, actor: i64, group: i64) -> Result<Value> {
        ensure!(actor > 0 && group < 0, "{STALE}");
        let admin = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":actor}))
            .await?;
        ensure!(
            admin["user"]["id"] == actor
                && matches!(text(&admin["status"]), "creator" | "administrator"),
            "Настройки группы недоступны."
        );
        let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
        ensure!(
            chat["id"] == group && matches!(text(&chat["type"]), "group" | "supergroup"),
            "{STALE}"
        );
        let title = text(&chat["title"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let title = if title.is_empty() {
            group.to_string()
        } else {
            title.chars().take(48).collect()
        };
        Ok(json!({"id":group,"title":title}))
    }

    async fn post_choices(&self, d: &mut Value, page: i64) -> Result<()> {
        ensure!((0..=100_000).contains(&page), "{STALE}");
        let actor = num(&d["actor"]);
        let ids = self.store.management_groups(actor, PAGE + 1, page * PAGE)?;
        d["more"] = json!(ids.len() > PAGE as usize);
        let options = stream::iter(ids.into_iter().take(PAGE as usize))
            .map(|group| self.publish_candidate(actor, group))
            .buffered(4)
            .filter_map(|v| async { v.ok() })
            .collect::<Vec<_>>()
            .await;
        d["page"] = json!(page);
        d["choices"] = json!(options);
        Ok(())
    }

    pub(crate) async fn private_post(&self, m: &Value, now: i64) -> Result<bool> {
        let actor = num(&m["from"]["id"]);
        if actor <= 0 || m["chat"]["id"] != actor || m["chat"]["type"] != "private" {
            return Ok(false);
        }
        let cmd = if tgmoderator::settings::is_forwarded(m) {
            Value::Null
        } else {
            commands::parse(&json!({"text":m["text"],"username":self.bot["username"]}))
        };
        let name = text(&cmd["name"]);
        let wait = pending(actor);
        let wants = self.store.get(&wait, now)? == true;
        if name != "multisend" {
            if !wants {
                return Ok(false);
            }
            if !name.is_empty() {
                self.store.remove(&wait)?;
                if name == "cancel" {
                    self.api
                        .send(actor, json!({"text":"Публикация отменена."}))
                        .await?;
                    return Ok(true);
                }
                return Ok(false);
            }
        }
        ensure!(
            self.store.get(&run(actor), 0)?.is_null(),
            "Публикация уже идёт. Дождитесь окончания или остановите её."
        );
        self.store.remove(&panel::pending(actor, actor))?;
        let body = text(&cmd["args"]).trim();
        if name == "multisend" && body.is_empty() && !m["reply_to_message"].is_object() {
            self.api.send(actor,json!({"text":"📣 Пришлите одно сообщение для публикации. Подойдут текст, фото, видео, GIF или файл. Затем выберите группы и подтвердите отправку. Для отмены отправьте /cancel."})).await?;
            self.store.remove(&draft(actor))?;
            self.store.put(&wait, &json!(true), now + WAIT)?;
            return Ok(true);
        }
        // The private preview is also the immutable source for copyMessage.
        // Set protect_content on the published copies, not on this source.
        let protected;
        let preview = if !body.is_empty() {
            let mut payload = json!({});
            let rich = crate::rich_text::post(m, body);
            ensure!(!rich.body.trim().is_empty(), "Укажите текст публикации.");
            protected = rich.protected;
            rich.apply_to(&mut payload, false);
            self.api.send(actor, payload).await?
        } else {
            let original = if name == "multisend" {
                &m["reply_to_message"]
            } else {
                m
            };
            ensure!(
                original["chat"]["id"] == actor
                    && num(&original["message_id"]) > 0
                    && original["has_protected_content"] != true
                    && original["media_group_id"].is_null()
                    && [
                        "text",
                        "photo",
                        "video",
                        "voice",
                        "video_note",
                        "audio",
                        "document",
                        "animation",
                        "sticker",
                        "poll"
                    ]
                    .iter()
                    .any(|f| !original[*f].is_null()),
                "Пришлите одно обычное сообщение без ограничения на копирование."
            );
            let caption = original["text"].is_null();
            let raw = text(&original[if caption { "caption" } else { "text" }]);
            let rich = crate::rich_text::post(original, raw);
            protected = rich.protected;
            if protected && !caption {
                ensure!(!rich.body.trim().is_empty(), "Укажите текст публикации.");
                let mut payload = json!({});
                rich.apply_to(&mut payload, false);
                self.api.send(actor, payload).await?
            } else {
                let mut payload = json!({"chat_id":actor,"from_chat_id":actor,"message_id":original["message_id"]});
                if protected {
                    rich.apply_to(&mut payload, true);
                }
                self.api.call("copyMessage", payload).await?
            }
        };
        ensure!(
            num(&preview["message_id"]) > 0,
            "Telegram не вернул номер сообщения."
        );
        self.store.remove(&wait)?;
        let mut d = json!({"actor":actor,"source":preview["message_id"],"nonce":nonce(),"stage":"pick","selected":[],"quiet":false,"protected":protected});
        self.post_choices(&mut d, 0).await?;
        let page = self.api.send(actor, dialog(&d, None)).await?;
        ensure!(
            num(&page["message_id"]) > 0,
            "Telegram не вернул номер сообщения."
        );
        d["panel"] = page["message_id"].clone();
        self.store.put(&draft(actor), &d, now + WAIT)?;
        Ok(true)
    }

    pub(crate) async fn post_callback(&self, q: &Value, now: i64) -> Result<String> {
        let actor = num(&q["from"]["id"]);
        let m = &q["message"];
        ensure!(
            actor > 0 && m["chat"]["id"] == actor && m["chat"]["type"] == "private",
            "{STALE}"
        );
        let (token, op) = text(&q["data"])
            .strip_prefix("post:")
            .and_then(|v| v.split_once(':'))
            .context(STALE)?;
        let stopping = op == "stop";
        let key = if stopping { run(actor) } else { draft(actor) };
        let d = self.store.get(&key, if stopping { 0 } else { now })?;
        ensure!(
            d["actor"] == actor && d["nonce"] == token && d["panel"] == m["message_id"],
            "{STALE}"
        );
        if op == "cancel" || stopping {
            ensure!(self.store.remove_state(&key, &d)?, "{STALE}");
            let output = if stopping {
                dialog(
                    &d,
                    Some("Остановлено. Уже отправленные сообщения останутся в группах."),
                )
            } else {
                json!({"text":"Публикация отменена.","reply_markup":{"inline_keyboard":[]}})
            };
            self.edit(m, output).await?;
            return Ok(String::new());
        }
        let mut next = d.clone();
        let page = num(&d["page"]);
        match (text(&d["stage"]), op) {
            ("pick", "quiet") => next["quiet"] = json!(d["quiet"] != true),
            ("pick", "protect") => next["protected"] = json!(d["protected"] != true),
            ("pick", "next") if d["more"] == true => self.post_choices(&mut next, page + 1).await?,
            ("pick", "prev") if page > 0 => self.post_choices(&mut next, page - 1).await?,
            ("pick", "refresh") => self.post_choices(&mut next, page).await?,
            ("pick", "review") if !list(&d["selected"]).is_empty() => {
                next["stage"] = json!("review")
            }
            ("review", "back") => next["stage"] = json!("pick"),
            ("review", "send") => {
                ensure!(
                    (1..=MAX).contains(&list(&d["selected"]).len())
                        && self.store.get(&run(actor), 0)?.is_null(),
                    "{STALE}"
                );
                next["stage"] = json!("run");
                next["deadline"] = json!(now + WAIT);
                next["results"] = json!([]);
                next["nonce"] = json!(nonce());
                ensure!(self.store.consume_preview(&key, &d, now)?, "{STALE}");
                // Never start sending unless the author received a Stop button.
                self.edit(m, dialog(&next, None)).await?;
                self.store.put(&run(actor), &next, now.max(1))?;
                return Ok("Публикация началась.".into());
            }
            ("pick", key) if key.starts_with('g') => {
                let index = key[1..]
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n < PAGE as usize)
                    .context(STALE)?;
                let item = list(&d["choices"]).get(index).context(STALE)?;
                let selected = next["selected"].as_array_mut().context(STALE)?;
                if let Some(i) = selected.iter().position(|g| g["id"] == item["id"]) {
                    selected.remove(i);
                } else {
                    ensure!(selected.len() < MAX, "Выберите не более {MAX} групп.");
                    selected.push(item.clone());
                }
            }
            _ => bail!("{STALE}"),
        }
        next["nonce"] = json!(nonce());
        self.edit(m, dialog(&next, None)).await?;
        ensure!(
            self.store.replace_state(&key, &d, &next, now + WAIT)?,
            "{STALE}"
        );
        Ok(String::new())
    }

    pub(crate) async fn post_step(&self, now: i64) -> Result<()> {
        let Some((key, d)) = self.store.due(RUN, now)?.into_iter().next() else {
            return Ok(());
        };
        let actor = num(&d["actor"]);
        let targets = list(&d["selected"]);
        let cursor = list(&d["results"]).len();
        ensure!(
            actor > 0
                && key == run(actor)
                && d["stage"] == "run"
                && targets.len() <= MAX
                && num(&d["source"]) > 0
                && num(&d["panel"]) > 0,
            "{STALE}"
        );
        if cursor >= targets.len() || num(&d["deadline"]) <= now {
            let done = if cursor >= targets.len() {
                "Готово."
            } else {
                "Время отправки истекло."
            };
            if self.store.remove_state(&key, &d)? {
                self.edit(&message(&d), dialog(&d, Some(done))).await?;
            }
            return Ok(());
        }
        let group = num(&targets[cursor]["id"]);
        let access = async {
            self.publish_candidate(actor, group).await?;
            self.api
                .call(
                    "getChatMember",
                    json!({"chat_id":group,"user_id":self.bot["id"]}),
                )
                .await
        }
        .await;
        let deadline = num(&d["deadline"]);
        if let Err(e) = &access
            && let Some(delay) = crate::api::retry_after(e)
        {
            self.store
                .replace_state(&key, &d, &d, (now + delay).min(deadline))?;
            return Ok(());
        }
        let eligible = access
            .is_ok_and(|r| r["user"]["id"] == self.bot["id"] && r["status"] == "administrator");
        let mut reserved = d.clone();
        reserved["results"]
            .as_array_mut()
            .context(STALE)?
            .push(json!("❔"));
        if !self.store.replace_state(&key, &d, &reserved, now + 60)? {
            return Ok(());
        }
        let mut next = reserved.clone();
        let result = if eligible {
            let cfg = self.config(group)?;
            let mut body = json!({"chat_id":group,"from_chat_id":actor,"message_id":d["source"],"disable_notification":d["quiet"]==true});
            if d["protected"] == true {
                body["protect_content"] = json!(true);
            }
            if num(&cfg["defaultTopic"]) > 0 {
                body["message_thread_id"] = cfg["defaultTopic"].clone();
            }
            match self.api.call("copyMessage", body).await {
                Ok(sent) if num(&sent["message_id"]) > 0 => "✅",
                Err(e) if crate::api::retry_after(&e).is_some() => {
                    // Telegram rejected this attempt. Only an explicit rejection
                    // lets us put the cursor back without risking duplicate posts.
                    let retry = now + crate::api::retry_after(&e).unwrap_or(60);
                    self.store
                        .replace_state(&key, &reserved, &d, retry.min(deadline))?;
                    return Ok(());
                }
                Err(e) if e.downcast_ref::<reqwest::Error>().is_none() => "⚠️ ошибка",
                _ => "❔",
            }
        } else {
            "⛔ нет доступа"
        };
        next["results"][cursor] = json!(result);
        if !self.store.replace_state(&key, &reserved, &next, now + 1)? {
            return Ok(());
        }
        if cursor + 1 == targets.len() {
            if self.store.remove_state(&key, &next)? {
                self.edit(&message(&next), dialog(&next, Some("Готово.")))
                    .await?;
            }
        } else if (cursor + 1).is_multiple_of(3) {
            let _ = self.edit(&message(&next), dialog(&next, None)).await;
        }
        Ok(())
    }
}
