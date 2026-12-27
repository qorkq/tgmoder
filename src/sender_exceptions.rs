//! Sender exceptions affect only the sender-chat rule. Keep the existing ID
//! list authoritative so old settings and numeric edits keep working.
use super::{
    App, FULL, OLD, PAGE, Sender, entry, num, pending, preview, revision, source_address, text, tr,
};
use crate::{app::Context, channel_roles};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use tgmoderator::settings;

const FIELD: &str = "exceptChannels";

pub(super) fn records(cfg: &Value) -> Value {
    let mut list = json!({});
    for id in cfg[FIELD]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .filter(|n| *n < 0)
    {
        let key = id.to_string();
        let meta = &cfg["senderNames"][&key];
        list[&key] = if meta["revision"].is_string() && meta["title"].is_string() {
            meta.clone()
        } else {
            json!({"title":format!("{} {id}",tr(cfg,"Канал","Channel")),"revision":"old","kind":"channel"})
        };
    }
    list
}

pub(super) fn remove(cfg: &mut Value, id: &str, stamp: &str) -> Result<()> {
    ensure!(
        id.parse::<i64>().is_ok_and(|v| v < 0)
            && !stamp.is_empty()
            && records(cfg)[id]["revision"] == stamp,
        OLD
    );
    let id = id.parse::<i64>()?;
    cfg[FIELD].as_array_mut().context(OLD)?.retain(|n| *n != id);
    if let Some(names) = cfg["senderNames"].as_object_mut() {
        names.remove(&id.to_string());
    }
    Ok(())
}

pub(super) fn apply(cfg: &Value, items: &[Value]) -> Result<(Value, &'static str, usize)> {
    let mut out = cfg.clone();
    if out[FIELD].is_null() {
        out[FIELD] = json!([]);
    }
    if out["senderNames"].is_null() {
        out["senderNames"] = json!({});
    }
    ensure!(out[FIELD].is_array() && out["senderNames"].is_object(), OLD);
    for source in items {
        let id = num(&source["id"]);
        ensure!(
            source["kind"] == "channel"
                && (-9_007_199_254_740_991..0).contains(&id)
                && source["title"].is_string(),
            OLD
        );
        if let Some(stamp) = source["remove"].as_str() {
            ensure!(items.len() == 1, OLD);
            remove(&mut out, &id.to_string(), stamp)?;
            return Ok((out, FIELD, 0));
        }
        let ids = out[FIELD].as_array_mut().context(OLD)?;
        if ids.contains(&source["id"]) {
            continue;
        }
        ensure!(ids.len() < super::LIMIT, FULL);
        ids.push(json!(id));
        out["senderNames"][id.to_string()] =
            json!({"title":source["title"],"kind":"channel","revision":revision()});
    }
    ensure!(out[FIELD] != cfg[FIELD], "Эти исключения уже действуют.");
    let page = records(&out)
        .as_object()
        .context(OLD)?
        .keys()
        .position(|key| key == &items[0]["id"].to_string())
        .unwrap_or_default()
        / PAGE;
    Ok((out, FIELD, page))
}

impl App {
    /// A reply to a person always keeps its ordinary role semantics. Public
    /// channel names must resolve twice, on preview and on confirmation.
    pub(crate) async fn sender_exception_command(
        &self,
        ctx: &Context<'_>,
        cmd: &Value,
    ) -> Result<bool> {
        let name = text(&cmd["name"]);
        let group = ctx.group();
        let uid = ctx.actor();
        if !matches!(name, "free" | "unfree")
            || !ctx.allowed(name)
            || uid <= 0
            || ctx.message["sender_chat"].is_object()
            || settings::is_forwarded(ctx.message)
            || ctx.message["via_bot"].is_object()
        {
            return Ok(false);
        }
        let reply = &ctx.message["reply_to_message"];
        let args = text(&cmd["args"]).trim();
        let cfg = ctx.config;
        let mut source = if reply.is_object() {
            if channel_roles::sender(reply, group).is_none() {
                return Ok(false);
            }
            if !args.is_empty() {
                ctx.send(
                    "Для канала ответьте командой /free или /unfree без других параметров.",
                    json!({}),
                )
                .await?;
                return Ok(true);
            }
            entry(&reply["sender_chat"], cfg)?
        } else if let Some(Value::String(handle)) = source_address(args) {
            let Ok(channel) = self.lookup_exception(args, uid).await else {
                // A normal /free @person still goes through getChatMember.
                return Ok(false);
            };
            if channel["type"] != "channel" || channel["id"] == group {
                ctx.send(
                    "Укажите канал или ответьте на сообщение участника.",
                    json!({}),
                )
                .await?;
                return Ok(true);
            }
            let mut item = entry(&channel, cfg)?;
            item["link"] = json!(format!("t.me/{}", handle.trim_start_matches('@')));
            item["verifyName"] = json!(true);
            item
        } else if let Some(id) = args.parse::<i64>().ok().filter(|n| *n < 0 && *n != group) {
            let known = records(cfg);
            if let Some(title) = known[id.to_string()]["title"].as_str() {
                json!({"id":id,"kind":"channel","title":title})
            } else if let Ok(Some(item)) = ctx.known_sender(args) {
                json!({"id":id,"kind":"channel","title":item["title"]})
            } else {
                ctx.send("Я ещё не видел сообщений этого канала в группе. Укажите его @имя или перешлите публикацию через меню исключений.",json!({})).await?;
                return Ok(true);
            }
        } else {
            return Ok(false);
        };
        let chat = self.panel_chat(group, uid).await?;
        let current = self.config(group)?;
        let known = records(&current);
        let rev = &known[source["id"].to_string()]["revision"];
        if name == "unfree" {
            if !rev.is_string() {
                ctx.send("Этого канала нет в списке исключений.", json!({}))
                    .await?;
                return Ok(true);
            }
            source["remove"] = rev.clone();
        } else if rev.is_string() {
            ctx.send("Этот канал уже есть в списке исключений.", json!({}))
                .await?;
            return Ok(true);
        } else if Sender.total(&current) >= super::LIMIT {
            ctx.send(FULL, json!({})).await?;
            return Ok(true);
        }
        let token = revision();
        let entries = [source];
        let payload = preview(&chat, &current, Sender, &entries, &token);
        let Ok(sent) = self.api.send(uid, payload).await else {
            ctx.ask_to_start().await?;
            return Ok(true);
        };
        self.store.put(
            &pending(uid, uid),
            &json!({"op":"trust","key":FIELD,"chat":group,
            "revision":token,"entries":entries,"selection":sent["message_id"]}),
            ctx.now + 180,
        )?;
        ctx.sent_privately().await?;
        Ok(true)
    }
}
