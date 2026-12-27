//! Required memberships are bound to numeric chat IDs. A name is resolved
//! during setup and is never the authority for a later access decision.
use crate::{
    app::{App, Context, num, present, text},
    moderation::escape,
    panel,
};
use anyhow::{Result, bail, ensure};
use futures_util::future::join_all;
use serde_json::{Value, json};
use std::fmt::Write;

const MAX: usize = 5;
const PAGE: &str = "subscriptions";
const STALE: &str = "Кнопка устарела. Откройте настройки подписок заново.";

pub(crate) fn ids(cfg: &Value) -> Vec<i64> {
    let mut list = vec![];
    for id in std::iter::once(num(&cfg["requiredChannel"])).chain(
        cfg["requiredChats"]
            .as_array()
            .into_iter()
            .flatten()
            .map(num),
    ) {
        if id < 0 && !list.contains(&id) {
            list.push(id);
        }
    }
    list.truncate(MAX);
    list
}

pub(crate) fn policy(cfg: &Value) -> Value {
    json!({"ids":ids(cfg),"any":cfg["subscriptionAny"]==true})
}

fn save_ids(cfg: &mut Value, list: &[i64]) {
    cfg["requiredChannel"] = json!(list.first().copied().unwrap_or(0));
    cfg["requiredChats"] = json!(list.get(1..).unwrap_or_default());
    if let Some(labels) = cfg["subscriptionTitles"].as_object_mut() {
        labels.retain(|key, _| key.parse::<i64>().is_ok_and(|id| list.contains(&id)));
    }
    if list.is_empty() {
        cfg["subscription"] = json!("off");
        cfg["subscriptionSelf"] = json!(false);
    }
}

pub(crate) fn single_target(cfg: &mut Value) {
    let target = num(&cfg["requiredChannel"]);
    save_ids(
        cfg,
        if target < 0 {
            std::slice::from_ref(&target)
        } else {
            &[]
        },
    );
}

fn tr<'a>(cfg: &Value, ru: &'a str, en: &'a str) -> &'a str {
    if cfg["lang"] == "en" { en } else { ru }
}

pub(crate) fn decorate(mut view: Value, group: i64, cfg: &Value, page: &str) -> Value {
    if matches!(page, "checks" | "action_subscription")
        && let Some(rows) = view["reply_markup"]["inline_keyboard"].as_array_mut()
    {
        let label = tr(cfg, "📢 Обязательные подписки", "📢 Required memberships");
        let target = format!("e:{group}:requiredChannel");
        rows.retain(|r| r[0]["callback_data"] != target);
        rows.insert(0,json!([{"text":format!("{label} · {}",ids(cfg).len()),"callback_data":format!("s:{group}:{PAGE}")}]));
    }
    view
}

pub(crate) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    if page != PAGE {
        return None;
    }
    let tr = |ru, en| tr(cfg, ru, en);
    let list = ids(cfg);
    let mut body=tr("📢 <b>Обязательные подписки</b>\n\nДобавьте до пяти каналов или групп. Вы и бот должны быть там администраторами. Выберите наказание в пункте «Нет подписки».",
        "📢 <b>Required memberships</b>\n\nAdd up to five channels or groups. You and the bot must be administrators there. Choose the action under Not subscribed.").to_owned();
    let mut rows = vec![];
    let btn = |label: &str, op: &str, key: &str| json!({"text":label,"callback_data":format!("{op}:{group}:{key}")});
    for (i, id) in list.iter().enumerate() {
        let label = cfg["subscriptionTitles"][id.to_string()]
            .as_str()
            .unwrap_or_else(|| tr("Чат", "Chat"));
        let _ = write!(body, "\n\n{}. {} · <code>{id}</code>", i + 1, escape(label));
        let short = label.chars().take(32).collect::<String>();
        rows.push(json!([btn(
            &format!("➖ {}. {short}", i + 1),
            "sub",
            &format!("remove.{id}")
        )]));
    }
    if list.len() < MAX {
        rows.push(json!([btn(
            tr("➕ Добавить канал или группу", "➕ Add a channel or group"),
            "e",
            "subAdd"
        )]));
    }
    let how = if cfg["subscriptionAny"] == true {
        tr("Подписка хотя бы на один чат", "Join at least one chat")
    } else {
        tr("Подписка на все чаты", "Join all chats")
    };
    rows.push(json!([btn(how, "sub", "any")]));
    rows.push(json!([btn(
        tr("⚖️ Нет подписки · наказание", "⚖️ Not subscribed · action"),
        "s",
        "action_subscription"
    )]));
    let mark = if cfg["subscriptionSelf"] == true {
        "✅"
    } else {
        "❌"
    };
    rows.push(json!([btn(
        &format!(
            "{mark} {}",
            tr("Снять мут после подписки", "Unmute after joining")
        ),
        "sub",
        "self"
    )]));
    body.push_str(tr("\n\nПри автоматическом муте можно дать участнику кнопку повторной проверки. Она снимает только этот мут. Ссылки на закрытые чаты бот не публикует.",
        "\n\nOffer a recheck button after an automatic mute. It can only lift that specific mute. Private invite links are never published."));
    rows.push(json!([btn(tr("🔙 Назад", "🔙 Back"), "s", "checks")]));
    Some(json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}}))
}

pub(crate) fn prompt(key: &str) -> Option<String> {
    (key=="subAdd").then(||"Пришлите числовой ID, @имя или публичную ссылку вида https://t.me/channel. Для отмены — /cancel.".into())
}

fn address(raw: &str) -> Option<Value> {
    let raw = raw.trim();
    if let Ok(id) = raw.parse::<i64>() {
        return ((-4_503_599_627_370_495..0).contains(&id)).then_some(json!(id));
    }
    let name = raw
        .strip_prefix('@')
        .or_else(|| raw.strip_prefix("https://t.me/"))
        .or_else(|| raw.strip_prefix("t.me/"))?
        .trim_end_matches('/');
    ((3..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then_some(json!(format!("@{name}")))
}

impl App {
    pub(crate) async fn add_subscription(
        &self,
        group: i64,
        actor: i64,
        raw: &str,
    ) -> Result<Value> {
        let Some(address) = address(raw) else {
            bail!("Укажите ID или публичное имя чата. Пригласительные ссылки не подходят.")
        };
        let chat = self.api.call("getChat", json!({"chat_id":address})).await?;
        let id = num(&chat["id"]);
        ensure!(
            id < 0
                && id != group
                && matches!(text(&chat["type"]), "supergroup" | "group" | "channel")
                && (!address.is_number() || address == id),
            "Укажите другой канал или группу."
        );
        for uid in [actor, num(&self.bot["id"])] {
            let live = self
                .api
                .call("getChatMember", json!({"chat_id":id,"user_id":uid}))
                .await?;
            ensure!(
                live["user"]["id"] == uid
                    && matches!(text(&live["status"]), "creator" | "administrator"),
                "У вас и у бота должны быть права администратора в выбранном чате."
            );
        }
        let mut cfg = self.config(group)?;
        let mut list = ids(&cfg);
        ensure!(list.len() < MAX, "Можно добавить до пяти чатов.");
        ensure!(!list.contains(&id), "Этот чат уже есть в списке.");
        list.push(id);
        save_ids(&mut cfg, &list);
        let title = text(&chat["title"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        cfg["subscriptionTitles"][id.to_string()] =
            json!(title.chars().take(80).collect::<String>());
        Ok(cfg)
    }

    pub(crate) async fn subscription_action(
        &self,
        q: &Value,
        chat: &Value,
        action: &str,
        now: i64,
    ) -> Result<String> {
        let group = num(&chat["id"]);
        let mut cfg = self.config(group)?;
        match action {
            "any" => cfg["subscriptionAny"] = json!(cfg["subscriptionAny"] != true),
            "self" => cfg["subscriptionSelf"] = json!(cfg["subscriptionSelf"] != true),
            _ => {
                let Some(id) = action
                    .strip_prefix("remove.")
                    .and_then(|s| s.parse::<i64>().ok())
                else {
                    bail!(STALE)
                };
                let mut list = ids(&cfg);
                ensure!(list.contains(&id), STALE);
                list.retain(|v| *v != id);
                save_ids(&mut cfg, &list);
            }
        }
        self.store.save(group, &cfg, now)?;
        self.store.remove(&panel::pending(
            num(&q["message"]["chat"]["id"]),
            num(&q["from"]["id"]),
        ))?;
        self.settings_note(chat, &q["from"], &cfg, "subscription", now)
            .await;
        self.edit(&q["message"], render(group, &cfg, PAGE).unwrap())
            .await?;
        Ok(String::new())
    }
}

impl Context<'_> {
    async fn membership_at(&self, channel: i64, cache: bool) -> Option<bool> {
        let uid = self.actor();
        let key = format!("subscription-ok:{channel}:{uid}");
        if cache && matches!(self.store.get(&key, self.now), Ok(Value::Bool(true))) {
            return Some(true);
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":channel,"user_id":uid}))
            .await
            .ok()?;
        if live["user"]["id"] != uid {
            return None;
        }
        if present(&live) {
            if cache {
                let _ = self.store.put(&key, &json!(true), self.now + 20);
            }
            return Some(true);
        }
        if !(matches!(text(&live["status"]), "left" | "kicked")
            || (live["status"] == "restricted" && live["is_member"] == false))
        {
            return None;
        }
        // Telegram guarantees other users' membership status to admins.
        // Never punish on a negative result after losing that permission.
        let bot_id = num(&self.bot["id"]);
        let me = self
            .api
            .call("getChatMember", json!({"chat_id":channel,"user_id":bot_id}))
            .await
            .ok()?;
        if me["user"]["id"] != bot_id || me["status"] != "administrator" {
            return None;
        }
        Some(false)
    }

    pub(crate) async fn subscribed(&self, cache: bool) -> Option<bool> {
        let chats = ids(self.config);
        if chats.is_empty() {
            return None;
        }
        let results = join_all(chats.into_iter().map(|id| self.membership_at(id, cache))).await;
        let any = self.config["subscriptionAny"] == true;
        if results.contains(&Some(any)) {
            Some(any)
        } else if results.contains(&None) {
            None
        } else {
            Some(!any)
        }
    }

    pub(crate) async fn public_subscriptions(&self) -> Vec<Value> {
        let chats = ids(self.config);
        let results = join_all(chats.into_iter().map(|id| async move {
            let chat = self.api.call("getChat", json!({"chat_id":id})).await.ok()?;
            let handle = text(&chat["username"]);
            if chat["id"] != id
                || !handle.is_ascii()
                || !handle
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                || handle.is_empty()
            {
                return None;
            }
            Some(json!([{"text":format!("📢 @{handle}"),"url":format!("https://t.me/{handle}")}]))
        }))
        .await;
        results.into_iter().flatten().collect()
    }
}
