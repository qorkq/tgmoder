//! Group-local exceptions for forwarded posts. A forwarded post supplies
//! identity only. Its content must never become a command or a saved template.
use crate::{App, moderation::escape, num, panel::pending, text};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::fmt::Write;
use tgmoderator::{commands, settings::channel_source};

const LIMIT: usize = 100;
const PAGE: usize = 8;
const OLD: &str = "Список изменился. Откройте разрешённые каналы заново.";
const KEY: &str = "trustedForwards";

fn tr<'a>(cfg: &Value, ru: &'a str, en: &'a str) -> &'a str {
    if cfg["lang"] == "en" { en } else { ru }
}

fn btn(group: i64, name: &str, key: &str) -> Value {
    json!({"text":name,"callback_data":format!("trust:{group}:{key}")})
}

fn total(cfg: &Value) -> usize {
    cfg[KEY].as_object().map_or(0, |m| m.len())
}

pub(crate) fn decorate(view: &mut Value, group: i64, cfg: &Value, page: &str) {
    if matches!(page, "spam" | "action_forward" | "forward:channel")
        && let Some(rows) = view["reply_markup"]["inline_keyboard"].as_array_mut()
    {
        let label = tr(cfg, "📢 Разрешённые каналы", "📢 Allowed channels");
        rows.insert(
            rows.len().saturating_sub(1),
            json!([btn(group, &format!("{label} · {}", total(cfg)), "page.0")]),
        );
    }
}

fn list(chat: &Value, cfg: &Value, at: usize) -> Value {
    let group = num(&chat["id"]);
    let title = escape(text(&chat["title"]));
    let count = total(cfg);
    let page = at.min(count.saturating_sub(1) / PAGE);
    let mut body = format!(
        "<b>{}</b> · {count}/{LIMIT}\n{title}\n\n{}",
        tr(cfg, "📢 Разрешённые каналы", "📢 Allowed channels"),
        tr(
            cfg,
            "Я пропускаю пересылки из этих каналов. Ссылки, слова и вложения проверяю по правилам группы. Чтобы убрать исключение, нажмите на канал внизу.",
            "Forwards from these channels are allowed. Link, word and media checks still apply. Tap a channel below to remove it."
        )
    );
    let mut rows = vec![];
    if count < LIMIT {
        rows.push(json!([btn(
            group,
            tr(cfg, "＋ Добавить канал", "＋ Add channel"),
            "add"
        )]));
    }
    for (id, record) in cfg[KEY]
        .as_object()
        .into_iter()
        .flatten()
        .skip(page * PAGE)
        .take(PAGE)
    {
        let name = text(&record["title"]);
        let rev = text(&record["revision"]);
        let _ = write!(body, "\n\n{} · <code>{id}</code>", escape(name));
        let short = name.chars().take(30).collect::<String>();
        rows.push(json!([btn(
            group,
            &format!("✕ {short}"),
            &format!("rm.{id}.{rev}.{page}")
        )]));
    }
    let mut nav = vec![];
    if page > 0 {
        nav.push(btn(group, "←", &format!("page.{}", page - 1)));
    }
    if count > (page + 1) * PAGE {
        nav.push(btn(group, "→", &format!("page.{}", page + 1)));
    }
    if !nav.is_empty() {
        rows.push(json!(nav));
    }
    rows.push(json!([{"text":tr(cfg,"← Пересылки","← Forwards"),"callback_data":format!("s:{group}:action_forward")}]));
    json!({"text":body,"parse_mode":"HTML","protect_content":true,"reply_markup":{"inline_keyboard":rows}})
}

fn revision() -> String {
    format!("{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff)
}

impl App {
    pub(crate) async fn trusted_forward_button(
        &self,
        q: &Value,
        chat: &Value,
        op: &str,
        now: i64,
    ) -> Result<String> {
        let group = num(&chat["id"]);
        let uid = num(&q["from"]["id"]);
        let msg = &q["message"];
        let dm = msg["chat"]["id"] == uid && msg["chat"]["type"] == "private";
        let mut cfg = self.config(group)?;
        let key = pending(uid, uid);
        let mut updated = false;
        let page = if let Some(page) = op.strip_prefix("page.") {
            let at = page
                .parse::<usize>()
                .ok()
                .filter(|x| *x <= LIMIT / PAGE)
                .context(OLD)?;
            if !dm {
                self.api
                    .send(uid, list(chat, &cfg, at))
                    .await
                    .map_err(|_| {
                        anyhow::anyhow!("Сначала откройте личный чат с ботом и нажмите «Старт».")
                    })?;
                return Ok(tr(
                    &cfg,
                    "Список отправлен в личные сообщения.",
                    "I sent the list privately.",
                )
                .into());
            }
            at
        } else {
            ensure!(dm, "Откройте список в личном чате с ботом.");
            if op == "add" {
                ensure!(
                    total(&cfg) < LIMIT,
                    "В списке уже 100 каналов. Уберите один, чтобы добавить новый."
                );
                let prompt = tr(
                    &cfg,
                    "Перешлите сюда публикацию из канала с указанием источника. Я покажу название и ID перед добавлением. Ссылки и копии текста не подойдут.\n\nДля отмены — /cancel.",
                    "Forward a post with its source visible. I'll show the name and ID before adding it. Links and copied text won't work.\n\nUse /cancel to go back.",
                );
                self.api.send(uid, json!({"text":prompt})).await?;
                self.store.put(
                    &key,
                    &json!({"op":"trust","key":KEY,"chat":group}),
                    now + 600,
                )?;
                return Ok(String::new());
            }
            if let Some(token) = op.strip_prefix("ok.") {
                let state = self.store.get(&key, now)?;
                ensure!(
                    state["op"] == "trust"
                        && state["chat"] == group
                        && state["revision"] == token
                        && state["selection"].is_i64()
                        && state["selection"] == msg["message_id"],
                    OLD
                );
                let id = num(&state["id"]);
                ensure!(
                    id < 0 && total(&cfg) < LIMIT && cfg[KEY][id.to_string()].is_null(),
                    OLD
                );
                cfg[KEY][id.to_string()] = json!({"title":state["title"],"revision":token});
                ensure!(self.store.remove_state(&key, &state)?, OLD);
                updated = true;
                cfg[KEY]
                    .as_object()
                    .unwrap()
                    .keys()
                    .position(|k| k == &id.to_string())
                    .unwrap_or(0)
                    / PAGE
            } else if let Some(rest) = op.strip_prefix("rm.") {
                let mut parts = rest.split('.');
                let id = parts.next().context(OLD)?;
                let rev = parts.next().context(OLD)?;
                let at = parts
                    .next()
                    .and_then(|v| v.parse::<usize>().ok())
                    .context(OLD)?;
                ensure!(
                    parts.next().is_none()
                        && id.parse::<i64>().is_ok_and(|v| v < 0)
                        && !rev.is_empty()
                        && cfg[KEY][id]["revision"] == rev,
                    OLD
                );
                cfg[KEY].as_object_mut().context(OLD)?.remove(id);
                updated = true;
                at
            } else {
                anyhow::bail!(OLD)
            }
        };
        if updated {
            self.store.save(group, &cfg, now)?;
            self.settings_note(chat, &q["from"], &cfg, KEY, now).await;
        } else {
            let state = self.store.get(&key, now)?;
            if state["op"] == "trust"
                && state["chat"] == group
                && (state["selection"].is_null() || state["selection"] == msg["message_id"])
            {
                self.store.remove_state(&key, &state)?;
            }
        }
        let mut body = list(chat, &cfg, page);
        body.as_object_mut().unwrap().remove("protect_content");
        self.edit(msg, body).await?;
        Ok(String::new())
    }

    pub(crate) async fn trusted_forward_input(&self, m: &Value, now: i64) -> Result<bool> {
        let uid = num(&m["from"]["id"]);
        if uid <= 0 || m["chat"]["id"] != uid || m["chat"]["type"] != "private" {
            return Ok(false);
        }
        let key = pending(uid, uid);
        let state = self.store.get(&key, now)?;
        if state["op"] != "trust" {
            return Ok(false);
        }
        let group = num(&state["chat"]);
        let forwarded = [
            "forward_origin",
            "forward_from_chat",
            "forward_from",
            "forward_sender_name",
            "forward_date",
        ]
        .iter()
        .any(|f| !m[*f].is_null());
        if !forwarded {
            let cmd = commands::parse(&json!({"text":m["text"],"username":self.bot["username"]}));
            if !cmd.is_null() {
                self.store.remove_state(&key, &state)?;
                if cmd["name"] != "cancel" {
                    return Ok(false);
                }
                self.api
                    .send(uid, json!({"text":"Изменение отменено."}))
                    .await?;
                return Ok(true);
            }
        }
        if state["mediaGroup"].is_string() && state["mediaGroup"] == m["media_group_id"] {
            return Ok(true);
        }
        let chat = self.panel_chat(group, uid).await?;
        let cfg = self.config(group)?;
        let Some(channel) = channel_source(m) else {
            self.api.send(uid,json!({"text":tr(&cfg,"Не вижу канала-источника. Перешлите публикацию из самого канала или отправьте /cancel.","The source channel isn't visible. Forward a post from the channel or send /cancel.")})).await?;
            return Ok(true);
        };
        let id = num(&channel["id"]);
        if !cfg[KEY][id.to_string()].is_null() {
            self.api.send(uid,json!({"text":tr(&cfg,"Этот канал уже есть в списке. Пришлите другой или отправьте /cancel.","This channel is already allowed. Send a different one or /cancel.")})).await?;
            return Ok(true);
        }
        let mut name = text(&channel["title"])
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            .take(96)
            .collect::<String>();
        if name.trim().is_empty() {
            name = tr(&cfg, "Канал", "Channel").into();
        }
        let token = revision();
        let prompt = format!(
            "<b>{}</b>\n\n{} · <code>{id}</code>\n{} · {}",
            tr(
                &cfg,
                "Разрешить пересылки из этого канала?",
                "Allow forwards from this channel?"
            ),
            escape(&name),
            tr(&cfg, "Группа", "Group"),
            escape(text(&chat["title"]))
        );
        let rows = json!([[
            btn(
                group,
                tr(&cfg, "Разрешить", "Allow"),
                &format!("ok.{token}")
            ),
            btn(group, tr(&cfg, "Отмена", "Cancel"), "page.0")
        ]]);
        let sent=self.api.send(uid,json!({"text":prompt,"parse_mode":"HTML","protect_content":true,"reply_markup":{"inline_keyboard":rows}})).await?;
        let next = json!({"op":"trust","key":KEY,"chat":group,"revision":token,"id":id,"title":name,"selection":sent["message_id"],"mediaGroup":m["media_group_id"]});
        self.store.replace_state(&key, &state, &next, now + 180)?;
        Ok(true)
    }
}
