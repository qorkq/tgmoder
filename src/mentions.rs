//! Optional private mention alerts. Only Telegram entities identify a mention.
//! The local username index is a hint, never proof of the current owner.
use crate::app::{Context, num, present, text};
use anyhow::Result;
use serde_json::{Value, json};
use std::time::Duration;

const MAX_RECIPIENTS: usize = 3;
const RECIPIENT_COOLDOWN: i64 = 60;
const MESSAGE_TTL: i64 = 86_400;

pub fn render(chat: i64, config: &Value, page: &str) -> Option<Value> {
    if page != "mentions" {
        return None;
    }
    let on = config["notifyMentions"] == true;
    let (title, explanation, enable, disable, filter, back) = if config["lang"] == "en" {
        (
            "🛎 Mentions",
            "When someone mentions a member, I can send that member a private link to the message. Only members who have already messaged me can receive alerts. I do not copy the message text.",
            "✔️ Enable",
            "✖️ Disable",
            "🔢 Mention limit",
            "🔙 Back",
        )
    } else {
        (
            "🛎 Упоминание",
            "Если участника упомянут в группе, я могу отправить ему в личку ссылку на сообщение. Уведомления получают только те, кто уже писал мне в личку. Текст сообщения я не пересылаю.",
            "✔️ Включить",
            "✖️ Отключить",
            "🔢 Лимит упоминаний",
            "🔙 Назад",
        )
    };
    let status = match (config["lang"] == "en", on) {
        (true, true) => "✅ Enabled",
        (true, false) => "❌ Disabled",
        (false, true) => "✅ Включено",
        (false, false) => "❌ Отключено",
    };
    Some(json!({
        "text":format!("<b>{title}</b>\n\n{explanation}\n\n<b>{status}</b>"),
        "parse_mode":"HTML",
        "reply_markup":{"inline_keyboard":[
            [
                {"text":enable,"callback_data":format!("t:{chat}:notifyMentions.on")},
                {"text":disable,"callback_data":format!("t:{chat}:notifyMentions.off")}
            ],
            [{"text":filter,"callback_data":format!("s:{chat}:mention_filter")}],
            [{"text":back,"callback_data":format!("s:{chat}:main")}]
        ]}
    }))
}

fn link(message: &Value) -> Option<String> {
    let chat = &message["chat"];
    let id = message["message_id"].as_i64().filter(|id| *id > 0)?;
    if chat["type"] != "supergroup" {
        return None;
    }
    // A member-only permalink remains valid when a group changes its username.
    let group = chat["id"].as_i64()?.to_string();
    if let Some(internal) = group.strip_prefix("-100").filter(|s| !s.is_empty()) {
        return Some(format!("https://t.me/c/{internal}/{id}"));
    }
    let username = chat["username"].as_str()?;
    ((1..=32).contains(&username.len())
        && username
            .bytes()
            .all(|b| b == b'_' || b.is_ascii_alphanumeric()))
    .then(|| format!("https://t.me/{username}/{id}"))
}

fn entity_text(units: &[u16], entity: &Value) -> Option<String> {
    let start = usize::try_from(entity["offset"].as_u64()?).ok()?;
    let len = usize::try_from(entity["length"].as_u64()?).ok()?;
    let span = units.get(start..start.checked_add(len)?)?;
    // Reject invalid UTF-16, including a range that splits an emoji in half.
    String::from_utf16(span)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

struct Target {
    id: i64,
    handle: Option<String>,
}

impl Target {
    fn verified(&self, member: &Value) -> bool {
        let user = &member["user"];
        present(member)
            && user["id"] == self.id
            && user["is_bot"] == false
            && self
                .handle
                .as_deref()
                .is_none_or(|expected| text(&user["username"]).eq_ignore_ascii_case(expected))
    }
}

impl Context<'_> {
    /// A failed private delivery must not disrupt moderation or reveal whether
    /// the member has started or blocked the bot.
    pub async fn notify_mentions(&self) {
        let m = self.message;
        if self.config["notifyMentions"] != true
            || self.group() >= 0
            || m["chat"]["id"] != self.group()
            || self.actor() <= 0
            || m["from"]["id"] != self.actor()
            || m["from"]["is_bot"] == true
            || self.bot["id"] == self.actor()
            || m["is_automatic_forward"] == true
            || [
                "edit_date",
                "sender_chat",
                "guest_bot_caller_user",
                "guest_bot_caller_chat",
                "via_bot",
                "sender_business_bot",
                "forward_origin",
            ]
            .iter()
            .any(|key| !m[*key].is_null())
        {
            return;
        }
        let (content, entities) = if let Some(body) = m["text"].as_str() {
            (body, &m["entities"])
        } else {
            (text(&m["caption"]), &m["caption_entities"])
        };
        let Some(entities) = entities.as_array().filter(|items| !items.is_empty()) else {
            return;
        };
        let Some(url) = link(m) else { return };
        // Updates are processed serially. A slow Bot API must not hold up the
        // next moderation action for up to six individual network timeouts.
        let _ = tokio::time::timeout(
            Duration::from_secs(6),
            self.deliver_mentions(content, entities, &url),
        )
        .await;
    }

    async fn deliver_mentions(&self, body: &str, entities: &[Value], url: &str) -> Result<()> {
        let units = body.encode_utf16().collect::<Vec<_>>();
        let group = self.group();
        let mut targets: Vec<Target> = Vec::new();
        for entity in entities {
            let ty = text(&entity["type"]);
            if !matches!(ty, "mention" | "text_mention") {
                continue;
            }
            let Some(span) = entity_text(&units, entity) else {
                continue;
            };
            let (id, handle) = if ty == "mention" {
                let Some(handle) = span.strip_prefix('@').filter(|s| {
                    (1..=32).contains(&s.len())
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                }) else {
                    continue;
                };
                let known = self.store.by_username(group, handle)?;
                (num(&known["id"]), Some(handle.to_owned()))
            } else {
                if entity["user"]["is_bot"] == true {
                    continue;
                }
                (num(&entity["user"]["id"]), None)
            };
            if id <= 0 || id == self.actor() || self.bot["id"] == id {
                continue;
            }
            if let Some(other) = targets.iter_mut().find(|t| t.id == id) {
                // A text_mention identifies the person directly, even if
                // another mention in the message used a stale username.
                if handle.is_none() {
                    other.handle = None;
                }
                continue;
            }
            if self.store.get(&format!("private:{id}"), self.now)? != true {
                continue;
            }
            targets.push(Target { id, handle });
            if targets.len() == MAX_RECIPIENTS {
                break;
            }
        }
        if targets.is_empty() {
            return Ok(());
        }
        let once = format!(
            "mention:message:{group}:{}",
            num(&self.message["message_id"])
        );
        if !self.store.get(&once, self.now)?.is_null() {
            return Ok(());
        }
        self.store
            .put(&once, &json!(true), self.now + MESSAGE_TTL)?;
        for target in targets {
            let id = target.id;
            let cooldown = format!("mention:recipient:{id}");
            if !self.store.get(&cooldown, self.now)?.is_null() {
                continue;
            }
            let Ok(live) = self
                .api
                .call("getChatMember", json!({"chat_id":group,"user_id":id}))
                .await
            else {
                continue;
            };
            if !target.verified(&live) {
                continue;
            }
            let language = self.store.get(&format!("language:{id}"), self.now)?;
            let title = if language.as_str().unwrap_or(text(&self.config["lang"])) == "en" {
                "🛎 You were mentioned in a group."
            } else {
                "🛎 Вас упомянули в группе."
            };
            self.store
                .put(&cooldown, &json!(true), self.now + RECIPIENT_COOLDOWN)?;
            let _ = self
                .api
                .send(
                    id,
                    json!({"text":format!("{title}\n{url}"),
                "link_preview_options":{"is_disabled":true}}),
                )
                .await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::Api, app::App};
    use std::{cell::RefCell, rc::Rc};
    use tgmoderator::storage::Store;

    const GROUP: i64 = -1001234567890;
    type Calls = Rc<RefCell<Vec<(String, Value)>>>;

    struct Fixture {
        app: App,
        calls: Calls,
    }

    impl Fixture {
        fn new() -> Result<Self> {
            let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
            let calls = Calls::default();
            let events = calls.clone();
            api.mock = Some(Box::new(move |method, payload| {
                events.borrow_mut().push((method.into(), payload.clone()));
                match method {
                    "getChatMember" => {
                        assert_eq!(payload["chat_id"], GROUP);
                        let id = num(&payload["user_id"]);
                        if id == 63 {
                            anyhow::bail!("membership lookup failed");
                        }
                        Ok(json!({
                            "status":match id {60=>"left", 61|64=>"restricted",_=>"member"},
                            "is_member":id == 64,
                            "user":{"id":if id==62 {8} else {id},
                                "is_bot":id==65,"username":if id==11 {"Alice"} else {"NewHandle"}}
                        }))
                    }
                    "sendMessage" if payload["chat_id"] == 66 => anyhow::bail!("blocked"),
                    "sendMessage" => Ok(json!({"message_id":42})),
                    _ => panic!("unexpected method {method}"),
                }
            }));
            let store = Store::open(":memory:")?;
            for id in [11, 12, 13, 14, 15, 60, 61, 62, 63, 64, 65, 66] {
                store.put(&format!("private:{id}"), &json!(true), 0)?;
            }
            store.observe(
                GROUP,
                &json!({"id":11,"username":"alice","first_name":"Alice"}),
                1,
                "message",
            )?;
            store.observe(
                GROUP,
                &json!({"id":12,"username":"Stale","first_name":"Old"}),
                1,
                "message",
            )?;
            Ok(Self {
                app: App {
                    api,
                    store,
                    models: None,
                    bot: json!({"id":999}),
                },
                calls,
            })
        }

        fn events(&self, method: &str) -> Vec<Value> {
            self.calls
                .borrow()
                .iter()
                .filter(|(name, _)| name == method)
                .map(|(_, payload)| payload.clone())
                .collect()
        }

        async fn run(&self, message: &Value, config: &Value, now: i64) {
            self.app
                .context(
                    &message["chat"],
                    &message["from"],
                    message,
                    config,
                    "user",
                    now,
                )
                .notify_mentions()
                .await;
        }
    }

    fn message(mid: i64, ids: &[i64]) -> Value {
        let entries: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                json!({
                    "type":"text_mention","offset":index,"length":1,"user":{"id":id,"is_bot":false}
                })
            })
            .collect();
        json!({"chat":{"id":GROUP,"type":"supergroup","title":"Private Title"},
            "from":{"id":7,"is_bot":false},"message_id":mid,
            "text":"Я".repeat(ids.len()),"entities":entries})
    }

    #[test]
    fn notice_menu_is_separate_from_moderation() {
        let menu = render(-1, &json!({"mentions":"warn"}), "mentions").unwrap();
        assert!(text(&menu["text"]).contains("Отключено"));
        let rows = &menu["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][0]["callback_data"], "t:-1:notifyMentions.on");
        assert_eq!(rows[0][1]["callback_data"], "t:-1:notifyMentions.off");
        assert_eq!(rows[1][0]["callback_data"], "s:-1:mention_filter");
        assert_eq!(rows[2][0]["callback_data"], "s:-1:main");
        let english = render(-1, &json!({"notifyMentions":true,"lang":"en"}), "mentions").unwrap();
        assert!(text(&english["text"]).contains("Enabled"));
        assert!(render(-1, &json!({}), "mention_filter").is_none());
    }

    #[tokio::test]
    async fn utf16_caption_and_named_entities_send_only_one_link_per_member() -> Result<()> {
        let fixture = Fixture::new()?;
        let cfg = json!({"notifyMentions":true});
        let mut m = message(77, &[]);
        m["text"] = Value::Null;
        m["caption"] = json!("🙂 @aLIce Белла secret");
        m["caption_entities"] = json!([
            {"type":"mention","offset":3,"length":6},
            {"type":"text_mention","offset":10,"length":5,"user":{"id":13}},
            {"type":"text_mention","offset":10,"length":5,"user":{"id":13}},
            {"type":"text_mention","offset":1,"length":1,"user":{"id":14}},
            {"type":"text_mention","offset":0,"length":1,"user":{"id":15}},
            {"type":"text_mention","offset":1,"length":u64::MAX,"user":{"id":15}}
        ]);
        fixture.app.store.put("language:13", &json!("en"), 0)?;
        fixture.run(&m, &cfg, 100).await;
        fixture.run(&m, &cfg, 800).await;
        let alerts = fixture.events("sendMessage");
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0]["chat_id"], 11);
        assert_eq!(alerts[1]["chat_id"], 13);
        assert!(text(&alerts[1]["text"]).contains("You were mentioned"));
        for dm in alerts {
            assert!(text(&dm["text"]).ends_with("https://t.me/c/1234567890/77"));
            assert_eq!(dm["link_preview_options"]["is_disabled"], true);
            for s in ["secret", "Private Title", "aLIce", "Белла"] {
                assert!(!dm.to_string().contains(s));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn stale_handle_missing_membership_and_failed_lookup_are_skipped() -> Result<()> {
        let fixture = Fixture::new()?;
        let cfg = json!({"notifyMentions":true});
        let mut m = message(1, &[]);
        m["text"] = json!("@Stale @unknown");
        m["entities"] = json!([
            {"type":"mention","offset":0,"length":6},
            {"type":"mention","offset":7,"length":8}
        ]);
        fixture.run(&m, &cfg, 100).await;
        assert_eq!(fixture.events("getChatMember").len(), 1);
        assert_eq!(fixture.events("getChatMember")[0]["user_id"], 12);
        fixture.run(&message(2, &[60, 61, 62]), &cfg, 101).await;
        fixture.run(&message(3, &[63, 65, 64]), &cfg, 102).await;
        let alerts = fixture.events("sendMessage");
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0]["chat_id"], 64);
        Ok(())
    }

    #[tokio::test]
    async fn no_dm_without_private_history_and_no_alerts_for_nonordinary_updates() -> Result<()> {
        let fixture = Fixture::new()?;
        let cfg = json!({"notifyMentions":true});
        fixture.run(&message(1, &[11]), &json!({}), 100).await;
        fixture.run(&message(2, &[7, 999, 19]), &cfg, 100).await;
        for (idx, field) in [
            "guest_bot_caller_user",
            "guest_bot_caller_chat",
            "sender_chat",
            "edit_date",
            "via_bot",
            "forward_origin",
            "sender_business_bot",
            "is_automatic_forward",
        ]
        .iter()
        .enumerate()
        {
            let mut m = message(10 + idx as i64, &[11]);
            m[*field] = json!(true);
            fixture.run(&m, &cfg, 100).await;
        }
        let mut m = message(26, &[11]);
        m["from"]["is_bot"] = json!(true);
        fixture.run(&m, &cfg, 100).await;
        m["from"]["is_bot"] = json!(false);
        m["chat"]["type"] = json!("group");
        fixture.run(&m, &cfg, 100).await;
        m["chat"]["type"] = json!("supergroup");
        m["text"] = json!("@Alice");
        m["entities"] = json!([]);
        fixture.run(&m, &cfg, 100).await;
        assert!(fixture.calls.borrow().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn caps_attempts_and_contains_private_delivery_failures() -> Result<()> {
        let fixture = Fixture::new()?;
        let cfg = json!({"notifyMentions":true});
        fixture
            .run(&message(1, &[66, 11, 11, 13, 14, 15]), &cfg, 100)
            .await;
        let sent = fixture.events("sendMessage");
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2]["chat_id"], 13);
        fixture.run(&message(2, &[66, 11, 13]), &cfg, 159).await;
        assert_eq!(fixture.events("getChatMember").len(), 3);
        fixture.run(&message(3, &[11]), &cfg, 160).await;
        assert_eq!(fixture.events("sendMessage").len(), 4);
        Ok(())
    }
}
