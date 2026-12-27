//! Multiple users share one preview, reason and duration. Execution checks each
//! target afresh, and a reserved cursor is never replayed after a restart.
use crate::{
    app::{App, Context, num, present, text},
    moderation::escape,
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tgmoderator::commands;

const STALE: &str = "Кнопка устарела. Отправьте команду заново.";
const USAGE: &str = "Укажите до 20 участников или каналов через запятую или пробел. Срок и причину отделите знаком |. Например, /mmute 123456, @user | 15м флуд.";
const RUN: &str = "multi-run:";

pub(crate) fn action(name: &str) -> Option<&'static str> {
    Some(match name {
        "multiban" => "ban",
        "multimute" => "mute",
        "multikick" => "kick",
        "multiunban" => "unban",
        "multiunmute" => "unmute",
        _ => return None,
    })
}

fn title(action: &str) -> &'static str {
    match action {
        "ban" => "🚷 Блокировка",
        "mute" => "🔇 Ограничение сообщений",
        "kick" => "👢 Исключение из группы",
        "unban" => "✅ Разблокировка",
        "unmute" => "🔊 Снятие мута",
        _ => "Модерация",
    }
}

fn expand_mentions(message: &Value, args: &str) -> Result<String> {
    let source = text(&message["text"]).trim_end();
    let Some(prefix) = source.strip_suffix(args) else {
        return Ok(args.to_owned());
    };
    let offset = prefix.encode_utf16().count() as i64;
    let ids = args.split_once('|').map_or(args, |(who, _)| who);
    let mut list = ids.encode_utf16().collect::<Vec<_>>();
    let mut ranges = vec![];
    for entity in message["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["type"] == "text_mention")
    {
        let start = num(&entity["offset"]) - offset;
        let length = num(&entity["length"]);
        let id = num(&entity["user"]["id"]);
        if start < 0 || start >= list.len() as i64 {
            continue;
        }
        ensure!(
            id > 0 && length > 0 && length <= list.len() as i64 - start,
            "{USAGE}"
        );
        ranges.push((start as usize, (start + length) as usize, id));
    }
    ranges.sort_unstable();
    let mut tail = list.len();
    let separator =
        |v: &u16| char::from_u32(*v as u32).is_some_and(|c| c.is_whitespace() || c == ',');
    for (from, to, id) in ranges.into_iter().rev() {
        ensure!(
            to <= tail
                && (from == 0 || separator(&list[from - 1]))
                && (to == list.len() || list.get(to).is_some_and(separator)),
            "{USAGE}"
        );
        list.splice(from..to, id.to_string().encode_utf16());
        tail = from;
    }
    Ok(String::from_utf16(&list)? + &args[ids.len()..])
}

fn parsed_tail(kind: &str, tail: &str) -> Result<(i64, String)> {
    if !matches!(kind, "ban" | "mute") {
        return Ok((0, tail.trim().chars().take(350).collect()));
    }
    let parsed = commands::parse(&json!({"text":format!("/{kind} 1 {}",tail.trim())}));
    ensure!(
        parsed["invalidDuration"] == false,
        "Укажите срок от 30 секунд до 365 дней."
    );
    Ok((
        num(&parsed["seconds"]),
        text(&parsed["reason"]).chars().take(350).collect(),
    ))
}

fn handle(raw: &str) -> Option<&str> {
    let raw = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    let name = raw
        .strip_prefix("t.me/")
        .or_else(|| raw.strip_prefix("telegram.me/"))
        .unwrap_or(raw)
        .trim_end_matches('/');
    let name = name.strip_prefix('@').unwrap_or(name);
    (!name.is_empty()
        && name.len() <= 32
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
    .then_some(name)
}

fn preview(state: &Value, subtitle: &str, phase: &str) -> Value {
    let nonce = text(&state["nonce"]);
    let mut lines = vec![
        format!("<b>{}</b>", title(text(&state["action"]))),
        escape(subtitle),
    ];
    let targets = state["targets"].as_array().unwrap();
    let duration = num(&state["seconds"]);
    if matches!(text(&state["action"]), "mute" | "ban") {
        let scope = if duration == 0 {
            "бессрочно".into()
        } else if duration % 3600 == 0 {
            format!("{} ч", duration / 3600)
        } else if duration % 60 == 0 {
            format!("{} мин", duration / 60)
        } else {
            format!("{duration} сек")
        };
        lines.push(format!("• <b>Срок:</b> {scope}"));
    }
    if !text(&state["reason"]).is_empty() {
        lines.push(format!(
            "• <b>Причина:</b> {}",
            escape(text(&state["reason"]))
        ));
    }
    if targets.iter().any(|t| t["channel"] == true) {
        lines.push(crate::sender_chats::impact(text(&state["action"]), duration).into());
    }
    let cursor = num(&state["cursor"]) as usize;
    lines.push(format!("\nОбработано {cursor} из {}", targets.len()));
    for (n, item) in targets.iter().enumerate() {
        let id = num(&item["id"]);
        let alias = text(&item["name"]);
        let status = state["results"][n].as_str().unwrap_or("▫️");
        let label = if item["channel"] == true {
            let short = text(&item["title"]).chars().take(32).collect::<String>();
            format!("📢 {} [<code>{id}</code>]", escape(&short))
        } else if alias.is_empty() {
            format!("<code>{id}</code>")
        } else {
            format!("@{alias} [<code>{id}</code>]")
        };
        lines.push(format!("{status} {label}"));
    }
    let rows = match phase {
        "confirm" => {
            json!([[{"text":"✅ Подтвердить","style":"danger","callback_data":format!("multi:{nonce}:confirm")},
            {"text":"Отмена","callback_data":format!("multi:{nonce}:cancel")}]])
        }
        "running" => {
            json!([[{"text":"⏹ Остановить","callback_data":format!("multi:{nonce}:stop")}]])
        }
        _ => json!([]),
    };
    json!({"text":lines.join("\n"),"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows},"link_preview_options":{"is_disabled":true}})
}

impl Context<'_> {
    pub(crate) async fn multi_command(&self, cmd: &Value) -> Result<()> {
        let name = text(&cmd["name"]);
        let Some(kind) = action(name) else {
            bail!("{USAGE}")
        };
        self.require_authority(kind).await?;
        ensure!(self.allowed(name), "Нельзя использовать эту команду.");
        let args = expand_mentions(self.message, text(&cmd["args"]))?;
        let (list, tail) = args.split_once('|').unwrap_or((&args, ""));
        let (seconds, reason) = parsed_tail(kind, tail)?;
        let mut targets = vec![];
        let mut seen = BTreeSet::new();
        for token in list
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
        {
            let raw = token.strip_prefix("tg://user?id=").unwrap_or(token);
            if token.starts_with('-') || (raw == token && !raw.bytes().all(|c| c.is_ascii_digit()))
            {
                let key = if token.starts_with('-') {
                    token.to_string()
                } else {
                    format!("@{}", handle(token).ok_or_else(|| anyhow::anyhow!(USAGE))?)
                };
                if let Some(item) = self.known_sender(&key)? {
                    if seen.insert(num(&item["id"])) {
                        targets.push(item);
                    }
                    ensure!(targets.len() <= 20, "{USAGE}");
                    continue;
                }
            }
            let (id, username) = if raw.bytes().all(|c| c.is_ascii_digit()) {
                (raw.parse::<i64>().unwrap_or_default(), String::new())
            } else {
                let Some(alias) = handle(token) else {
                    bail!("{USAGE}")
                };
                let id = num(&self.store.by_username(self.group(), alias)?["id"]);
                ensure!(
                    id > 0,
                    "Укажите ID вместо @{alias}. Бот ещё не знает этого имени в группе."
                );
                (id, alias.to_ascii_lowercase())
            };
            ensure!(
                id > 0 && id < (1_i64 << 52) && id != self.actor() && id != num(&self.bot["id"]),
                "{USAGE}"
            );
            if seen.insert(id) {
                targets.push(json!({"id":id,"name":username}));
            }
            ensure!(targets.len() <= 20, "{USAGE}");
        }
        ensure!(!targets.is_empty(), "{USAGE}");
        if targets.iter().any(|t| t["channel"] != true) {
            crate::moderation::check_group_action(text(&self.chat["type"]), kind, seconds)?;
        }
        let nonce = format!("{:032x}", rand::random::<u128>());
        let mut state = json!({"name":name,"action":kind,"group":self.group(),"actor":self.actor(),"targets":targets,
            "seconds":seconds,"reason":reason,"nonce":nonce,"cursor":0,"results":[]});
        let view = preview(
            &state,
            "Проверьте список. На подтверждение есть две минуты.",
            "confirm",
        );
        let msg = self.send(text(&view["text"]), view.clone()).await?;
        ensure!(
            msg["chat"]["id"] == self.group() && num(&msg["message_id"]) > 0,
            "{STALE}"
        );
        state["mid"] = msg["message_id"].clone();
        self.store
            .put(&format!("multi:{nonce}"), &state, self.now + 120)?;
        Ok(())
    }
}

fn source(state: &Value) -> Value {
    json!({"chat":{"id":state["group"]},"message_id":state["mid"]})
}

impl App {
    async fn multi_rights(&self, state: &Value, now: i64) -> Result<String> {
        let group = num(&state["group"]);
        let actor = num(&state["actor"]);
        let command = text(&state["name"]);
        let kind = text(&state["action"]);
        ensure!(
            group < 0 && actor > 0 && action(command) == Some(kind),
            "{STALE}"
        );
        let role = self.role(group, actor).await?;
        let config = self.config(group)?;
        let chat = json!({"id":group});
        let who = json!({"id":actor});
        let ctx = self.context(&chat, &who, &Value::Null, &config, &role, now);
        ensure!(ctx.allowed(command), "Нельзя использовать эту команду.");
        ctx.require_authority(kind).await?;
        Ok(role)
    }

    pub(crate) async fn multi_callback(&self, q: &Value, now: i64) -> Result<String> {
        let (token, op) = text(&q["data"])
            .strip_prefix("multi:")
            .and_then(|s| s.split_once(':'))
            .unwrap_or_default();
        ensure!(
            token.len() == 32
                && token.bytes().all(|c| c.is_ascii_hexdigit())
                && matches!(op, "confirm" | "cancel" | "stop"),
            "{STALE}"
        );
        let key = if op == "stop" {
            format!("{RUN}{token}")
        } else {
            format!("multi:{token}")
        };
        let mut state = self.store.get(&key, if op == "stop" { 0 } else { now })?;
        let m = &q["message"];
        ensure!(
            state["nonce"] == token
                && state["group"] == m["chat"]["id"]
                && state["mid"] == m["message_id"]
                && state["actor"] == q["from"]["id"]
                && m["from"]["id"] == self.bot["id"],
            "{STALE}"
        );
        if op == "stop" {
            state["stop"] = json!(true);
            self.store.put(&key, &state, now)?;
            return Ok("Остановка запрошена.".into());
        }
        if op == "confirm" {
            self.multi_rights(&state, now).await?;
        }
        ensure!(self.store.consume_preview(&key, &state, now)?, "{STALE}");
        if op == "cancel" {
            self.edit(m, preview(&state, "Действие отменено.", "done"))
                .await?;
        } else {
            state["deadline"] = json!(now + 300);
            self.edit(m, preview(&state, "Проверяю участников…", "running"))
                .await?;
            self.store.put(&format!("{RUN}{token}"), &state, now)?;
        }
        Ok(String::new())
    }

    async fn multi_one(
        &self,
        state: &Value,
        item: &Value,
        role: &str,
        now: i64,
    ) -> Result<&'static str> {
        let id = num(&item["id"]);
        let group = num(&state["group"]);
        let actor = num(&state["actor"]);
        let kind = text(&state["action"]);
        if id < 0 && item["channel"] == true && id != group {
            let cfg = self.config(group)?;
            let chat = json!({"id":group});
            let who = json!({"id":actor});
            let ctx = self.context(&chat, &who, &Value::Null, &cfg, role, now);
            let key = format!("{RUN}{}", text(&state["nonce"]));
            ctx.apply_sender(
                item,
                kind,
                num(&state["seconds"]),
                text(&state["reason"]),
                false,
                Some(&key),
            )
            .await?;
            return Ok("✅");
        }
        let local = self.store.member(group, id)?;
        if id <= 0
            || id == actor
            || self.bot["id"] == id
            || !matches!(text(&local["role"]), "" | "user" | "free")
        {
            return Ok("🛡 защищён");
        }
        if !self
            .store
            .get(&format!("captcha:{group}:{id}"), 0)?
            .is_null()
        {
            return Ok("🧩 на проверке");
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        let username = text(&item["name"]);
        if live["user"]["id"] != id
            || (!username.is_empty()
                && !username.eq_ignore_ascii_case(text(&live["user"]["username"])))
        {
            return Ok("⚠️ имя изменилось");
        }
        if matches!(text(&live["status"]), "administrator" | "creator") {
            return Ok("🛡 администратор");
        }
        let eligible = match kind {
            "mute" | "kick" => present(&live),
            "unmute" => {
                live["status"] == "restricted"
                    && present(&live)
                    && live["can_send_messages"] == false
            }
            "unban" => live["status"] == "kicked",
            "ban" => live["status"] != "kicked",
            _ => false,
        };
        if !eligible {
            return Ok("➖ пропущен");
        }
        let key = format!("{RUN}{}", text(&state["nonce"]));
        if self.store.get(&key, 0)?["stop"] == true {
            return Ok("➖ пропущен");
        }
        let cfg = self.config(group)?;
        let chat = json!({"id":group});
        let who = json!({"id":actor});
        let ctx = self.context(&chat, &who, &Value::Null, &cfg, role, now);
        ctx.punish(id, kind, num(&state["seconds"]), text(&state["reason"]))
            .await?;
        Ok("✅")
    }

    async fn multi_finish(&self, key: &str, state: &Value, status: &str) -> Result<()> {
        self.store.remove(key)?;
        self.edit(&source(state), preview(state, status, "done"))
            .await
    }

    pub(crate) async fn multi_step(&self, now: i64) -> Result<()> {
        self.store.expire_roles(now)?;
        let Some((key, mut state)) = self.store.due(RUN, now)?.into_iter().next() else {
            return Ok(());
        };
        let count = state["targets"].as_array().map_or(0, Vec::len);
        let cursor = num(&state["cursor"]) as usize;
        ensure!(
            count > 0
                && count <= 20
                && cursor <= count
                && key == format!("{RUN}{}", text(&state["nonce"])),
            "{STALE}"
        );
        if state["stop"] == true || now >= num(&state["deadline"]) {
            return self
                .multi_finish(&key, &state, "Выполнение остановлено.")
                .await;
        }
        if cursor == count {
            return self.multi_finish(&key, &state, "Готово.").await;
        }
        let Ok(role) = self.multi_rights(&state, now).await else {
            return self
                .multi_finish(
                    &key,
                    &state,
                    "Не удалось подтвердить права. Выполнение остановлено.",
                )
                .await;
        };
        // Commit the cursor before changing Telegram state. After a crash the
        // ambiguous item stays marked unknown instead of being applied twice.
        if self.store.get(&key, 0)? != state {
            return Ok(());
        }
        state["cursor"] = json!(cursor + 1);
        state["results"]
            .as_array_mut()
            .unwrap()
            .push(json!("❔ нет ответа"));
        self.store.put(&key, &state, now + 60)?;
        let result = self
            .multi_one(&state, &state["targets"][cursor], &role, now)
            .await
            .unwrap_or("⚠️ ошибка");
        let fresh = self.store.get(&key, 0)?;
        if fresh["nonce"] != state["nonce"] {
            return Ok(());
        }
        state["results"][cursor] = json!(result);
        if fresh["stop"] == true {
            return self
                .multi_finish(&key, &state, "Выполнение остановлено.")
                .await;
        }
        if cursor + 1 == count {
            return self.multi_finish(&key, &state, "Готово.").await;
        }
        self.store.put(&key, &state, now + 1)?;
        if (cursor + 1).is_multiple_of(4) {
            let _ = self
                .edit(
                    &source(&state),
                    preview(&state, "Проверяю участников…", "running"),
                )
                .await;
        }
        Ok(())
    }

    pub(crate) async fn multi_loop(&self, stop: &crate::Stop) -> Result<()> {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _=stop.wait()=>return Ok(()),
                _=tick.tick()=>{}
            }
            let now = chrono::Utc::now().timestamp();
            let (moderation, publication, lists) = tokio::join!(
                self.multi_step(now),
                self.post_step(now),
                self.instant_step(now)
            );
            if let Err(error) = lists {
                eprintln!("Общий чёрный список: {error}");
            }
            if let Err(error) = moderation {
                eprintln!("Групповая команда: {error}");
            }
            if let Err(error) = publication {
                eprintln!("Публикация в группах: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_mentions_are_replaced_only_before_the_reason() -> Result<()> {
        let input = json!({"text":"/mmute 🙋 Артём, 43 | 2ч x","entities":[{"type":"text_mention","offset":7,"length":8,"user":{"id":42}}]});
        assert_eq!(
            expand_mentions(&input, "🙋 Артём, 43 | 2ч x")?,
            "42, 43 | 2ч x"
        );
        assert_eq!(parsed_tail("mute", "2 часа спам")?, (7200, "спам".into()));
        assert!(parsed_tail("ban", "12x реклама").is_err());
        assert_eq!(handle("https://t.me/Test_1"), Some("Test_1"));
        assert!(handle("t.me/demo/12").is_none());
        Ok(())
    }
}
