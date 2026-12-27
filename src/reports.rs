//! Reports have two linked messages: a private/staff notification and a public
//! receipt. Store only their IDs so the report text stays in Telegram.
use crate::app::{App, Context, num, present, text};
use anyhow::{Context as _, Result};
use serde_json::{Value, json};

const REPORT_TTL: i64 = 7 * 86_400;
const COOLDOWN: i64 = 60;

fn local<'a>(en: bool, ru: &'a str, english: &'a str) -> &'a str {
    if en { english } else { ru }
}

// @admin can occur anywhere in ordinary text. The trigger alone is not a reason.
fn reason(args: &str) -> String {
    args.split_whitespace()
        .filter(|s| {
            !s.trim_matches([',', '!', '.', ':'])
                .eq_ignore_ascii_case("@admin")
        })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(1000)
        .collect()
}

fn link(chat: &Value, message: i64, en: bool) -> String {
    if let Some(name) = chat["username"].as_str().filter(|s| !s.is_empty()) {
        return format!("https://t.me/{name}/{message}");
    }
    if let Some(id) = num(&chat["id"]).to_string().strip_prefix("-100") {
        return format!("https://t.me/c/{id}/{message}");
    }
    format!("{} {message}", local(en, "Сообщение", "Message"))
}

fn mentions(admins: &[Value], config: &Value) -> String {
    let mut list = Vec::new();
    for a in admins {
        let user = &a["user"];
        let id = num(&user["id"]);
        // Anonymous administrators must not be identified by a public mention.
        if id <= 0 || user["is_bot"] == true || a["is_anonymous"] == true {
            continue;
        }
        if !(a["status"] == "creator" && config["notifyOwner"] == true
            || a["status"] == "administrator" && config["notifyAdmins"] == true)
        {
            continue;
        }
        let name = text(&user["first_name"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let name = if name.is_empty() {
            id.to_string()
        } else {
            name.chars().take(28).collect()
        };
        let name = name
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        list.push(format!("<a href=\"tg://user?id={id}\">{name}</a>"));
    }
    list.join(", ")
}

fn ticket_key(data: &str) -> Option<String> {
    let token = data.strip_prefix("report:")?;
    (token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("ticket:{token}"))
}

fn can_moderate(member: &Value, role: &str) -> bool {
    member["status"] == "creator"
        || (member["status"] == "administrator" && member["can_restrict_members"] == true)
        || matches!(role, "moderator" | "cofounder")
}

impl Context<'_> {
    pub async fn report(&self, cmd: &Value) -> Result<()> {
        let config = self.config;
        if config["reports"] == false
            || config["reportTo"] == "off"
            || matches!(self.role, "owner" | "cofounder" | "moderator")
            || !self.allowed("report")
        {
            return Ok(());
        }
        let group = self.group();
        let reporter = self.actor();
        if self.role == "admin" {
            let member = self
                .api
                .call("getChatMember", json!({"chat_id":group,"user_id":reporter}))
                .await?;
            if member["user"]["id"] != reporter
                || !present(&member)
                || can_moderate(&member, self.role)
            {
                return Ok(());
            }
        }
        let cooldown = format!("report:{group}:{reporter}");
        if !self.store.get(&cooldown, self.now)?.is_null() {
            return Ok(());
        }
        let en = config["lang"] == "en";
        let reply = self.message["reply_to_message"]["message_id"]
            .as_i64()
            .filter(|id| *id > 0);
        let reason = reason(text(&cmd["args"]));
        if config["reportReply"] == true && reply.is_none() {
            self.send(
                local(
                    en,
                    "Ответьте на сообщение нарушителя командой /report.",
                    "Reply to the offending message with /report.",
                ),
                json!({}),
            )
            .await?;
            return Ok(());
        }
        if config["reportReason"] == true && reason.is_empty() {
            self.send(
                local(
                    en,
                    "Укажите причину жалобы после @admin или /report.",
                    "Include the reason after @admin or /report.",
                ),
                json!({}),
            )
            .await?;
            return Ok(());
        }
        let to_staff = config["reportTo"] == "staff";
        let admins = if !to_staff || config["notifyOwner"] == true || config["notifyAdmins"] == true
        {
            self.api
                .call("getChatAdministrators", json!({"chat_id":group}))
                .await?
        } else {
            json!([])
        };
        let admins = admins.as_array().map(Vec::as_slice).unwrap_or_default();
        let destination = if to_staff {
            let staff = num(&config["staffChat"]);
            if staff >= 0 || staff == group {
                self.send(
                    local(
                        en,
                        "Сначала выберите чат модераторов в /settings → Жалобы.",
                        "Choose a staff chat in /settings → Reports first.",
                    ),
                    json!({}),
                )
                .await?;
                return Ok(());
            }
            staff
        } else {
            let Some(owner) = admins
                .iter()
                .find(|m| m["status"] == "creator" && m["user"]["is_bot"] != true)
                .and_then(|m| m["user"]["id"].as_i64())
                .filter(|id| *id > 0)
            else {
                self.send(
                    local(
                        en,
                        "Не удалось определить владельца группы.",
                        "Could not identify the group owner.",
                    ),
                    json!({}),
                )
                .await?;
                return Ok(());
            };
            owner
        };
        let command = self.message["message_id"]
            .as_i64()
            .context("У сообщения нет ID")?;
        let original = reply.unwrap_or(command);
        let report = format!(
            "🆘 {} · {}\n{} {} ({reporter})\n{}\n{}",
            local(en, "Жалоба", "Report"),
            text(&self.chat["title"]),
            local(en, "От", "From"),
            text(&self.user["first_name"]),
            link(self.chat, original, en),
            reason
        );
        let data = format!("report:{:032x}", rand::random::<u128>());
        let key = ticket_key(&data).expect("internal report ID");
        let keyboard = json!({"inline_keyboard":[[{"text":local(en, "✅ Обработано", "✅ Resolve"), "callback_data":data}]]});
        let sent = self
            .api
            .send(
                destination,
                json!({"text":report.trim_end(),
            "link_preview_options":{"is_disabled":true},"reply_markup":keyboard}),
            )
            .await;
        let inbox = match sent {
            Ok(m) => m["message_id"]
                .as_i64()
                .context("Telegram не вернул ID отчёта")?,
            Err(_) => {
                let message = if to_staff {
                    local(
                        en,
                        "Не удалось передать жалобу. Проверьте доступ бота к группе персонала.",
                        "Delivery failed. Check the bot’s access to the staff chat.",
                    )
                } else {
                    local(
                        en,
                        "Не удалось передать жалобу. Владельцу группы нужно открыть личный чат с ботом и нажать «Старт».",
                        "Delivery failed. The owner needs to open a private chat with the bot and press Start.",
                    )
                };
                self.send(message, json!({})).await?;
                return Ok(());
            }
        };
        // The moderator can still act if posting a public receipt fails.
        let mut ticket = json!({"group":group,"reporter":reporter,"command":command,
            "destination":destination,"inbox":inbox,"en":en});
        self.store.put(&key, &ticket, self.now + REPORT_TTL)?;
        self.store
            .put(&cooldown, &json!(true), self.now + COOLDOWN)?;
        self.event(
            crate::audit::Event::Ticket,
            &format!("🆘 Жалоба на сообщение {original} · отправитель {reporter}"),
        )
        .await;
        let mut receipt = local(
            en,
            "✅ Жалоба передана модераторам.",
            "✅ Report sent to the moderation team.",
        )
        .to_owned();
        let tags = mentions(admins, config);
        if !tags.is_empty() {
            receipt.push('\n');
            receipt.push_str(&tags);
        }
        let result = self
            .send(
                &receipt,
                json!({"parse_mode":"HTML","reply_markup":keyboard,
            "reply_parameters":{"message_id":original,"allow_sending_without_reply":true}}),
            )
            .await?;
        ticket["receipt"] = result["message_id"].clone();
        self.store.put(&key, &ticket, self.now + REPORT_TTL)?;
        Ok(())
    }
}

impl App {
    pub async fn resolve_report(&self, q: &Value, now: i64) -> Result<String> {
        let stale = "Эта кнопка устарела или жалоба уже обработана.";
        let Some(key) = ticket_key(text(&q["data"])) else {
            return Ok(stale.into());
        };
        let ticket = self.store.get(&key, now)?;
        let en = ticket["en"] == true;
        let stale = local(
            en,
            stale,
            "The report has expired or has already been resolved.",
        );
        let group = num(&ticket["group"]);
        let dest = num(&ticket["destination"]);
        let message = &q["message"];
        let chat = num(&message["chat"]["id"]);
        let mid = num(&message["message_id"]);
        let user = num(&q["from"]["id"]);
        let inbox = chat == dest && mid == num(&ticket["inbox"]);
        let receipt = chat == group && mid == num(&ticket["receipt"]);
        if group >= 0
            || dest == 0
            || user <= 0
            || mid <= 0
            || q["from"]["is_bot"] == true
            || message["from"]["id"] != self.bot["id"]
            || !(inbox || receipt)
        {
            return Ok(stale.into());
        }
        let denied = local(
            en,
            "Обработать жалобу может только модератор этой группы.",
            "Only a moderator of this group can resolve the report.",
        );
        if user == num(&ticket["reporter"]) || (inbox && dest > 0 && user != dest) {
            return Ok(denied.into());
        }
        let actor = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":user}))
            .await?;
        let local_role = self.store.member(group, user)?;
        if actor["user"]["id"] != user
            || !present(&actor)
            || !can_moderate(&actor, text(&local_role["role"]))
            || (inbox && dest > 0 && actor["status"] != "creator")
        {
            return Ok(denied.into());
        }
        if inbox && dest < 0 {
            let team = self
                .api
                .call("getChatMember", json!({"chat_id":dest,"user_id":user}))
                .await?;
            if team["user"]["id"] != user || !present(&team) {
                return Ok(denied.into());
            }
        }
        let config = self.config(group)?;
        // Updates run serially. Consume before the first side effect so a stale
        // keyboard cannot delete unrelated messages or resolve the same report twice.
        self.store.remove(&key)?;
        let done = local(en, "✅ Жалоба обработана.", "✅ Report resolved.");
        let _ = self
            .api
            .call(
                "editMessageReplyMarkup",
                json!({
                    "chat_id":dest, "message_id":ticket["inbox"],
                    "reply_markup":{"inline_keyboard":[[{"text":done,"callback_data":q["data"]}]]}
                }),
            )
            .await;
        let receipt_id = num(&ticket["receipt"]);
        let mut deleted = false;
        if config["reportClean"] == true {
            for id in [num(&ticket["command"]), receipt_id] {
                if id > 0 {
                    let result = self
                        .api
                        .call("deleteMessage", json!({"chat_id":group,"message_id":id}))
                        .await;
                    if id == receipt_id {
                        deleted = result.is_ok()
                    }
                }
            }
        }
        if !deleted && receipt_id > 0 {
            let _ = self
                .api
                .call(
                    "editMessageText",
                    json!({"chat_id":group,"message_id":receipt_id,
                "text":done,"reply_markup":{"inline_keyboard":[]}}),
                )
                .await;
        }
        self.context(
            &json!({"id":group}),
            &q["from"],
            message,
            &config,
            "admin",
            now,
        )
        .event(
            crate::audit::Event::Ticket,
            &format!(
                "✅ Жалоба от {} обработана · модератор {user}",
                ticket["reporter"]
            ),
        )
        .await;
        Ok(done.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Api;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    use tgmoderator::storage::Store;

    type Calls = Rc<RefCell<Vec<(String, Value)>>>;
    const GROUP: i64 = -10012345;

    struct Test {
        app: App,
        calls: Calls,
        elevated: Rc<Cell<bool>>,
    }
    impl Test {
        fn new() -> Result<Self> {
            let calls = Calls::default();
            let log = calls.clone();
            let elevated = Rc::new(Cell::new(true));
            let allow = elevated.clone();
            let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
            api.mock = Some(Box::new(move |method, body| {
                let mut entries = log.borrow_mut();
                entries.push((method.into(), body.clone()));
                let user = num(&body["user_id"]);
                Ok(match method {
                    "getChatAdministrators" => json!([
                        {"user":{"id":10,"first_name":"A & B"},"status":"creator"},
                        {"user":{"id":20,"first_name":"<Admin>"},"status":"administrator"},
                        {"user":{"id":21,"first_name":"Secret"},"status":"administrator","is_anonymous":true},
                        {"user":{"id":999,"is_bot":true},"status":"administrator"}
                    ]),
                    "getChatMember" => {
                        let status = match (user, allow.get()) {
                            (10, true) => "creator",
                            (20 | 30, true) => "administrator",
                            _ => "member",
                        };
                        json!({"user":{"id":user},"status":status,"can_restrict_members":user!=30})
                    }
                    "sendMessage" => {
                        json!({"message_id":if body["chat_id"]==GROUP { 102 } else { 101 }})
                    }
                    _ => json!(true),
                })
            }));
            Ok(Self {
                app: App {
                    api,
                    store: Store::open(":memory:")?,
                    models: None,
                    bot: json!({"id":999}),
                },
                calls,
                elevated,
            })
        }

        fn events(&self, method: &str) -> Vec<Value> {
            self.calls
                .borrow()
                .iter()
                .filter(|(m, _)| m == method)
                .map(|(_, data)| data.clone())
                .collect()
        }

        async fn report(
            &self,
            cfg: &Value,
            uid: i64,
            role: &str,
            reply: bool,
            args: &str,
        ) -> Result<()> {
            let chat = json!({"id":GROUP,"title":"Группа","type":"supergroup"});
            let user = json!({"id":uid,"first_name":"Пользователь"});
            let mut message = json!({"message_id":77,"from":user,"chat":chat,"is_topic_message":true,"message_thread_id":55});
            if reply {
                message["reply_to_message"] = json!({"message_id":66})
            }
            self.app.store.save(GROUP, cfg, 100)?;
            self.app
                .context(&chat, &user, &message, cfg, role, 100)
                .report(&json!({"args":args}))
                .await
        }

        fn click(&self, destination: i64, uid: i64, mid: i64) -> Value {
            let sent = self.events("sendMessage");
            json!({"data":sent[0]["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
                "from":{"id":uid},"message":{"chat":{"id":destination},"message_id":mid,"from":{"id":999}}})
        }
    }

    #[tokio::test]
    async fn owner_delivery_and_in_group_mentions_are_independent() -> Result<()> {
        let test = Test::new()?;
        let cfg = json!({"notifyOwner":true,"notifyAdmins":true});
        test.report(&cfg, 42, "user", true, "@admin, флуд").await?;
        test.report(&cfg, 42, "user", true, "again").await?;
        let sent = test.events("sendMessage");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["chat_id"], 10);
        assert!(text(&sent[0]["text"]).ends_with("https://t.me/c/12345/66\nфлуд"));
        assert_eq!(sent[1]["chat_id"], GROUP);
        assert_eq!(sent[1]["message_thread_id"], 55);
        let receipt = text(&sent[1]["text"]);
        assert!(receipt.contains("A &amp; B"));
        assert!(receipt.contains("&lt;Admin&gt;"));
        assert!(!receipt.contains("Secret"));
        assert!(!receipt.contains("999"));
        assert!(!receipt.contains("флуд"));
        Ok(())
    }

    #[tokio::test]
    async fn reply_and_reason_checked_before_notification() -> Result<()> {
        let test = Test::new()?;
        let cfg = json!({"reportReply":true,"reportReason":true,"lang":"en"});
        test.report(&cfg, 42, "user", false, "spam").await?;
        test.report(&cfg, 42, "user", true, "@ADMIN!").await?;
        let sent = test.events("sendMessage");
        assert!(text(&sent[0]["text"]).contains("Reply"));
        assert!(text(&sent[1]["text"]).contains("reason"));
        assert!(test.events("getChatAdministrators").is_empty());
        test.report(&cfg, 42, "user", true, "bad link").await?;
        assert_eq!(test.events("sendMessage").len(), 4);
        Ok(())
    }

    #[tokio::test]
    async fn restricted_admin_can_report_but_moderators_and_ban_admins_cannot() -> Result<()> {
        let test = Test::new()?;
        let cfg = json!({"reports":true});
        for (uid, role) in [
            (10, "owner"),
            (20, "admin"),
            (42, "moderator"),
            (44, "cofounder"),
        ] {
            test.report(&cfg, uid, role, true, "spam").await?;
        }
        test.report(&json!({"reportTo":"off"}), 42, "user", true, "spam")
            .await?;
        assert!(test.events("sendMessage").is_empty());
        test.report(&cfg, 30, "admin", true, "spam").await?;
        assert_eq!(test.events("sendMessage").len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn forged_stale_and_demoted_callbacks_cannot_remove_messages() -> Result<()> {
        let test = Test::new()?;
        test.report(&json!({"reportClean":true}), 42, "user", true, "spam")
            .await?;
        let valid = test.click(10, 10, 101);
        assert!(text(&valid["data"]).len() <= 64);
        for fake in [
            test.click(10, 20, 101),
            test.click(10, 10, 999),
            test.click(-999, 10, 101),
            test.click(GROUP, 42, 102),
        ] {
            test.app.resolve_report(&fake, 120).await?;
        }
        test.elevated.set(false);
        test.app.resolve_report(&valid, 120).await?;
        assert!(test.events("deleteMessage").is_empty());
        test.elevated.set(true);
        test.app.resolve_report(&valid, 121).await?;
        test.app.resolve_report(&valid, 122).await?;
        assert_eq!(
            test.events("deleteMessage"),
            vec![
                json!({"chat_id":GROUP,"message_id":77}),
                json!({"chat_id":GROUP,"message_id":102})
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn staff_route_checks_original_rights_and_keeps_receipt_when_cleanup_is_off() -> Result<()>
    {
        let test = Test::new()?;
        let cfg = json!({"reportTo":"staff","staffChat":-10055,"lang":"en"});
        test.report(&cfg, 42, "user", false, "reason").await?;
        assert_eq!(test.events("sendMessage")[0]["chat_id"], -10055);
        let q = test.click(-10055, 88, 101);
        test.app.resolve_report(&q, 120).await?;
        assert!(test.events("editMessageText").is_empty());
        test.app.store.set_role(GROUP, 88, "moderator")?;
        test.app.resolve_report(&q, 121).await?;
        let edits = test.events("editMessageText");
        assert_eq!(edits[0]["chat_id"], GROUP);
        assert_eq!(edits[0]["message_id"], 102);
        assert!(text(&edits[0]["text"]).contains("resolved"));
        assert!(test.events("deleteMessage").is_empty());
        assert!(
            test.events("getChatMember")
                .iter()
                .any(|m| m["chat_id"] == -10055)
        );
        Ok(())
    }

    #[tokio::test]
    async fn group_receipt_can_be_resolved_by_another_moderator_once() -> Result<()> {
        let test = Test::new()?;
        test.report(&json!({}), 42, "user", true, "spam").await?;
        test.app
            .resolve_report(&test.click(GROUP, 20, 102), 121)
            .await?;
        test.app
            .resolve_report(&test.click(10, 10, 101), 122)
            .await?;
        assert_eq!(test.events("editMessageText").len(), 1);
        assert_eq!(test.events("editMessageReplyMarkup")[0]["chat_id"], 10);
        Ok(())
    }
}
