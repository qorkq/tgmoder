//! Group commands and the interactive editor share validation and delivery.
use crate::{
    app::{App, Context, admin, num, text},
    panel,
    rich_text::{self, RichText},
    templates,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::{
    bindings::{self, responses},
    settings,
};

#[path = "personal_index.rs"]
mod personal_index;
#[path = "response_action.rs"]
mod response_action;
pub(crate) use personal_index::index as command_index;

const STALE: &str = "Откройте список персональных команд заново.";

pub(crate) fn handles(name: &str) -> bool {
    matches!(
        name,
        "personal"
            | "alias"
            | "unalias"
            | "unpersonal"
            | "reply"
            | "unreply"
            | "commands"
            | "antiflood"
            | "badd"
            | "bdel"
            | "b2add"
            | "b2del"
    )
}

fn content(source: &Value, part: &str) -> std::result::Result<Value, String> {
    if source["rich_message"].is_object() && part.trim().is_empty() {
        let saved = crate::article_template::capture(source)?;
        return Ok(
            json!({"text":crate::article_template::preview(&saved.body),"entities":saved.formatting}),
        );
    }
    let media = templates::attachment(source);
    let rich = rich_text::authored(source, part.trim());
    if rich.body.is_empty() && media.is_none() {
        return Err("Укажите текст или прикрепите медиа.".into());
    }
    if rich.body.encode_utf16().count() > 4096 {
        return Err("Сообщение слишком длинное.".into());
    }
    Ok(json!({"text":rich.body,"entities":rich.entities,"media":media}))
}

fn source_text(message: &Value) -> &str {
    message["text"]
        .as_str()
        .unwrap_or_else(|| text(&message["caption"]))
}

pub(crate) fn input(
    cfg: &Value,
    state: &Value,
    m: &Value,
) -> std::result::Result<(Value, String), String> {
    let key = text(&state["key"]);
    let raw = source_text(m);
    if key.starts_with("resp.") {
        let item = if key.contains(":buttons.") {
            templates::response_buttons(raw).map_err(|e| e.to_string())?
        } else {
            content(m, raw)?
        };
        return responses::modify(cfg, key, Some(&item));
    }
    let id = match key {
        "bind_custom_add" => "custom",
        "bind_replies_add" => "replies",
        _ => return Err(STALE.into()),
    };
    let (name, body) = if let Some(name) = state["entry"].as_str() {
        if state["revision"] != json!(responses::path(cfg, id, name)) {
            return Err(STALE.into());
        }
        (name, raw)
    } else {
        raw.split_once('=')
            .ok_or("Разделите название и ответ знаком «=».")?
    };
    responses::set_primary(cfg, id, name.trim(), &content(m, body)?)
}

fn split_name<'a>(cmd: &str, args: &'a str) -> (&'a str, &'a str) {
    if matches!(cmd, "reply") {
        return args
            .split_once('=')
            .map(|(k, v)| (k.trim(), v.trim()))
            .unwrap_or((args, ""));
    }
    let end = args
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(args.len());
    let tail = args[end..].trim_start();
    (&args[..end], tail.strip_prefix('=').unwrap_or(tail).trim())
}

impl Context<'_> {
    async fn publish_response(
        &self,
        dest: i64,
        item: &Value,
        topic: Option<i64>,
        custom: bool,
    ) -> Result<()> {
        let rich =
            RichText::stored(text(&item["text"]), &item["entities"]).expand(self.user, self.chat);
        let prepared = response_action::Buttons::prepare(&item["buttons"]);
        let config =
            json!({"attachments":{"post":item["media"]},"buttons":{"post":prepared.keyboard}});
        let ids = templates::send_observed(
            self.api,
            (dest, topic),
            &config,
            "post",
            rich,
            "all",
            |sent| {
                if custom {
                    self.track_reply(dest, sent, "customNoticeAfter");
                }
            },
        )
        .await?;
        prepared.remember(self, dest, &ids)
    }

    pub(crate) async fn respond(&self, id: &str, name: &str) -> Result<()> {
        let plan = bindings::chain(self.config, id, name).map_err(anyhow::Error::msg)?;
        let access = personal_index::access(self.config, &plan);
        if access != personal_index::Access::All
            && !admin(self.role)
            && (access == personal_index::Access::Admin || self.role != "moderator")
        {
            // Plain messages may arrive before the first live administrator lookup.
            let live = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":self.group(),"user_id":self.actor()}),
                )
                .await?;
            if live["user"]["id"] != self.actor()
                || !matches!(text(&live["status"]), "creator" | "administrator")
            {
                if id == "custom" {
                    self.send(
                        "Эта команда доступна модераторам и администраторам.",
                        json!({}),
                    )
                    .await?;
                }
                return Ok(());
            }
        }
        let mut timers = vec![];
        for &(kind, key) in &plan {
            let seconds = num(&self.config["responseOptions"][kind][key]["cooldown"]);
            if seconds > 0
                && let Some(rev) = responses::path(self.config, kind, key)
            {
                let timer = format!("response-delay:{}:{}:{rev}", self.group(), self.actor());
                if !self.store.get(&timer, self.now)?.is_null() {
                    return Ok(());
                }
                timers.push((timer, self.now + seconds));
            }
        }
        let mut private = false;
        for (kind, key) in plan {
            let opt = &self.config["responseOptions"][kind][key];
            private |= opt["private"] == true;
            let dest = if private { self.actor() } else { self.group() };
            let mut list = responses::variants(self.config, kind, key);
            if opt["random"] == true && list.len() > 1 {
                let i = rand::random_range(0..list.len());
                list = vec![list.swap_remove(i)];
            }
            let topic = self.message["message_thread_id"]
                .as_i64()
                .filter(|_| !private && self.message["is_topic_message"] == true);
            for item in &list {
                if let Err(e) = self
                    .publish_response(dest, item, topic, id == "custom")
                    .await
                {
                    if private && e.to_string().contains("403)") {
                        let url =
                            format!("https://t.me/{}?start=private", text(&self.bot["username"]));
                        self.send("Откройте личный чат со мной и повторите команду.",json!({"reply_markup":{"inline_keyboard":[[{"text":"Открыть бота","url":url}]]}})).await?;
                        return Ok(());
                    }
                    return Err(e);
                }
            }
        }
        for (key, until) in timers {
            self.store.put(&key, &json!(true), until)?;
        }
        Ok(())
    }
}

impl App {
    pub(crate) async fn response_preview(
        &self,
        key: &str,
        m: &Value,
        user: &Value,
        chat: &Value,
        cfg: &Value,
        now: i64,
    ) -> Result<String> {
        let (base, i) = key
            .split_once(":show.")
            .ok_or_else(|| anyhow::anyhow!(STALE))?;
        let (id, name) = responses::resolve(cfg, base).ok_or_else(|| anyhow::anyhow!(STALE))?;
        let item = responses::variants(cfg, id, name)
            .get(i.parse::<usize>()?)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!(STALE))?;
        let thread = m["message_thread_id"]
            .as_i64()
            .filter(|_| m["is_topic_message"] == true);
        self.context(chat, user, m, cfg, "admin", now)
            .publish_response(num(&m["chat"]["id"]), &item, thread, false)
            .await?;
        Ok("Предпросмотр".into())
    }

    async fn request_entry(&self, ctx: &Context<'_>, id: &str, entry: &str) -> Result<()> {
        let name = match bindings::key_name(id, entry) {
            Ok(name) => name,
            Err(e) => {
                ctx.send(&e, json!({})).await?;
                return Ok(());
            }
        };
        let prompt=ctx.send(&format!("Ответьте на это сообщение текстом или медиа для «{name}». Для отмены — /cancel."),
            json!({"reply_markup":{"force_reply":true,"selective":true},"reply_parameters":{"message_id":ctx.message["message_id"]}})).await?;
        let mid = num(&prompt["message_id"]);
        ensure!(mid > 0, "{STALE}");
        self.store.put(&panel::pending(ctx.group(),ctx.actor()),&json!({"chat":ctx.group(),"prompt":mid,"op":"e",
            "key":format!("bind_{id}_add"),"entry":name,"revision":responses::path(ctx.config,id,&name)}),ctx.now+600)?;
        Ok(())
    }

    pub(crate) async fn personal_command(&self, ctx: &Context<'_>, cmd: &Value) -> Result<()> {
        let name = text(&cmd["name"]);
        let args = text(&cmd["args"]).trim();
        if !ctx.allowed(name) || !ctx.allowed("settings") {
            ctx.send("У вас нет прав на эту команду.", json!({}))
                .await?;
            return Ok(());
        }
        let chat = self.panel_chat(ctx.group(), ctx.actor()).await?;
        let cfg = self.config(ctx.group())?;
        if name == "commands" {
            return ctx.personal_index(&cfg).await;
        }
        if name == "antiflood" || args.is_empty() {
            let page = match name {
                "antiflood" => "flood",
                "alias" | "unalias" => "bind_aliases",
                "personal" | "unpersonal" => "bind_custom",
                "reply" | "unreply" => "bind_replies",
                "badd" | "bdel" => "words",
                "b2add" | "b2del" => "words2",
                _ => return Ok(()),
            };
            let mut payload = panel::view(&chat, &cfg, page);
            if ctx.message["is_topic_message"] == true {
                payload["message_thread_id"] = ctx.message["message_thread_id"].clone();
            }
            self.api.send(ctx.group(), payload).await?;
            return Ok(());
        }
        let is_word = matches!(name, "badd" | "bdel" | "b2add" | "b2del");
        let (k, v) = split_name(name, args);
        // An explicit '=' lets authors keep a literal '$/...' in a reply.
        let (name, v) = if name == "personal"
            && v.starts_with("$/")
            && !args[k.len()..].trim_start().starts_with('=')
        {
            ("alias", &v[1..])
        } else {
            (name, v)
        };
        let id = if name == "personal" {
            "custom"
        } else {
            "replies"
        };
        let reply = &ctx.message["reply_to_message"];
        let change = match name {
            "badd" | "bdel" | "b2add" | "b2del" => {
                let field = if name.starts_with("b2") {
                    "bannedWords2"
                } else {
                    "bannedWords"
                };
                let op = if name.ends_with("add") { "a" } else { "d" };
                panel::apply_input(
                    cfg.clone(),
                    &json!({"key":field,"op":op}),
                    &json!({"text":args}),
                )
            }
            "unreply" | "unpersonal" | "unalias" => {
                let field = match name {
                    "unreply" => "replies",
                    "unalias" => "aliases",
                    _ => "custom",
                };
                settings::change(&cfg, &format!("bind_{field}_remove"), Some(args))
            }
            "alias" => settings::change(&cfg, "bind_aliases_add", Some(&format!("{k} = {v}"))),
            "personal" | "reply" => {
                if v.is_empty() && reply.is_null() {
                    return self.request_entry(ctx, id, k).await;
                }
                let (msg, body) = if v.is_empty() {
                    (reply, source_text(reply))
                } else {
                    (ctx.message, v)
                };
                content(msg, body).and_then(|item| responses::set_primary(&cfg, id, k, &item))
            }
            _ => return Ok(()),
        };
        let (next, page) = match change {
            Ok(data) => data,
            Err(e) => {
                ctx.send(&e, json!({})).await?;
                return Ok(());
            }
        };
        self.store.save(ctx.group(), &next, ctx.now)?;
        if is_word {
            let field = if name.starts_with("b2") {
                "bannedWords2"
            } else {
                "bannedWords"
            };
            let total = next[field].as_array().map_or(0, Vec::len);
            let result = if cfg[field] == next[field] {
                "Список не изменился."
            } else {
                "✅ Список обновлён."
            };
            let notice = if name.ends_with("add")
                && next[if field == "bannedWords2" {
                    "words2"
                } else {
                    "words"
                }] == "off"
            {
                " Фильтр выключен. Выберите действие в настройках."
            } else {
                ""
            };
            ctx.send(&format!("{result} Записей в списке — {total}.{notice}"),json!({"reply_markup":{"inline_keyboard":[[{"text":"⚙️ Настроить фильтр","callback_data":format!("s:{}:{page}",ctx.group())}]]}})).await?;
        } else if page.starts_with("resp.") {
            let mut payload = panel::view(&chat, &next, &page);
            if ctx.message["is_topic_message"] == true {
                payload["message_thread_id"] = ctx.message["message_thread_id"].clone();
            }
            self.api.send(ctx.group(), payload).await?;
        } else {
            ctx.send(
                if name == "alias" {
                    "✅ Псевдоним добавлен."
                } else {
                    "✅ Запись удалена."
                },
                json!({}),
            )
            .await?;
        }
        Ok(())
    }
}
