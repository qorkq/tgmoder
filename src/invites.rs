//! Only additional invite links may be created or revoked here. The bot's
//! primary invite and links issued by other administrators are never touched.
use crate::{
    api::Api,
    app::{App, Context, num, text},
    audit::Event,
    moderation::{escape, timestamp},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::fmt::Write;
use tgmoderator::commands;

const STALE: &str = "Кнопка устарела. Откройте /link ещё раз.";
const USAGE: &str =
    "Укажите срок и лимит, например /link 2ч 5, либо включите заявки командой /link 1д заявка.";
const TITLE: &str = "<b>Приглашение в группу</b>";
const TTL: i64 = 600;
const LIMITS: &[(i64, &str)] = &[
    (1, "1"),
    (5, "5"),
    (10, "10"),
    (25, "25"),
    (50, "50"),
    (100, "100"),
];
const TIMES: &[(i64, &str)] = &[
    (1800, "30 минут"),
    (3600, "1 час"),
    (21600, "6 часов"),
    (86400, "1 день"),
    (604800, "7 дней"),
    (2592000, "30 дней"),
];

fn token() -> String {
    format!("{:024x}", rand::random::<u128>() >> 32)
}

fn key(chat: i64, mid: i64) -> String {
    format!("invite:{chat}:{mid}")
}

fn count(raw: &str) -> Option<i64> {
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<i64>().ok().filter(|n| (1..=99999).contains(n))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 32 && !name.chars().any(char::is_control)
}

fn draft(actor: i64, raw: &str) -> Option<Value> {
    let (params, title) = match raw.split_once('|') {
        Some((params, name)) if valid_name(name.trim()) => (params, Some(name.trim())),
        Some(_) => return None,
        None => (raw, None),
    };
    let mut limit = None;
    let mut secs = 0u32;
    let mut units = std::collections::BTreeSet::new();
    let mut approval = false;
    let mut words = params.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let lower = word.to_lowercase();
        if matches!(lower.as_str(), "заявка" | "заявки" | "approval" | "request") {
            if approval {
                return None;
            }
            approval = true;
            continue;
        }
        let mut rest = word;
        while !rest.is_empty() {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let amount = rest[..digits].parse::<u32>().ok().filter(|n| *n > 0)?;
            rest = &rest[digits..];
            let end = rest
                .find(|c: char| !c.is_alphabetic())
                .unwrap_or(rest.len());
            let mut unit = &rest[..end];
            rest = &rest[end..];
            let is_limit = |token: &str| {
                matches!(
                    token.to_lowercase().as_str(),
                    "i" | "invite"
                        | "invites"
                        | "приглашение"
                        | "приглашения"
                        | "приглашений"
                        | "пригл"
                )
            };
            if unit.is_empty()
                && rest.is_empty()
                && words
                    .peek()
                    .is_some_and(|s| is_limit(s) || commands::duration_unit(s).is_some())
            {
                unit = words.next()?;
            }
            if unit.is_empty() || is_limit(unit) {
                if !rest.is_empty() || limit.is_some() || amount > 99999 {
                    return None;
                }
                limit = Some(amount);
            } else {
                let factor = commands::duration_unit(unit)?;
                if !units.insert(factor) {
                    return None;
                }
                secs = secs.checked_add(amount.checked_mul(factor)?)?;
            }
        }
    }
    if approval && limit.is_some() || (secs != 0 && !(30..=31536000).contains(&secs)) {
        return None;
    }
    Some(
        json!({"actor":actor,"ttl":secs,"limit":limit.unwrap_or(0),"approval":approval,"name":title,"phase":"draft","nonce":token()}),
    )
}

fn display_url(chat: &Value, cfg: &Value) -> Option<String> {
    let configured = text(&cfg["link"]);
    if !configured.is_empty() {
        return Some(configured.to_owned());
    }
    let username = chat["username"].as_str()?;
    (!username.is_empty()
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then(|| format!("https://t.me/{username}"))
}

fn invite_link(raw: &str) -> bool {
    raw.strip_prefix("https://t.me/+")
        .or_else(|| raw.strip_prefix("https://t.me/joinchat/"))
        .is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

fn screen(s: &Value, now: i64, zone: i64) -> Value {
    let nonce = text(&s["nonce"]);
    let button = |label: &str, op: &str| json!({"text":label,"callback_data":format!("invite:{nonce}:{op}")});
    let mut body = TITLE.to_owned();
    let mut rows = vec![];
    let limit = num(&s["limit"]);
    let ttl = num(&s["ttl"]);
    let approval = s["approval"] == true;
    let active = matches!(text(&s["phase"]), "live" | "confirm");
    if active {
        let _ = write!(body, "\n<code>{}</code>", escape(text(&s["url"])));
    }
    if let Some(name) = s["name"].as_str() {
        let _ = write!(body, "\nНазвание  <b>{}</b>", escape(name));
    }
    if limit > 0 {
        let _ = write!(body, "\nЛимит участников  <b>{limit}</b>");
    }
    if ttl > 0 {
        if active {
            let at = s["until"].as_i64().unwrap_or(now + ttl);
            let _ = write!(body, "\nДействует до {}", timestamp(at, zone));
        } else {
            let duration = crate::entry_policy::duration(ttl, false);
            let _ = write!(body, "\nСрок после создания  <b>{duration}</b>");
        }
    } else {
        body.push_str("\nСрок действия  <b>без ограничений</b>");
    }
    let kind = if approval {
        "по заявке"
    } else {
        "сразу по ссылке"
    };
    let _ = write!(body, "\nВход  <b>{kind}</b>");
    match text(&s["phase"]) {
        "live" => {
            rows.push(json!([{"text":"📋 Скопировать ссылку","copy_text":{"text":s["url"]}}]));
            rows.push(json!([button("🚫 Отозвать ссылку", "ask")]));
        }
        "confirm" => {
            body.push_str(
                "\n\nОтозвать приглашение? По этой ссылке больше нельзя будет вступить в группу.",
            );
            let mut yes = button("Отозвать", "revoke");
            yes["style"] = json!("danger");
            rows.push(json!([button("🔙 Назад", "keep"), yes]));
        }
        "name" => {
            body.push_str("\n\nНазвание помогает отличить приглашение в настройках Telegram. В этой группе его также увидят в карточке ссылки.");
            rows.push(json!([button("✏️ Ввести название", "custom")]));
            if s["name"].is_string() {
                rows.push(json!([button("Убрать название", "clear")]))
            }
            rows.push(json!([button("🔙 Назад", "back")]));
        }
        "limit" | "ttl" => {
            let is_time = s["phase"] == "ttl";
            body.push_str(if is_time {
                "\n\nВыберите срок действия. Отсчёт начнётся после создания ссылки."
            } else {
                "\n\nСколько участников одновременно могут состоять в группе по этой ссылке?"
            });
            let choices = if is_time { TIMES } else { LIMITS };
            for pair in choices.chunks(3) {
                let options = pair
                    .iter()
                    .map(|(n, label)| button(label, &format!("pick.{n}")))
                    .collect::<Vec<_>>();
                rows.push(json!(options));
            }
            rows.push(json!([button(
                if is_time {
                    "✏️ Указать срок"
                } else {
                    "✏️ Указать число"
                },
                "custom"
            )]));
            rows.push(json!([button(
                if is_time {
                    "Бессрочно"
                } else {
                    "Без ограничений"
                },
                "pick.0"
            )]));
            rows.push(json!([button("🔙 Назад", "back")]));
        }
        _ => {
            rows.push(json!([
                button("👥 Лимит участников", "limit"),
                button("⏱ Срок действия", "ttl")
            ]));
            rows.push(json!([button(
                if approval {
                    "📬 Вход по заявке · да"
                } else {
                    "📬 Вход по заявке · нет"
                },
                "approval"
            )]));
            rows.push(json!([button("🏷 Название", "name")]));
            rows.push(json!([
                button("❌ Отмена", "cancel"),
                button("✅ Создать ссылку", "create")
            ]));
        }
    }
    json!({"text":body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true},"reply_markup":{"inline_keyboard":rows}})
}

async fn rights(api: &Api, chat: i64, id: i64) -> Result<bool> {
    let member = api
        .call("getChatMember", json!({"chat_id":chat,"user_id":id}))
        .await?;
    Ok(member["user"]["id"] == id
        && (member["status"] == "creator"
            || (member["status"] == "administrator" && member["can_invite_users"] == true)))
}

impl Context<'_> {
    pub(crate) async fn link_command(&self, args: &str) -> Result<()> {
        let group = self.group();
        let actor = self.actor();
        let manages = matches!(self.role, "owner" | "admin")
            && actor > 0
            && rights(self.api, group, actor).await?;
        let configured = display_url(self.chat, self.config);
        if !manages {
            if !args.is_empty() {
                self.send(
                    "Нельзя создавать ссылки без права приглашать участников.",
                    json!({}),
                )
                .await?;
                return Ok(());
            }
            let throttle = format!("link-cooldown:{group}");
            if !self.store.get(&throttle, self.now)?.is_null() {
                return Ok(());
            }
            self.send(
                configured.as_deref().unwrap_or(
                    "Ссылка не задана. Попросите администратора указать её в /settings.",
                ),
                json!({"link_preview_options":{"is_disabled":true}}),
            )
            .await?;
            self.store.put(&throttle, &json!(true), self.now + 30)?;
            return Ok(());
        }
        if !rights(self.api, group, num(&self.bot["id"])).await? {
            let mut msg =
                "Дайте боту право приглашать пользователей, чтобы создавать ссылки.".to_string();
            if let Some(url) = configured {
                let _ = write!(msg, "\n{url}");
            }
            self.send(&msg, json!({"link_preview_options":{"is_disabled":true}}))
                .await?;
            return Ok(());
        }
        let Some(state) = draft(actor, args) else {
            self.send(USAGE, json!({})).await?;
            return Ok(());
        };
        let mut payload = screen(&state, self.now, num(&self.config["timezone"]));
        let content = payload["text"].take();
        let sent = self.send(text(&content), payload).await?;
        let mid = num(&sent["message_id"]);
        ensure!(
            mid > 0 && sent["chat"]["id"] == group,
            "Telegram не вернул сообщение с настройками ссылки."
        );
        self.store.put(&key(group, mid), &state, self.now + TTL)
    }
}

fn create_params(chat: i64, s: &Value, now: i64) -> Result<Value> {
    let mut params =
        json!({"chat_id":chat,"name":"Ссылка группы","creates_join_request":s["approval"]==true});
    if let Some(name) = s["name"].as_str() {
        ensure!(valid_name(name), "{USAGE}");
        params["name"] = json!(name);
    }
    let limit = num(&s["limit"]);
    let ttl = num(&s["ttl"]);
    ensure!(
        (0..=99999).contains(&limit)
            && (limit == 0 || s["approval"] != true)
            && (ttl == 0 || (30..=31536000).contains(&ttl)),
        "{USAGE}"
    );
    if limit > 0 {
        params["member_limit"] = json!(limit);
    }
    if ttl > 0 {
        params["expire_date"] = json!(now + ttl);
    }
    Ok(params)
}

impl App {
    async fn check_invite(&self, group: i64, actor: i64, s: &Value) -> Result<Value> {
        ensure!(
            group < 0 && actor > 0 && s["actor"] == actor,
            "Эта кнопка доступна только автору команды /link."
        );
        let cfg = self.config(group)?;
        ensure!(
            matches!(text(&s["phase"]), "live" | "confirm") || cfg["accessLink"] != "off",
            "Нельзя создавать ссылки. Команда /link отключена."
        );
        ensure!(
            rights(&self.api, group, actor).await?,
            "Нельзя менять ссылки без права приглашать пользователей."
        );
        ensure!(
            rights(&self.api, group, num(&self.bot["id"])).await?,
            "Дайте боту право приглашать пользователей."
        );
        Ok(cfg)
    }

    async fn redraw_invite(
        &self,
        m: &Value,
        old: &Value,
        mut s: Value,
        zone: i64,
        now: i64,
    ) -> Result<()> {
        let k = key(num(&m["chat"]["id"]), num(&m["message_id"]));
        s["nonce"] = json!(token());
        let exp = s["until"].as_i64().unwrap_or(now + TTL);
        ensure!(self.store.replace_state(&k, old, &s, exp)?, "{STALE}");
        if let Err(e) = self.edit(m, screen(&s, now, zone)).await {
            self.store.replace_state(&k, &s, old, exp)?;
            return Err(e);
        }
        Ok(())
    }

    async fn issue_invite(&self, q: &Value, s: &Value, cfg: &Value, now: i64) -> Result<String> {
        let m = &q["message"];
        let id = num(&m["chat"]["id"]);
        let k = key(id, num(&m["message_id"]));
        let params = create_params(id, s, now)?;
        // Reserve before the network request. Never repeat an ambiguous creation
        // on redelivery of a callback, even after a process restart.
        let reserved = json!({"phase":"creating"});
        ensure!(
            self.store.replace_state(&k, s, &reserved, now + TTL)?,
            "{STALE}"
        );
        let data = match self.api.call("createChatInviteLink", params.clone()).await {
            Ok(data) => data,
            Err(e) => {
                self.edit(m,json!({"text":"Telegram не подтвердил создание ссылки. Проверьте приглашения группы перед новой попыткой."})).await?;
                return Err(e);
            }
        };
        let url = text(&data["invite_link"]);
        ensure!(
            invite_link(url)
                && data["creator"]["id"] == self.bot["id"]
                && data["is_primary"] == false
                && data["is_revoked"] == false,
            "Telegram не вернул дополнительную ссылку."
        );
        let until = num(&params["expire_date"]);
        let mut live = s.clone();
        live["nonce"] = json!(token());
        live["phase"] = json!("live");
        live["url"] = json!(url);
        live["until"] = json!(until);
        let valid = data["creates_join_request"] == params["creates_join_request"]
            && num(&data["member_limit"]) == num(&params["member_limit"])
            && num(&data["expire_date"]) == until;
        let displayed = async {
            ensure!(valid, "Telegram вернул ссылку с другими ограничениями.");
            ensure!(
                self.store.replace_state(&k, &reserved, &live, until)?,
                "{STALE}"
            );
            self.edit(m, screen(&live, now, num(&cfg["timezone"])))
                .await
        }
        .await;
        if let Err(e) = displayed {
            // A link whose limits or delivery cannot be verified must not stay active.
            if self
                .api
                .call(
                    "revokeChatInviteLink",
                    json!({"chat_id":id,"invite_link":url}),
                )
                .await
                .is_ok()
            {
                self.store.remove(&k)?;
            } else {
                eprintln!("Не удалось отозвать недоставленное приглашение в группе {id}.");
            }
            return Err(e);
        }
        self.context(&m["chat"], &q["from"], m, cfg, "admin", now)
            .event(
                Event::Permissions,
                &format!(
                    "Создана дополнительная ссылка. Администратор {}",
                    num(&q["from"]["id"])
                ),
            )
            .await;
        Ok("Ссылка создана.".into())
    }

    pub(crate) async fn invite_callback(&self, q: &Value, now: i64) -> Result<String> {
        let m = &q["message"];
        let group = num(&m["chat"]["id"]);
        let mid = num(&m["message_id"]);
        let uid = num(&q["from"]["id"]);
        let k = key(group, mid);
        let old = self.store.get(&k, now)?;
        let Some((nonce, op)) = text(&q["data"])
            .strip_prefix("invite:")
            .and_then(|v| v.split_once(':'))
        else {
            bail!("{STALE}")
        };
        ensure!(
            mid > 0 && group < 0 && nonce.len() == 24 && old["nonce"] == nonce,
            "{STALE}"
        );
        let cfg = self.check_invite(group, uid, &old).await?;
        let mut s = old.clone();
        let phase = text(&old["phase"]);
        let mut notice = String::new();
        match (phase, op) {
            ("draft", "cancel") => {
                ensure!(self.store.remove_state(&k, &old)?, "{STALE}");
                self.edit(m, json!({"text":"Создание ссылки отменено."}))
                    .await?;
                return Ok(notice);
            }
            ("draft", "approval") => {
                s["approval"] = json!(old["approval"] != true);
                if s["approval"] == true && num(&s["limit"]) > 0 {
                    s["limit"] = json!(0);
                    notice =
                        "Лимит снят. В режиме одобрения Telegram не ограничивает число вступлений."
                            .into();
                }
            }
            ("draft", "limit") if s["approval"] == true => {
                return Ok("Сначала отключите режим одобрения.".into());
            }
            ("draft", "limit" | "ttl" | "name") => s["phase"] = json!(op),
            ("name", "clear") => {
                s["name"] = Value::Null;
                s["phase"] = json!("draft");
            }
            ("draft", "create") => return self.issue_invite(q, &s, &cfg, now).await,
            ("limit" | "ttl" | "name", "back") => s["phase"] = json!("draft"),
            ("limit" | "ttl" | "name", "custom") => {
                let prompt = if phase == "name" {
                    "Ответьте названием приглашения в одну строку, до 32 символов. Для отмены — /cancel."
                } else if phase == "limit" {
                    "Ответьте числом от 1 до 99 999. Для отмены — /cancel."
                } else {
                    "Укажите срок от 30 секунд до 365 дней в ответ на это сообщение. Например, 2ч 30м. Для отмены — /cancel."
                };
                let mut payload = json!({"text":prompt,"reply_markup":{"force_reply":true},"reply_parameters":{"message_id":mid}});
                if m["is_topic_message"] == true {
                    payload["message_thread_id"] = m["message_thread_id"].clone();
                }
                let sent = self.api.send(group, payload).await?;
                let reply = num(&sent["message_id"]);
                ensure!(reply > 0 && sent["chat"]["id"] == group, "{STALE}");
                self.store.put(
                    &format!("invite-input:{group}:{uid}"),
                    &json!({"message":mid,"reply":reply,"nonce":nonce}),
                    now + 180,
                )?;
                return Ok(notice);
            }
            ("limit" | "ttl", value) if value.starts_with("pick.") => {
                let choice = value[5..].parse::<i64>()?;
                let allowed = if phase == "limit" { LIMITS } else { TIMES };
                ensure!(
                    choice == 0 || allowed.iter().any(|(n, _)| *n == choice),
                    "{STALE}"
                );
                s[phase] = json!(choice);
                s["phase"] = json!("draft");
            }
            ("live", "ask") => s["phase"] = json!("confirm"),
            ("confirm", "keep") => s["phase"] = json!("live"),
            ("confirm", "revoke") => {
                self.revoke_issued(q, mid, &old, &cfg, now).await?;
                self.edit(m, json!({"text":"🚫 Ссылка отозвана."})).await?;
                return Ok(notice);
            }
            _ => bail!("{STALE}"),
        }
        self.redraw_invite(m, &old, s, num(&cfg["timezone"]), now)
            .await?;
        Ok(notice)
    }

    pub(crate) async fn invite_input(&self, m: &Value, now: i64) -> Result<bool> {
        let group = num(&m["chat"]["id"]);
        let uid = num(&m["from"]["id"]);
        let reply = &m["reply_to_message"];
        if group >= 0 || uid <= 0 || reply["from"]["id"] != self.bot["id"] || !m["text"].is_string()
        {
            return Ok(false);
        }
        let input = format!("invite-input:{group}:{uid}");
        let pending = self.store.get(&input, now)?;
        if pending.is_null() || pending["reply"] != reply["message_id"] {
            return Ok(false);
        }
        let mid = num(&pending["message"]);
        let old = self.store.get(&key(group, mid), now)?;
        let phase = text(&old["phase"]);
        if old["nonce"] != pending["nonce"] || !matches!(phase, "ttl" | "limit" | "name") {
            self.store.remove_state(&input, &pending)?;
            return Ok(false);
        }
        let cfg = self.check_invite(group, uid, &old).await?;
        let raw = text(&m["text"]).trim();
        if commands::parse(&json!({"text":raw,"username":self.bot["username"]}))["name"] == "cancel"
        {
            self.store.remove_state(&input, &pending)?;
            return Ok(true);
        }
        let value = match phase {
            "limit" => count(raw).map(Value::from),
            "name" => valid_name(raw).then(|| json!(raw)),
            _ => commands::duration_seconds(raw)
                .filter(|n| *n > 0)
                .map(Value::from),
        };
        let Some(n) = value else {
            let error = if phase == "name" {
                "Укажите название в одну строку длиной до 32 символов."
            } else if phase == "limit" {
                "Укажите целое число от 1 до 99 999 в ответ на запрос."
            } else {
                "Укажите срок в ответ на запрос, например 2ч 30м."
            };
            self.api
                .send(
                    group,
                    json!({"text":error,"reply_parameters":{"message_id":pending["reply"]}}),
                )
                .await?;
            return Ok(true);
        };
        let mut s = old.clone();
        s[phase] = n;
        s["phase"] = json!("draft");
        let target = json!({"chat":m["chat"],"message_id":mid});
        self.redraw_invite(&target, &old, s, num(&cfg["timezone"]), now)
            .await?;
        self.store.remove_state(&input, &pending)?;
        Ok(true)
    }
}

// The typed /unlink command and the editor resolve to the same stored receipt.
// The link itself never appears in callback data, logs, or the confirmation.
impl Context<'_> {
    pub(crate) async fn unlink_command(&self, raw: &str) -> Result<()> {
        let group = self.group();
        let actor = self.actor();
        ensure!(
            group < 0
                && actor > 0
                && matches!(self.role, "owner" | "admin")
                && rights(self.api, group, actor).await?,
            "Нельзя отзывать ссылки без права приглашать участников."
        );
        let reply = &self.message["reply_to_message"];
        let mid = if raw.trim().is_empty() && reply["from"]["id"] == self.bot["id"] {
            reply["message_id"].as_i64().filter(|id| *id > 0)
        } else if invite_link(raw.trim()) {
            self.store.issued_invite(group, raw.trim(), self.now)?
        } else {
            None
        };
        let source = self.store.get(&key(group, mid.unwrap_or(0)), self.now)?;
        if mid.is_none()
            || !matches!(text(&source["phase"]), "live" | "confirm")
            || !invite_link(text(&source["url"]))
        {
            self.send("Укажите ссылку, созданную ботом в этой группе, или ответьте на её карточку командой /unlink.",json!({})).await?;
            return Ok(());
        }
        let code = token();
        let label = source["name"]
            .as_str()
            .map(|name| format!(" «{}»", escape(name)))
            .unwrap_or_default();
        let sent=self.send(&format!("🚫 <b>Отозвать приглашение{label}?</b>\n\nПо этой ссылке больше нельзя будет войти в группу. Подтвердите в течение двух минут."),
            json!({"parse_mode":"HTML","reply_parameters":{"message_id":self.message["message_id"]},"reply_markup":{"inline_keyboard":[[
                {"text":"Отмена","callback_data":format!("unlink:{code}:no")},
                {"text":"Отозвать","style":"danger","callback_data":format!("unlink:{code}:yes")}
            ]]}})).await?;
        ensure!(
            sent["chat"]["id"] == group && num(&sent["message_id"]) > 0,
            "{STALE}"
        );
        self.store.put(
            &format!("unlink:{code}"),
            &json!({"actor":actor,"chat":group,"message":sent["message_id"],"source":mid,
            "nonce":source["nonce"]}),
            self.now + 120,
        )
    }
}

impl App {
    async fn revoke_issued(
        &self,
        q: &Value,
        mid: i64,
        old: &Value,
        cfg: &Value,
        now: i64,
    ) -> Result<()> {
        let m = &q["message"];
        let group = num(&m["chat"]["id"]);
        let uid = num(&q["from"]["id"]);
        let k = key(group, mid);
        let url = text(&old["url"]);
        ensure!(
            group < 0
                && mid > 0
                && invite_link(url)
                && matches!(text(&old["phase"]), "live" | "confirm"),
            "{STALE}"
        );
        let reserved = json!({"phase":"revoking"});
        ensure!(
            self.store.replace_state(&k, old, &reserved, now + TTL)?,
            "{STALE}"
        );
        let outcome = self
            .api
            .call(
                "revokeChatInviteLink",
                json!({"chat_id":group,"invite_link":url}),
            )
            .await;
        if !outcome
            .as_ref()
            .is_ok_and(|v| v["is_revoked"] == true && v["invite_link"] == url)
        {
            self.store
                .replace_state(&k, &reserved, old, num(&old["until"]))?;
            bail!("Telegram не подтвердил отзыв ссылки. Проверьте приглашения в настройках группы.")
        }
        self.store.remove_state(&k, &reserved)?;
        self.context(&m["chat"], &q["from"], m, cfg, "admin", now)
            .event(
                Event::Permissions,
                &format!("Приглашение отозвано. Администратор {uid}"),
            )
            .await;
        Ok(())
    }

    pub(crate) async fn unlink_callback(&self, q: &Value, now: i64) -> Result<String> {
        let Some((code, op)) = text(&q["data"])
            .strip_prefix("unlink:")
            .and_then(|v| v.split_once(':'))
        else {
            bail!("{STALE}")
        };
        ensure!(
            code.len() == 24
                && code.bytes().all(|c| c.is_ascii_hexdigit())
                && matches!(op, "yes" | "no"),
            "{STALE}"
        );
        let k = format!("unlink:{code}");
        let ticket = self.store.get(&k, now)?;
        let m = &q["message"];
        let group = num(&m["chat"]["id"]);
        let uid = num(&q["from"]["id"]);
        ensure!(
            group < 0
                && uid > 0
                && ticket["chat"] == group
                && ticket["actor"] == uid
                && ticket["message"] == m["message_id"]
                && num(&ticket["source"]) > 0,
            "{STALE}"
        );
        if op == "no" {
            ensure!(self.store.consume_preview(&k, &ticket, now)?, "{STALE}");
            self.edit(m, json!({"text":"Отзыв ссылки отменён."}))
                .await?;
            return Ok(String::new());
        }
        let mid = num(&ticket["source"]);
        let original = self.store.get(&key(group, mid), now)?;
        ensure!(
            original["nonce"].is_string() && ticket["nonce"] == original["nonce"],
            "{STALE}"
        );
        ensure!(
            rights(&self.api, group, uid).await?,
            "Нельзя менять ссылки без права приглашать участников."
        );
        ensure!(
            rights(&self.api, group, num(&self.bot["id"])).await?,
            "Дайте боту право приглашать участников."
        );
        ensure!(self.store.consume_preview(&k, &ticket, now)?, "{STALE}");
        self.revoke_issued(q, mid, &original, &self.config(group)?, now)
            .await?;
        if m["message_id"] != mid {
            let _ = self
                .edit(
                    &json!({"chat":m["chat"],"message_id":mid}),
                    json!({"text":"🚫 Ссылка отозвана."}),
                )
                .await;
        }
        self.edit(m, json!({"text":"🚫 Ссылка отозвана."})).await?;
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invite_options_cannot_silently_discard_limits_or_accept_incompatible_modes() {
        for raw in [
            "0",
            "100000",
            "-1",
            "1 2",
            "7s",
            "2ч 3ч",
            "2д 0",
            "1д заявка 10",
            "2д заявка заявка",
            "1д ошибка",
            "123abc",
            "400д",
        ] {
            assert!(draft(9, raw).is_none(), "{raw}");
        }
        for (raw, ttl, n) in [
            ("2 часа", 7200, 0),
            ("10 приглашений", 0, 10),
            ("5 minutes 30 seconds 3 invites", 330, 3),
            ("2i 2h", 7200, 2),
            ("1M 15m 4", 2_592_900, 4),
            ("1д2ч 15м 20", 94_500, 20),
        ] {
            let s = draft(9, raw).unwrap();
            assert_eq!(s["ttl"], ttl, "{raw}");
            assert_eq!(s["limit"], n, "{raw}");
        }
        let named = draft(9, "2h 4 | Набор <1>").unwrap();
        assert_eq!(
            create_params(-99, &named, 100).unwrap()["name"],
            "Набор <1>"
        );
        assert!(text(&screen(&named, 1, 0)["text"]).contains("&lt;1&gt;"));
        for bad in [
            "2i 3",
            "1 час | ",
            "1d | a\nb",
            "2ч | 123456789012345678901234567890123",
            "1 приглашение заявка",
            "0i",
            "2h 1 час",
        ] {
            assert!(draft(9, bad).is_none(), "{bad}");
        }
        let a = draft(9, "2ч 50").unwrap();
        assert_eq!(a["ttl"], 7200);
        assert_eq!(a["limit"], 50);
        let b = draft(9, "заявки 1д").unwrap();
        let params = create_params(-99, &b, 10).unwrap();
        assert_eq!(params["creates_join_request"], true);
        assert_eq!(params["expire_date"], 86410);
        assert!(params.get("member_limit").is_none());
        for url in [
            "http://t.me/+aaa",
            "https://t.me/other",
            "https://t.me/+",
            "https://t.me/+foo?a=b",
            "https://bad.example/+wrong",
        ] {
            assert!(!invite_link(url));
        }
    }
}
