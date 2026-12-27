//! One item is identified by file_unique_id, a whole pack by its set name.
//! The preview file_id is used only for displaying the item to an administrator.
use crate::app::{App, Context, num, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Map, Value, json};

const LIMIT: usize = 200;
const PAGE: usize = 7;
const STALE: &str = "Кнопка устарела. Откройте список блокировок заново.";

fn valid(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn item(message: &Value) -> Option<Value> {
    let kind = if message["sticker"].is_object() {
        "sticker"
    } else {
        "animation"
    };
    let media = &message[kind];
    let id = text(&media["file_unique_id"]);
    if !valid(id) {
        return None;
    }
    let set = media["set_name"]
        .as_str()
        .filter(|s| kind == "sticker" && valid(s));
    Some(json!({"id":id,"kind":kind,"set":set,"file":media["file_id"],"emoji":media["emoji"]}))
}

fn slot(data: &Value, pack: bool) -> Result<String> {
    let id = text(&data[if pack { "set" } else { "id" }]);
    ensure!(valid(id), "{STALE}");
    Ok(if pack {
        format!("pack:{}", id.to_ascii_lowercase())
    } else {
        format!("file:{id}")
    })
}

fn saved(cfg: &Value) -> Option<&Map<String, Value>> {
    cfg["blockedMedia"].as_object()
}

fn describe(entry: &Value) -> String {
    if entry["pack"] == true {
        return format!("📦 {}", text(&entry["set"]));
    }
    let tag = if entry["kind"] == "animation" {
        "🎞 GIF"
    } else {
        "Стикер"
    };
    let id = text(&entry["id"]);
    let end = id
        .chars()
        .rev()
        .take(7)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();
    format!("{tag} {} · {end}", text(&entry["emoji"]))
}

fn state_for<'a>(cfg: &'a Value, token: &str) -> Option<(&'a String, &'a Value)> {
    saved(cfg)?.iter().find(|(_, it)| it["token"] == token)
}

fn choices(cfg: &Value, data: &Value, remove: bool) -> Result<Vec<bool>> {
    let mut options = Vec::new();
    for pack in [false, true] {
        if pack && !data["set"].is_string() {
            continue;
        }
        let key = slot(data, pack)?;
        if cfg["blockedMedia"][&key].is_object() == remove {
            options.push(pack);
        }
    }
    Ok(options)
}

fn revisions(cfg: &Value, data: &Value) -> Value {
    Value::Array(
        [false, true]
            .into_iter()
            .filter_map(|pack| slot(data, pack).ok())
            .map(|k| cfg["blockedMedia"][k]["token"].clone())
            .collect(),
    )
}

fn set_block(config: &mut Value, data: &Value, pack: bool, remove: bool) -> Result<String> {
    ensure!(choices(config, data, remove)?.contains(&pack), "{STALE}");
    let key = slot(data, pack)?;
    let mut entry = data.clone();
    entry["pack"] = json!(pack);
    let label = describe(&entry);
    if remove {
        if let Some(map) = config["blockedMedia"].as_object_mut() {
            map.remove(&key);
        }
        let overlap = if pack {
            config["blockedMedia"][slot(data, false)?].is_object()
        } else {
            data["set"].is_string() && config["blockedMedia"][slot(data, true)?].is_object()
        };
        let note = if overlap {
            " Для этого стикера остаётся другая блокировка."
        } else {
            ""
        };
        Ok(format!("✅ Блокировка снята. {label}.{note}"))
    } else {
        ensure!(
            saved(config).map_or(0, Map::len) < LIMIT,
            "Нельзя добавить больше {LIMIT} блокировок. Уберите ненужные в настройках медиа."
        );
        entry["token"] = json!(format!("{:016x}", rand::random::<u64>()));
        config["blockedMedia"][key] = entry;
        Ok(format!("🚫 Добавлено в список блокировок. {label}."))
    }
}

fn button(group: i64, cmd: &str, title: &str) -> Value {
    json!({"text":title,"callback_data":format!("files:{group}:{cmd}")})
}

pub(crate) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    let offset = page.strip_prefix("blocked.")?.parse::<usize>().ok()?;
    let items = saved(cfg);
    let total = items.map_or(0, Map::len);
    let offset = if offset < total { offset } else { 0 };
    let en = cfg["lang"] == "en";
    let lang = |ru: &'static str, en_text: &'static str| if en { en_text } else { ru };
    let mut rows = Vec::new();
    let title = lang("🚫 Стикеры, наборы и GIF", "🚫 Stickers, sets and GIFs");
    let hint = lang(
        "Ответьте на стикер или GIF командой /block. Для стикера можно заблокировать весь набор. Новые сообщения с этими файлами бот удалит. Чтобы снять запрет, отправьте /unblock в ответ или выберите запись ниже.",
        "Reply to a sticker or GIF with /block. You can also block a sticker set. The bot will delete new messages containing these files. Use /unblock in reply or select a row below to remove a restriction.",
    );
    for entry in items
        .into_iter()
        .flat_map(|m| m.values())
        .skip(offset)
        .take(PAGE)
    {
        let token = text(&entry["token"]);
        if token.len() != 16 {
            continue;
        }
        let mut row = Vec::new();
        if entry["file"].is_string() {
            row.push(button(group, &format!("look.{token}"), &describe(entry)));
        }
        let title = describe(entry);
        row.push(button(
            group,
            &format!("ask.{token}.{offset}"),
            if row.is_empty() { &title } else { "🔓" },
        ));
        rows.push(row);
    }
    let nav = |n: usize, title: &str| json!({"text":title,"callback_data":format!("s:{group}:blocked.{n}")});
    let mut arrows = Vec::new();
    if offset > 0 {
        arrows.push(nav(offset.saturating_sub(PAGE), "⬅️"));
    }
    if offset + PAGE < total {
        arrows.push(nav(offset + PAGE, "➡️"));
    }
    if !arrows.is_empty() {
        rows.push(arrows);
    }
    rows.push(vec![
        json!({"text":lang("🔙 Назад","🔙 Back"),"callback_data":format!("s:{group}:media")}),
    ]);
    Some(
        json!({"text":format!("{title} · {total}\n\n{hint}"),"reply_markup":{"inline_keyboard":rows}}),
    )
}

impl App {
    pub(crate) async fn media_block_command(&self, ctx: &Context<'_>, cmd: &Value) -> Result<()> {
        let name = text(&cmd["name"]);
        let remove = name == "unblock";
        if !ctx.allowed(name) || !ctx.allowed("settings") {
            ctx.send("У вас нет прав на эту команду.", json!({}))
                .await?;
            return Ok(());
        }
        let group = ctx.group();
        self.panel_chat(group, ctx.actor()).await?;
        let mut cfg = self.config(group)?;
        let Some(data) = item(&ctx.message["reply_to_message"]) else {
            let mut panel = render(group, &cfg, "blocked.0").unwrap();
            if ctx.message["is_topic_message"] == true {
                panel["message_thread_id"] = ctx.message["message_thread_id"].clone();
            }
            self.api.send(group, panel).await?;
            return Ok(());
        };
        let mut options = choices(&cfg, &data, remove)?;
        let arg = text(&cmd["args"]).to_lowercase();
        let selected = match arg.trim() {
            "" => None,
            "pack" | "set" | "набор" | "пак" => Some(true),
            "file" | "sticker" | "файл" | "стикер" => Some(false),
            _ => {
                ctx.send(
                    "Укажите /block для одного файла или /block pack для всего набора.",
                    json!({}),
                )
                .await?;
                return Ok(());
            }
        };
        if let Some(wanted) = selected {
            if wanted && !data["set"].is_string() {
                ctx.send("У этого файла нет доступного набора стикеров.", json!({}))
                    .await?;
                return Ok(());
            }
            options.retain(|v| *v == wanted);
        }
        if options.is_empty() {
            ctx.send(
                if remove {
                    "Для этого файла нет такой блокировки."
                } else {
                    "Такая блокировка уже действует."
                },
                json!({}),
            )
            .await?;
            return Ok(());
        }
        if data["set"].is_string() && selected.is_none() {
            let key = format!("block-file:{:032x}", rand::random::<u128>());
            let btn = |s: &str, op: &str| json!({"text":s,"callback_data":format!("{key}:{op}")});
            let mut rows = Vec::new();
            if options.contains(&false) {
                rows.push(vec![btn("🎟 Только этот стикер", "file")]);
            }
            if options.contains(&true) {
                rows.push(vec![btn(
                    &format!("📦 Весь набор {}", text(&data["set"])),
                    "pack",
                )]);
            }
            rows.push(vec![btn("❌ Отмена", "cancel")]);
            let msg = ctx
                .send(
                    if remove {
                        "Снять блокировку стикера или набора?"
                    } else {
                        "Заблокировать стикер или весь набор?"
                    },
                    json!({"reply_markup":{"inline_keyboard":rows}}),
                )
                .await?;
            ensure!(num(&msg["message_id"]) > 0, "{STALE}");
            self.store.put(&key,&json!({"data":data,"options":options,"remove":remove,"group":group,"actor":ctx.actor(),"mid":msg["message_id"],
                "original":revisions(&cfg,&data)}),ctx.now+120)?;
        } else {
            let note = set_block(&mut cfg, &data, options[0], remove)?;
            self.store.save(group, &cfg, ctx.now)?;
            ctx.send(&note, json!({})).await?;
        }
        Ok(())
    }

    pub(crate) async fn choose_media_block(&self, q: &Value, now: i64) -> Result<String> {
        let (key, op) = text(&q["data"]).rsplit_once(':').unwrap_or_default();
        let state = self.store.get(key, now)?;
        let msg = &q["message"];
        let group = num(&msg["chat"]["id"]);
        let actor = num(&q["from"]["id"]);
        ensure!(
            group < 0
                && actor > 0
                && state["group"] == group
                && state["mid"] == msg["message_id"]
                && state["actor"] == actor
                && matches!(op, "pack" | "file" | "cancel"),
            "{STALE}"
        );
        self.panel_chat(group, actor).await?;
        let mut cfg = self.config(group)?;
        let note = if op == "cancel" {
            "Действие отменено.".into()
        } else {
            let pack = op == "pack";
            ensure!(
                state["options"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| *v == pack))
                    && state["original"] == revisions(&cfg, &state["data"]),
                "{STALE}"
            );
            set_block(&mut cfg, &state["data"], pack, state["remove"] == true)?
        };
        ensure!(self.store.consume_preview(key, &state, now)?, "{STALE}");
        if op != "cancel" {
            self.store.save(group, &cfg, now)?;
        }
        self.edit(
            msg,
            json!({"text":note,"reply_markup":{"inline_keyboard":[]}}),
        )
        .await?;
        Ok(String::new())
    }

    pub(crate) async fn blocked_file(
        &self,
        q: &Value,
        group: i64,
        tail: &str,
        now: i64,
    ) -> Result<String> {
        let msg = &q["message"];
        let mut cfg = self.config(group)?;
        let mut parts = tail.split('.');
        let (op, token) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let offset = parts
            .next()
            .unwrap_or("0")
            .parse::<usize>()
            .ok()
            .filter(|n| *n < LIMIT)
            .ok_or_else(|| anyhow::anyhow!(STALE))?;
        ensure!(parts.next().is_none() && token.len() == 16, "{STALE}");
        let (key, entry) = state_for(&cfg, token).ok_or_else(|| anyhow::anyhow!(STALE))?;
        match op {
            "look" => {
                let mut body = json!({"chat_id":msg["chat"]["id"],"disable_notification":true});
                if msg["is_topic_message"] == true {
                    body["message_thread_id"] = msg["message_thread_id"].clone();
                }
                let kind = text(&entry["kind"]);
                ensure!(
                    matches!(kind, "sticker" | "animation") && entry["file"].is_string(),
                    "{STALE}"
                );
                body[kind] = entry["file"].clone();
                self.api
                    .call(
                        if kind == "sticker" {
                            "sendSticker"
                        } else {
                            "sendAnimation"
                        },
                        body,
                    )
                    .await?;
            }
            "ask" => {
                let yes = button(
                    group,
                    &format!("drop.{token}.{offset}"),
                    "✅ Снять блокировку",
                );
                let no = json!({"text":"🔙 Назад","callback_data":format!("s:{group}:blocked.{offset}")});
                self.edit(msg,json!({"text":format!("Снять блокировку?\n\n{}",describe(entry)),"reply_markup":{"inline_keyboard":[[yes],[no]]}})).await?;
            }
            "drop" => {
                let key = key.clone();
                cfg["blockedMedia"].as_object_mut().unwrap().remove(&key);
                self.store.save(group, &cfg, now)?;
                self.edit(
                    msg,
                    render(group, &cfg, &format!("blocked.{offset}")).unwrap(),
                )
                .await?;
                return Ok("Блокировка снята.".into());
            }
            _ => bail!("{STALE}"),
        }
        Ok(String::new())
    }
}
