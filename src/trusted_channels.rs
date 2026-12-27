//! Source exceptions are private to each group. Only the identity provided by
//! Telegram is used. A post's text and media never become settings or commands.
use crate::{
    App,
    app::present,
    moderation::escape,
    num,
    panel::{pending, view},
    text,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{fmt::Write, time::Duration};
use tgmoderator::{
    commands,
    link_policy::{matches_public_name, source_address, source_link},
    settings,
};
use tokio::time::timeout;

#[path = "sender_exceptions.rs"]
mod sender_exceptions;

const LIMIT: usize = 100;
const PAGE: usize = 8;
const OLD: &str = "Список изменился или время вышло. Откройте исключения заново.";
const INVALID: &str = "Не удалось подтвердить источник. Проверьте адреса или перешлите публикацию с названием канала.";
const FULL: &str = "В списке поместится не больше 100 записей. Уберите лишние и повторите попытку.";

fn tr<'a>(cfg: &Value, ru: &'a str, en: &'a str) -> &'a str {
    if cfg["lang"] == "en" { en } else { ru }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Forward,
    Quote,
    Link,
    Sender,
}
use Scope::*;

impl Scope {
    fn key(self) -> &'static str {
        match self {
            Forward => "trustedForwards",
            Quote => "trustedQuotes",
            Link => "allow_telegram_add",
            Sender => "exceptChannels",
        }
    }

    fn from_state(v: &Value) -> Option<Self> {
        [Forward, Quote, Link, Sender]
            .into_iter()
            .find(|s| v["key"] == s.key())
    }

    fn decode(op: &str) -> (Self, &str) {
        if let Some(tail) = op.strip_prefix("s.") {
            (Sender, tail)
        } else if let Some(tail) = op.strip_prefix("q.") {
            (Quote, tail)
        } else if let Some(tail) = op.strip_prefix("l.") {
            (Link, tail)
        } else {
            (Forward, op)
        }
    }

    fn btn(self, group: i64, label: &str, op: &str) -> Value {
        let prefix = match self {
            Forward => "",
            Quote => "q.",
            Link => "l.",
            Sender => "s.",
        };
        json!({"text":label,"callback_data":format!("trust:{group}:{prefix}{op}")})
    }

    fn total(self, cfg: &Value) -> usize {
        if self == Sender {
            return cfg[self.key()].as_array().map_or(0, Vec::len);
        }
        cfg[self.key()].as_object().map_or(0, |m| m.len())
    }

    fn list(self, chat: &Value, cfg: &Value, at: usize) -> Value {
        if self == Link {
            return view(chat, cfg, "allow_telegram");
        }
        let group = num(&chat["id"]);
        let count = self.total(cfg);
        let page = at.min(count.saturating_sub(1) / PAGE);
        let (header, back, action) = if self == Sender {
            (
                tr(
                    cfg,
                    "📢 Кто может писать от имени канала",
                    "📢 Allowed sender channels",
                ),
                tr(cfg, "← Сообщения от каналов", "← Sender channels"),
                "hidden",
            )
        } else if self == Quote {
            (
                tr(cfg, "💬 Разрешённые цитаты", "💬 Allowed quotes"),
                tr(cfg, "← Цитаты", "← Quotes"),
                "action_quote",
            )
        } else {
            (
                tr(cfg, "↪ Разрешённые пересылки", "↪ Allowed forwards"),
                tr(cfg, "← Пересылки", "← Forwards"),
                "action_forward",
            )
        };
        let mut body = format!(
            "<b>{header}</b> · {count}/{LIMIT}\n{}\n\n{}",
            escape(text(&chat["title"])),
            if self == Sender {
                tr(
                    cfg,
                    "Ответьте командой /free на сообщение канала или отправьте в группе /free @канал. Исключение действует только на запрет писать от имени канала. Остальные фильтры сохраняются. Чтобы убрать канал, нажмите на него или используйте /unfree.",
                    "Reply to a channel with /free or send /free @channel in the group. This only exempts the sender from the channel restriction. Other filters still apply. Tap a name or use /unfree to remove it.",
                )
            } else {
                tr(
                    cfg,
                    "Разрешение действует по ID канала или группы. Я всё равно проверю слова, ссылки и вложения. Чтобы убрать исключение, нажмите на название источника.",
                    "An exception is tied to a channel or group ID. I still check words, links and attachments. Tap the source below to remove it.",
                )
            }
        );
        let mut rows = vec![];
        if count < LIMIT {
            rows.push(json!([self.btn(
                group,
                tr(cfg, "＋ Добавить источник", "＋ Add source"),
                "add"
            )]));
        }
        let sender_records;
        let records = if self == Sender {
            sender_records = sender_exceptions::records(cfg);
            &sender_records
        } else {
            &cfg[self.key()]
        };
        for (id, record) in records
            .as_object()
            .into_iter()
            .flatten()
            .skip(page * PAGE)
            .take(PAGE)
        {
            let name = text(&record["title"]);
            let rev = text(&record["revision"]);
            let icon = if record["kind"] == "group" {
                "👥"
            } else {
                "📢"
            };
            let _ = write!(body, "\n\n{icon} {} · <code>{id}</code>", escape(name));
            let short = name.chars().take(30).collect::<String>();
            rows.push(json!([self.btn(
                group,
                &format!("✕ {short}"),
                &format!("rm.{id}.{rev}.{page}")
            )]));
        }
        let mut nav = Vec::new();
        if page > 0 {
            nav.push(self.btn(group, "←", &format!("page.{}", page - 1)));
        }
        if (page + 1) * PAGE < count {
            nav.push(self.btn(group, "→", &format!("page.{}", page + 1)));
        }
        if !nav.is_empty() {
            rows.push(json!(nav));
        }
        if self == Sender {
            rows.push(json!([{"text":tr(cfg,"Заменить список по ID","Replace IDs"),"callback_data":format!("e:{group}:exceptChannels")}]));
        } else {
            let other = if self == Quote {
                Forward.btn(group, tr(cfg, "↪ Пересылки", "↪ Forwards"), "page.0")
            } else {
                Quote.btn(group, tr(cfg, "💬 Цитаты", "💬 Quotes"), "page.0")
            };
            rows.push(json!([other,{"text":tr(cfg,"🔗 Ссылки","🔗 Links"),"callback_data":format!("s:{group}:allow_telegram")}]));
            rows.push(json!([{"text":tr(cfg,"📚 Общий список каналов","📚 Shared channel list"),"callback_data":format!("s:{group}:shared_telegram")}]));
        }
        rows.push(json!([{"text":back,"callback_data":format!("s:{group}:{action}")}]));
        json!({"text":body,"parse_mode":"HTML","protect_content":true,"reply_markup":{"inline_keyboard":rows}})
    }

    fn remove(self, cfg: &mut Value, rest: &str) -> Result<usize> {
        ensure!(self != Link, OLD);
        let mut parts = rest.split('.');
        let id = parts.next().context(OLD)?;
        let rev = parts.next().context(OLD)?;
        let at = parts
            .next()
            .and_then(|v| v.parse::<usize>().ok())
            .context(OLD)?;
        ensure!(parts.next().is_none(), OLD);
        if self == Sender {
            sender_exceptions::remove(cfg, id, rev)?;
            return Ok(at);
        }
        ensure!(
            at <= LIMIT / PAGE
                && id.parse::<i64>().is_ok_and(|v| v < 0)
                && !rev.is_empty()
                && cfg[self.key()][id]["revision"] == rev,
            OLD
        );
        cfg[self.key()].as_object_mut().context(OLD)?.remove(id);
        Ok(at)
    }
}

pub(crate) fn decorate(v: &mut Value, group: i64, cfg: &Value, page: &str) {
    let Some(rows) = v["reply_markup"]["inline_keyboard"].as_array_mut() else {
        return;
    };
    let scope = match page {
        "hidden" if cfg["lang"] == "en" => Sender,
        "action_forward" | "forward:channel" | "forward:group" => Forward,
        "action_quote" | "quote:channel" | "quote:group" => Quote,
        name if name == "allow_telegram" || name.starts_with("allow_telegram.") => {
            rows.insert(
                rows.len().saturating_sub(1),
                json!([
                    Forward.btn(group, tr(cfg, "↪ Пересылки", "↪ Forwards"), "page.0"),
                    Quote.btn(group, tr(cfg, "💬 Цитаты", "💬 Quotes"), "page.0")
                ]),
            );
            return;
        }
        _ => return,
    };
    let label = tr(cfg, "🔖 Исключения", "🔖 Exceptions");
    rows.insert(
        rows.len().saturating_sub(1),
        json!([scope.btn(group, &format!("{label} · {}", scope.total(cfg)), "page.0")]),
    );
}

fn revision() -> String {
    format!("{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff)
}

fn entry(c: &Value, cfg: &Value) -> Result<Value> {
    let id = num(&c["id"]);
    ensure!((-9_007_199_254_740_991..0).contains(&id), INVALID);
    let kind = match text(&c["type"]) {
        "channel" => "channel",
        "supergroup" | "group" => "group",
        _ => bail!(INVALID),
    };
    let mut name = text(&c["title"])
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(96)
        .collect::<String>();
    if name.trim().is_empty() {
        name = tr(cfg, "Источник", "Source").into();
    }
    Ok(json!({"id":id,"kind":kind,"title":name,"link":source_link(c)}))
}

fn preview(chat: &Value, cfg: &Value, scope: Scope, sources: &[Value], token: &str) -> Value {
    let group = num(&chat["id"]);
    let heading = match scope {
        Forward => tr(cfg, "Разрешить пересылки?", "Allow forwards?"),
        Quote => tr(cfg, "Разрешить цитаты?", "Allow quotes?"),
        Link => tr(cfg, "Разрешить ссылки?", "Allow links?"),
        Sender if sources.first().is_some_and(|e| e["remove"].is_string()) => tr(
            cfg,
            "Убрать канал из исключений?",
            "Remove the sender exception?",
        ),
        Sender => tr(
            cfg,
            "Разрешить писать от имени канала?",
            "Allow this sender channel?",
        ),
    };
    let mut body = format!(
        "<b>{heading}</b>\n{} · {}",
        tr(cfg, "Группа", "Group"),
        escape(text(&chat["title"]))
    );
    for source in sources {
        let _ = write!(
            body,
            "\n\n{} · <code>{}</code>",
            escape(text(&source["title"])),
            source["id"]
        );
        if let Some(link) = source["link"].as_str() {
            let _ = write!(body, "\n<code>{}</code>", escape(link));
        }
    }
    if scope == Sender {
        body.push_str(tr(cfg,"\n\nФильтры слов, ссылок и медиа продолжат работать. Это действие не меняет роли и не снимает бан.","\n\nWord, link and media filters still apply. This does not change roles or lift bans."));
    }
    let mut rows = vec![json!([scope.btn(
        group,
        if scope == Sender && sources.first().is_some_and(|e| e["remove"].is_string()) {
            tr(cfg, "Убрать исключение", "Remove exception")
        } else {
            tr(cfg, "Разрешить", "Allow")
        },
        &format!("ok.{token}")
    )])];
    if matches!(scope, Forward | Quote) {
        rows.push(json!([scope.btn(
            group,
            tr(
                cfg,
                "Разрешить и пересылки, и цитаты",
                "Allow both forwards and quotes"
            ),
            &format!("both.{token}")
        )]));
    }
    if scope != Sender && sources.iter().all(|e| e["link"].is_string()) {
        body.push_str(tr(cfg,"\n\nИсключение для ссылок действует по указанному адресу. Пересылки и цитаты сверяю по ID.",
            "\n\nLink exceptions apply to the displayed address. I match forwards and quotes by ID."));
        rows.push(json!([scope.btn(
            group,
            tr(
                cfg,
                "Разрешить ссылки, пересылки и цитаты",
                "Allow links, forwards and quotes"
            ),
            &format!("all.{token}")
        )]));
    }
    rows.push(json!([scope.btn(
        group,
        tr(cfg, "Отмена", "Cancel"),
        "page.0"
    )]));
    json!({"text":body,"parse_mode":"HTML","protect_content":true,"link_preview_options":{"is_disabled":true},"reply_markup":{"inline_keyboard":rows}})
}

fn apply(
    cfg: &Value,
    scope: Scope,
    mode: &str,
    items: &[Value],
) -> Result<(Value, &'static str, usize)> {
    ensure!(!items.is_empty() && items.len() <= PAGE, OLD);
    if scope == Sender {
        ensure!(mode == "ok", OLD);
        return sender_exceptions::apply(cfg, items);
    }
    let mut out = cfg.clone();
    let mut changed = false;
    for list in [Forward, Quote] {
        if scope != list && !matches!(mode, "both" | "all") {
            continue;
        }
        let key = list.key();
        ensure!(out[key].is_null() || out[key].is_object(), OLD);
        for source in items {
            let id = num(&source["id"]);
            ensure!(
                id < 0
                    && source["title"].is_string()
                    && matches!(text(&source["kind"]), "channel" | "group"),
                OLD
            );
            if out[key][id.to_string()].is_null() {
                ensure!(list.total(&out) < LIMIT, FULL);
                out[key][id.to_string()] =
                    json!({"title":source["title"],"kind":source["kind"],"revision":revision()});
                changed = true;
            }
        }
    }
    if scope == Link || mode == "all" {
        let names = items
            .iter()
            .map(|s| s["link"].as_str().context(OLD))
            .collect::<Result<Vec<_>>>()?;
        let (next, _) = settings::change(&out, "allow_telegram_add", Some(&names.join("\n")))
            .map_err(anyhow::Error::msg)?;
        changed |= out["allowedLinks"] != next["allowedLinks"];
        out = next;
    }
    ensure!(changed, "Эти исключения уже действуют.");
    let page = out[scope.key()]
        .as_object()
        .and_then(|list| list.keys().position(|k| k == &items[0]["id"].to_string()))
        .unwrap_or(0)
        / PAGE;
    let field = match mode {
        "both" => "trustedBoth",
        "all" => "trustedAll",
        _ => scope.key(),
    };
    Ok((out, field, page))
}

impl App {
    async fn lookup_exception(&self, raw: &str, uid: i64) -> Result<Value> {
        let target = source_address(raw).context(INVALID)?;
        let c = self
            .api
            .call("getChat", json!({"chat_id":target}))
            .await
            .map_err(|_| anyhow::anyhow!(INVALID))?;
        if let Some(name) = target.as_str().and_then(|s| s.strip_prefix('@')) {
            ensure!(matches_public_name(&c, name), INVALID);
        } else {
            ensure!(c["id"] == target, INVALID);
            // Do not reveal private group names by numeric ID. A forwarded post
            // already discloses its source directly to the administrator.
            let m = self
                .api
                .call("getChatMember", json!({"chat_id":target,"user_id":uid}))
                .await
                .map_err(|_| anyhow::anyhow!(INVALID))?;
            ensure!(m["user"]["id"] == uid && present(&m), INVALID);
        }
        Ok(c)
    }

    async fn sources(&self, m: &Value, cfg: &Value, uid: i64) -> Result<Vec<Value>> {
        if settings::is_forwarded(m) {
            return Ok(vec![entry(
                settings::source_chat(m).context(INVALID)?,
                cfg,
            )?]);
        }
        let names: Vec<_> = text(&m["text"])
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .take(PAGE + 1)
            .collect();
        ensure!(!names.is_empty() && names.len() <= PAGE, INVALID);
        let mut records: Vec<Value> = Vec::new();
        for name in names {
            let chat = self.lookup_exception(name, uid).await?;
            if !records.iter().any(|e| e["id"] == chat["id"]) {
                let mut record = entry(&chat, cfg)?;
                if let Some(Value::String(public)) = source_address(name) {
                    record["link"] = json!(format!("t.me/{}", public.trim_start_matches('@')));
                    record["verifyName"] = json!(true);
                }
                records.push(record);
            }
        }
        Ok(records)
    }

    async fn confirm_sources(
        &self,
        q: &Value,
        group: i64,
        scope: Scope,
        op: &str,
        now: i64,
    ) -> Result<usize> {
        let uid = num(&q["from"]["id"]);
        let key = pending(uid, uid);
        let (mode, token) = op.split_once('.').context(OLD)?;
        ensure!(
            matches!(mode, "ok" | "both" | "all")
                && !(scope == Link && mode == "both")
                && (scope != Sender || mode == "ok"),
            OLD
        );
        let state = self.store.get(&key, now)?;
        ensure!(
            state["op"] == "trust"
                && state["key"] == scope.key()
                && state["chat"] == group
                && state["revision"] == token
                && state["selection"].is_i64()
                && state["selection"] == q["message"]["message_id"],
            OLD
        );
        let entries = state["entries"].as_array().context(OLD)?;
        if mode == "all" || scope == Link || entries.iter().any(|e| e["verifyName"] == true) {
            // A public username can move to another chat between review and
            // confirmation. The numeric exceptions must not be added if it did.
            timeout(Duration::from_secs(6), async {
                for source in entries {
                    if scope != Link && mode != "all" && source["verifyName"] != true {
                        continue;
                    }
                    let addr = text(&source["link"]);
                    if source_address(addr).is_some_and(|target| target == source["id"]) {
                        continue;
                    }
                    let live = self.lookup_exception(addr, uid).await?;
                    ensure!(
                        live["id"] == source["id"]
                            && (scope != Sender || live["type"] == "channel"),
                        OLD
                    );
                }
                Ok::<_, anyhow::Error>(())
            })
            .await
            .context(OLD)??;
        }
        let chat = self.panel_chat(group, uid).await?;
        let cfg = self.config(group)?;
        let (out, field, page) = apply(&cfg, scope, mode, entries)?;
        ensure!(
            self.store
                .commit_source_exceptions(&key, &state, &out, now)?,
            OLD
        );
        self.settings_note(&chat, &q["from"], &out, field, now)
            .await;
        Ok(page)
    }

    pub(crate) async fn trusted_forward_button(
        &self,
        q: &Value,
        chat: &Value,
        operation: &str,
        now: i64,
    ) -> Result<String> {
        let group = num(&chat["id"]);
        let uid = num(&q["from"]["id"]);
        let msg = &q["message"];
        let dm = msg["chat"]["id"] == uid && msg["chat"]["type"] == "private";
        let mut cfg = self.config(group)?;
        let key = pending(uid, uid);
        let (scope, op) = Scope::decode(operation);
        let page = if let Some(page) = op.strip_prefix("page.") {
            let at = page
                .parse::<usize>()
                .ok()
                .filter(|n| *n <= LIMIT / PAGE)
                .context(OLD)?;
            if !dm {
                let mut payload = scope.list(chat, &cfg, at);
                payload["protect_content"] = json!(true);
                self.api.send(uid, payload).await.map_err(|_| {
                    anyhow::anyhow!("Сначала откройте личный чат с ботом и нажмите «Старт».")
                })?;
                return Ok(tr(
                    &cfg,
                    "Список отправлен в личные сообщения.",
                    "I sent the list privately.",
                )
                .into());
            }
            let state = self.store.get(&key, now)?;
            if state["op"] == "trust"
                && state["chat"] == group
                && (state["selection"].is_null() || state["selection"] == msg["message_id"])
            {
                self.store.remove_state(&key, &state)?;
            }
            at
        } else {
            ensure!(dm, "Откройте список в личном чате с ботом.");
            if op == "add" {
                ensure!(scope != Link, OLD);
                ensure!(scope.total(&cfg) < LIMIT, FULL);
                let prompt = if scope == Sender {
                    tr(
                        &cfg,
                        "Перешлите пост с видимым названием канала или пришлите до восьми ссылок и @имён каналов. Сначала я покажу их названия и ID. Для отмены отправьте /cancel.",
                        "Forward a post with a visible channel name or send up to eight channel links or @names. I’ll show their names and IDs for confirmation. Send /cancel to stop.",
                    )
                } else {
                    tr(
                        &cfg,
                        "Перешлите публикацию с видимым источником или пришлите до 8 ссылок и @имён каналов или групп. Разделите их пробелами или переносами строк. Для закрытого канала подойдёт пересылка.\n\nСначала я покажу названия и ID. Отменить ввод — /cancel.",
                        "Forward a post with a visible source or send up to 8 public channel or group links or @names, separated by spaces or new lines. For a private channel, forward a post.\n\nI'll show the names and IDs before saving. Use /cancel to go back.",
                    )
                };
                self.api.send(uid, json!({"text":prompt})).await?;
                self.store.put(
                    &key,
                    &json!({"op":"trust","key":scope.key(),"chat":group}),
                    now + 600,
                )?;
                return Ok(String::new());
            }
            if let Some(rest) = op.strip_prefix("rm.") {
                let at = scope.remove(&mut cfg, rest)?;
                self.store.save(group, &cfg, now)?;
                self.settings_note(chat, &q["from"], &cfg, scope.key(), now)
                    .await;
                at
            } else {
                self.confirm_sources(q, group, scope, op, now).await?
            }
        };
        let mut body = scope.list(chat, &self.config(group)?, page);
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
        let forwarded = settings::is_forwarded(m);
        if state["op"] != "trust"
            && !(forwarded && state["op"] == "e" && state["key"] == Link.key())
        {
            return Ok(false);
        }
        let scope = Scope::from_state(&state).context(OLD)?;
        let group = num(&state["chat"]);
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
        let Ok(Ok(sources)) = timeout(Duration::from_secs(6), self.sources(m, &cfg, uid)).await
        else {
            self.api.send(uid,json!({"text":tr(&cfg,INVALID,"I couldn't verify every source. Check the addresses or forward a post with a visible channel name.")})).await?;
            return Ok(true);
        };
        if scope == Sender
            && sources
                .iter()
                .any(|s| s["kind"] != "channel" || s["id"] == group)
        {
            self.api.send(uid,json!({"text":tr(&cfg,"В этот список можно добавить только каналы. Пришлите другую ссылку или отправьте /cancel.","Only channels belong in this list. Send a different link or /cancel.")})).await?;
            return Ok(true);
        }
        if scope == Link && sources.iter().any(|s| s["link"].is_null()) {
            self.api.send(uid,json!({"text":tr(&cfg,"У этого источника нет доступного адреса. Пришлите ссылку или отправьте /cancel.","This source has no visible link. Send a link or /cancel.")})).await?;
            return Ok(true);
        }
        let token = revision();
        let sent = self
            .api
            .send(uid, preview(&chat, &cfg, scope, &sources, &token))
            .await?;
        let next = json!({"op":"trust","key":scope.key(),"chat":group,"revision":token,"entries":sources,
            "selection":sent["message_id"],"mediaGroup":m["media_group_id"]});
        ensure!(
            self.store.replace_state(&key, &state, &next, now + 180)?,
            OLD
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_list_preserves_every_other_scope_and_compact_callbacks() {
        let mut cfg = json!({"trustedQuotes":{}});
        for i in 0..LIMIT {
            cfg["trustedQuotes"][(-9_007_199_254_740_990i64 + i as i64).to_string()] =
                json!({"title":"<&>".repeat(32),"revision":revision()});
        }
        let src = json!({"id":-111,"kind":"channel","title":"Новости","link":"t.me/news"});
        assert!(apply(&cfg, Forward, "all", std::slice::from_ref(&src)).is_err());
        assert!(cfg["trustedForwards"].is_null());
        assert!(cfg["allowedLinks"].is_null());
        let (other, _, _) = apply(&cfg, Forward, "ok", &[src]).unwrap();
        assert_eq!(other["trustedForwards"]["-111"]["title"], "Новости");
        for page in [0, 10, 12, 100] {
            let view = Quote.list(
                &json!({"id":-9_007_199_254_740_990i64,"title":"Группа"}),
                &other,
                page,
            );
            for row in view["reply_markup"]["inline_keyboard"].as_array().unwrap() {
                for b in row.as_array().unwrap() {
                    assert!(text(&b["callback_data"]).len() <= 64, "{b}");
                }
            }
        }
    }
    #[test]
    fn source_addresses_only_accept_telegram_handles_and_chat_ids() {
        for raw in [
            "https://t.me/+PrivateInvite",
            "tg://join?invite=Abcd",
            "https://example.org/news",
            "@имя",
            "t.me/socks",
            "0",
            "42",
            "-998877665544332211",
        ] {
            assert!(source_address(raw).is_none(), "{raw}");
        }
        for raw in [
            "@News_One",
            "https://t.me/news_one/55",
            "https://t.me/s/News_One/28",
            "tg://resolve?domain=news_one",
        ] {
            assert_eq!(source_address(raw), Some(json!("@news_one")));
        }
        let c = json!({"id":-1001234567890i64,"type":"channel"});
        assert_eq!(source_link(&c).as_deref(), Some("t.me/c/1234567890"));
        assert_eq!(source_address("t.me/c/1234567890/3"), Some(c["id"].clone()));
    }
}
