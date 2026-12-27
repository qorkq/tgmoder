//! Exercise full Telegram updates against an in-memory copy of the real schema.
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct Fixture {
    app: App,
    admin: Rc<Cell<bool>>,
    calls: Rc<RefCell<Vec<(String, Value)>>>,
}

impl Fixture {
    fn new() -> Result<Self> {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        let admin = Rc::new(Cell::new(true));
        let elevated = admin.clone();
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        api.mock = Some(Box::new(move |method, body| {
            log.borrow_mut().push((method.into(), body.clone()));
            let uid = &body["user_id"];
            Ok(match method {
                "getChatMember" => {
                    let status = if uid == 10 && elevated.get() {
                        "administrator"
                    } else {
                        "member"
                    };
                    json!({"status":status,"can_change_info":true, "user":{"id":uid,"first_name":"Test"}})
                }
                "getChat" => json!({"id":body["chat_id"],"title":"Группа","type":"supergroup"}),
                "sendMessage" => json!({"chat":{"id":body["chat_id"]},"message_id":88}),
                "getMyCommands" if body["scope"]["type"] == "all_group_chats" => {
                    json!([{"command":"existing"}])
                }
                "getMyCommands" => json!([]),
                _ => json!(true),
            })
        }));
        let app = App {
            api,
            store: Store::open(":memory:")?,
            bot: json!({"id":999,"username":"ExampleBot","first_name":"Test & demo"}),
        };
        Ok(Self { app, admin, calls })
    }

    fn requests(&self, method: &str) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(k, _)| k == method)
            .map(|(_, v)| v.clone())
            .collect()
    }

    async fn message(&self, chat: i64, user: i64, mid: i64, body: &str) -> Result<()> {
        self.app
            .update(
                &json!({"message":{
                    "chat":chat_info(chat),"from":{"id":user,"first_name":"Test"},
                    "message_id":mid,"text":body,"date":100
                }}),
                100,
            )
            .await
    }

    async fn click(&self, chat: i64, user: i64, data: &str) -> Result<()> {
        self.app
            .update(
                &json!({"callback_query":{
                    "id":"query","from":{"id":user},"data":data,
                    "message":{"chat":chat_info(chat),"from":{"id":999},"message_id":88}
                }}),
                100,
            )
            .await
    }
}

fn chat_info(id: i64) -> Value {
    json!({"id":id, "type":if id>0 {"private"} else {"supergroup"}, "title":"Test"})
}

#[tokio::test]
async fn onboarding_and_private_settings_link() -> Result<()> {
    let f = Fixture::new()?;
    f.message(10, 10, 1, "/start").await?;
    f.message(-1001, 10, 2, "/settings@ExampleBot").await?;
    f.message(10, 10, 3, "/start settings_-1001").await?;
    let sent = f.requests("sendMessage");
    assert_eq!(sent.len(), 3);
    assert!(text(&sent[0]["text"]).contains("Test &amp; demo"));
    assert_eq!(
        sent[1]["reply_markup"]["inline_keyboard"][1][0]["url"],
        "https://t.me/ExampleBot?start=settings_-1001"
    );
    assert_eq!(sent[2]["chat_id"], 10);
    assert!(sent[2]["reply_markup"].to_string().contains("s:-1001:"));
    Ok(())
}

#[tokio::test]
async fn private_editor_rechecks_rights_on_every_change() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "e:-1001:rules").await?;
    f.message(10, 10, 1, "Без спама").await?;
    assert_eq!(f.app.config(-1001)?["rules"], "Без спама");
    assert_eq!(f.app.config(-1002)?["rules"], "");
    f.click(10, 10, "e:-1001:rules").await?;
    f.admin.set(false);
    assert!(f.message(10, 10, 2, "Подмена").await.is_err());
    f.click(10, 10, "t:-1001:welcomeOn").await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["rules"], "Без спама");
    assert_eq!(cfg["welcomeOn"], false);
    Ok(())
}

#[tokio::test]
async fn group_input_requires_reply_and_recognizes_cancel_aliases() -> Result<()> {
    let f = Fixture::new()?;
    f.click(-1001, 10, "e:-1001:rules").await?;
    f.message(-1001, 10, 1, "Посторонний разговор").await?;
    assert_eq!(f.app.config(-1001)?["rules"], "");
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":3,"from":{"id":10},
        "reply_to_message":{"message_id":88},"text":"Правила группы"}}),
            101,
        )
        .await?;
    for cancel in ["/cancel@ExampleBot", ".отмена", "/отмена"] {
        f.click(10, 10, "e:-1001:rules").await?;
        f.message(10, 10, 4, cancel).await?;
        f.message(10, 10, 5, "Привет").await?;
    }
    assert_eq!(f.app.config(-1001)?["rules"], "Правила группы");
    Ok(())
}

#[tokio::test]
async fn ordinary_members_cannot_ban_or_reuse_admin_buttons() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 11, 1, "/ban 12").await?;
    f.click(-1001, 11, "t:-1001:welcomeOn").await?;
    f.click(-1002, 10, "t:-1001:welcomeOn").await?;
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("editMessageText").is_empty());
    assert_eq!(f.app.config(-1001)?["welcomeOn"], false);
    assert_eq!(f.requests("answerCallbackQuery").len(), 2);
    Ok(())
}

#[tokio::test]
async fn temporary_restrictions_and_kicks_use_distinct_api_options() -> Result<()> {
    let f = Fixture::new()?;
    let before = Utc::now().timestamp();
    f.message(-1001, 10, 1, "/мут 42 15м флуд").await?;
    f.message(-1001, 10, 2, "/kick 42").await?;
    f.message(-1001, 10, 3, "/unban 42").await?;
    f.message(-1001, 10, 4, "/ban 42 5s").await?;
    let restrictions = f.requests("restrictChatMember");
    assert_eq!(restrictions.len(), 1);
    let mute = &restrictions[0];
    assert_eq!(mute["user_id"], 42);
    assert_eq!(mute["permissions"]["can_send_messages"], false);
    assert!((before + 900..=Utc::now().timestamp() + 900).contains(&num(&mute["until_date"])));
    let unbans = f.requests("unbanChatMember");
    assert_eq!(unbans[0]["only_if_banned"], false);
    assert_eq!(unbans[1]["only_if_banned"], true);
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn flood_counts_are_per_user_and_group_and_protect_admins() -> Result<()> {
    let f = Fixture::new()?;
    for i in 1..=4 {
        f.message(-1001, 11, i, "Текст").await?;
    }
    f.message(-1001, 12, 5, "Текст").await?;
    f.message(-1002, 11, 6, "Текст").await?;
    assert!(f.requests("getChatMember").is_empty());
    f.message(-1001, 11, 7, "Текст").await?;
    for i in 8..=12 {
        f.message(-1001, 10, i, "Текст").await?;
    }
    assert_eq!(
        f.requests("deleteMessage"),
        vec![json!({"chat_id":-1001,"message_id":7})]
    );
    Ok(())
}

#[tokio::test]
async fn three_warnings_trigger_one_mute_then_reset() -> Result<()> {
    let f = Fixture::new()?;
    for i in 1..=3 {
        f.message(-1001, 10, i, "/warn 42").await?;
    }
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 0);
    Ok(())
}

#[tokio::test]
async fn challenge_uses_temporary_private_chat_and_only_works_once() -> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .save(-1001, &json!({"approval":"captcha"}), 99)?;
    f.app.update(&json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42000}}),100).await?;
    let state = f.app.store.get("captcha:-1001:42", 100)?;
    let data = format!("c:-1001:42:{}:{}", text(&state["nonce"]), state["correct"]);
    f.click(42000, 43, &data).await?;
    f.click(42, 42, &data).await?;
    assert!(f.requests("approveChatJoinRequest").is_empty());
    f.click(42000, 42, &data).await?;
    f.click(42000, 42, &data).await?;
    assert_eq!(
        f.requests("approveChatJoinRequest"),
        vec![json!({"chat_id":-1001,"user_id":42})]
    );
    Ok(())
}

#[tokio::test]
async fn command_menu_preserves_existing_customizations() -> Result<()> {
    let f = Fixture::new()?;
    menu::initialize(&f.app.api).await?;
    let menus = f.requests("setMyCommands");
    assert_eq!(menus.len(), 2);
    assert_eq!(menus[0]["scope"]["type"], "all_private_chats");
    assert_eq!(menus[1]["scope"]["type"], "all_chat_administrators");
    Ok(())
}

#[tokio::test]
async fn language_choice_is_private_to_the_user() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "h:home_en").await?;
    f.message(10, 10, 1, "/help").await?;
    f.message(11, 11, 1, "/help").await?;
    f.click(10, 10, "h:home").await?;
    f.message(10, 10, 2, "/help").await?;
    let sent = f.requests("sendMessage");
    assert!(sent[0].to_string().contains("h:basic_en"));
    assert!(!sent[1].to_string().contains("h:basic_en"));
    assert!(!sent[2].to_string().contains("h:basic_en"));
    Ok(())
}
