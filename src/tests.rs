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
                    json!({"status":status,"can_change_info":true,"can_restrict_members":true,"can_delete_messages":true,"can_pin_messages":true,"user":{"id":uid,"first_name":"Test"}})
                }
                "getChat" => {
                    json!({"id":body["chat_id"],"title":"Группа","type":"supergroup","permissions":app::permissions(true)})
                }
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
            models: None,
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

#[tokio::test]
async fn custom_responses_and_aliases_use_the_group_and_sender_rights() -> Result<()> {
    let f = Fixture::new()?;
    for (key, body) in [
        ("custom", "/site = Страница {name}"),
        ("replies", "Добрый день = Привет, {name}!"),
        ("aliases", "/тишина = /mute"),
    ] {
        f.click(10, 10, &format!("e:-1001:bind_{key}_add")).await?;
        f.message(10, 10, 1, body).await?;
    }
    f.message(-1001, 11, 2, "!site").await?;
    f.message(-1001, 11, 3, "добрый ДЕНЬ").await?;
    let sent = f.requests("sendMessage");
    assert_eq!(sent[sent.len() - 2]["text"], "Страница Test");
    assert_eq!(sent.last().unwrap()["text"], "Привет, Test!");
    f.message(-1002, 11, 4, "!site").await?;
    assert_eq!(f.requests("sendMessage").len(), sent.len());
    f.message(-1001, 11, 5, "/тишина 15 1ч").await?;
    assert!(f.requests("restrictChatMember").is_empty());
    f.message(-1001, 10, 6, "/тишина 15 1ч").await?;
    assert_eq!(f.requests("restrictChatMember")[0]["user_id"], 15);
    Ok(())
}

#[tokio::test]
async fn magic_uses_the_sticker_senders_permissions() -> Result<()> {
    let f = Fixture::new()?;
    let sticker = json!({"file_unique_id":"sticker1"});
    let mut bind = json!({"message":{"chat":chat_info(-1001),"message_id":1,"from":{"id":11},
        "reply_to_message":{"message_id":2,"sticker":sticker},"text":"/magic !mute 15м"}});
    f.app.update(&bind, 100).await?;
    assert!(f.app.config(-1001)?["magic"]["sticker1"].is_null());
    bind["message"]["from"]["id"] = 10.into();
    f.app.update(&bind, 101).await?;
    assert_eq!(f.app.config(-1001)?["magic"]["sticker1"], "mute 15м");
    let send = |from| {
        json!({"message":{"chat":chat_info(-1001),"message_id":3,"from":{"id":from},
        "reply_to_message":{"message_id":4,"from":{"id":42}},"sticker":sticker}})
    };
    f.app.update(&send(11), 102).await?;
    assert!(f.requests("restrictChatMember").is_empty());
    f.app.update(&send(10), 103).await?;
    assert_eq!(f.requests("restrictChatMember")[0]["user_id"], 42);
    f.click(10, 10, "t:-1001:magicOn.off").await?;
    f.app.update(&send(10), 104).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    bind["message"]["text"] = "/unmagic".into();
    f.app.update(&bind, 105).await?;
    assert!(f.app.config(-1001)?["magic"]["sticker1"].is_null());
    Ok(())
}

#[tokio::test]
async fn service_switches_and_edits_apply_only_to_matching_messages() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "t:-1001:deletePins").await?;
    f.click(10, 10, "t:-1001:deleteEdited").await?;
    for (key, id) in [("new_chat_title", 41), ("pinned_message", 42)] {
        f.app.update(&json!({"message":{"chat":chat_info(-1001),"sender_chat":chat_info(-1001),"message_id":id,(key):"test"}}),100).await?;
    }
    for id in [10, 11] {
        f.app.update(&json!({"edited_message":{"chat":chat_info(-1001),"from":{"id":id},"message_id":id,"text":"/ban 42"}}),100).await?;
    }
    assert!(f.requests("banChatMember").is_empty());
    assert_eq!(
        f.requests("deleteMessage"),
        vec![
            json!({"chat_id":-1001,"message_id":42}),
            json!({"chat_id":-1001,"message_id":11})
        ]
    );
    Ok(())
}

#[tokio::test]
async fn rules_editor_sends_a_private_photo_caption_and_link() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "e:-1001:rules").await?;
    f.message(10, 10, 1, "{name}, привет!").await?;
    f.click(10, 10, "b:-1001:rules").await?;
    f.message(10, 10, 2, "Подробнее - https://example.org/rules")
        .await?;
    f.click(10, 10, "m:-1001:rules").await?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":3,
        "photo":[{"file_id":"thumb"},{"file_id":"original"}]}}),
            100,
        )
        .await?;
    f.message(-1001, 11, 4, "/rules").await?;
    assert!(f.requests("sendPhoto").is_empty());
    f.click(10, 10, "t:-1001:accessRules.private").await?;
    f.message(-1001, 11, 5, "/rules").await?;
    let photo = &f.requests("sendPhoto")[0];
    assert_eq!(photo["chat_id"], 11);
    assert_eq!(photo["caption"], "Test, привет!");
    assert_eq!(photo["photo"], "original");
    assert_eq!(
        photo["reply_markup"]["inline_keyboard"][0][0]["url"],
        "https://example.org/rules"
    );
    f.click(10, 10, "t:-1001:accessRules.off").await?;
    f.message(-1001, 10, 6, "/rules").await?;
    assert_eq!(f.requests("sendPhoto").len(), 1);
    Ok(())
}

#[tokio::test]
async fn only_permitted_anonymous_commands_run_and_guest_output_never_can() -> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(10);
    owner.borrow_mut()["status"] = json!("creator");
    let mut m = json!({"chat":chat_info(-1001),"message_id":1,"sender_chat":chat_info(-1001),
        "from":{"id":1087968824,"is_bot":true},"text":"/mute 42 5м"});
    f.app.update(&json!({"message":m}), 100).await?;
    f.click(10, 10, "t:-1001:anonBan").await?;
    f.app.update(&json!({"edited_message":m}), 100).await?;
    m["guest_bot_caller_user"] = json!({"id":10});
    f.app.update(&json!({"message":m}), 100).await?;
    m["guest_bot_caller_user"] = Value::Null;
    m["sender_chat"] = json!({"id":-1002,"type":"channel"});
    f.app.update(&json!({"message":m}), 100).await?;
    assert!(f.requests("restrictChatMember").is_empty());
    m["sender_chat"] = chat_info(-1001);
    f.app.update(&json!({"message":m}), 100).await?;
    assert_eq!(f.requests("restrictChatMember")[0]["user_id"], 42);
    m["text"] = "/role 42 moderator".into();
    f.app.update(&json!({"message":m}), 100).await?;
    assert_ne!(f.app.store.member(-1001, 42)?["role"], "moderator");
    Ok(())
}

#[tokio::test]
async fn linked_channel_posts_receive_one_reply_and_no_commands() -> Result<()> {
    let f = Fixture::new()?;
    let post = json!({"message_id":15,"chat":chat_info(-1001),"is_automatic_forward":true,
        "sender_chat":{"id":-1002,"type":"channel"},"text":"/ban 42"});
    f.app.store.save(
        -1001,
        &json!({"commentOn":true,"commentText":"Обсуждение","discussionAction":"unpin"}),
        99,
    )?;
    for event in ["message", "edited_message", "message"] {
        f.app.update(&json!({(event):post}), 100).await?;
    }
    assert!(f.requests("banChatMember").is_empty());
    assert_eq!(
        f.requests("unpinChatMessage"),
        vec![json!({"chat_id":-1001,"message_id":15})]
    );
    let replies = f.requests("sendMessage");
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["text"], "Обсуждение");
    assert_eq!(replies[0]["reply_parameters"]["message_id"], 15);
    f.click(10, 10, "t:-1001:discussionAction.delete").await?;
    let mut next = post;
    next["message_id"] = 16.into();
    f.app.update(&json!({"message":next}), 101).await?;
    assert_eq!(f.requests("deleteMessage")[0]["message_id"], 16);
    assert_eq!(f.requests("sendMessage").len(), 1);
    Ok(())
}

#[tokio::test]
async fn only_admin_can_redirect_group_announcements() -> Result<()> {
    let f = Fixture::new()?;
    let topic = |uid| {
        json!({"message":{"message_id":10,"chat":chat_info(-1001),
        "message_thread_id":77,"is_topic_message":true,"from":{"id":uid},"text":"/topic_default"}})
    };
    f.app.update(&topic(11), 101).await?;
    assert!(f.app.config(-1001)?["defaultTopic"].is_null());
    f.app.update(&topic(10), 102).await?;
    assert_eq!(f.app.config(-1001)?["defaultTopic"], 77);
    f.click(10, 10, "t:-1001:welcomeOn.on").await?;
    f.app
        .update(
            &json!({"message":{"message_id":11,"from":{"id":10},"chat":chat_info(-1001),
        "new_chat_members":[{"id":13,"first_name":"Тест","is_bot":false}]}}),
            103,
        )
        .await?;
    assert_eq!(
        f.requests("sendMessage").last().unwrap()["message_thread_id"],
        77
    );
    f.message(-1001, 10, 12, "/topic_default reset").await?;
    assert!(f.app.config(-1001)?["defaultTopic"].is_null());
    Ok(())
}

#[tokio::test]
async fn recurring_post_is_counted_only_in_its_own_chat_and_stops_when_removed() -> Result<()> {
    let f = Fixture::new()?;
    for _ in 1..=2 {
        f.click(10, 10, "t:-1001:repeatAdd").await?;
    }
    f.click(10, 10, "s:-1001:edit_repeatText2").await?;
    assert!(
        f.requests("editMessageText")
            .last()
            .unwrap()
            .to_string()
            .contains("s:-1001:repeat_2")
    );
    f.click(10, 10, "e:-1001:repeatText2").await?;
    f.message(10, 10, 1, "Напоминание").await?;
    f.click(10, 10, "t:-1001:repeatMode2.messages").await?;
    f.click(10, 10, "e:-1001:repeatInterval2").await?;
    f.message(10, 10, 2, "2").await?;
    f.click(10, 10, "t:-1001:repeatEnabled2").await?;
    let count = f.requests("sendMessage").len();
    f.message(-1001, 11, 3, "Привет").await?;
    f.message(-1002, 11, 4, "Тест").await?;
    f.app.sweep(100).await?;
    assert_eq!(f.requests("sendMessage").len(), count);
    f.message(-1001, 11, 5, "Пока").await?;
    f.app.sweep(101).await?;
    assert_eq!(
        f.requests("sendMessage").last().unwrap()["text"],
        "Напоминание"
    );
    f.click(10, 10, "t:-1001:repeatRemove2").await?;
    assert!(f.app.store.get("repeat:-1001:2", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn failed_deletion_does_not_cancel_an_independent_sanction() -> Result<()> {
    let mut f = Fixture::new()?;
    let original = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        if method == "deleteMessage" {
            anyhow::bail!("no delete permission");
        }
        original(method, body)
    }));
    f.app.store.save(-1001, &json!({"links":"ban"}), 99)?;
    assert!(
        f.message(-1001, 11, 1, "https://example.org")
            .await
            .is_err()
    );
    assert_eq!(f.requests("banChatMember")[0]["user_id"], 11);
    Ok(())
}

#[tokio::test]
async fn guest_bot_filters_preserve_exempt_roles_and_discussion_threads() -> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .save(-1001, &json!({"discussionOnly":true,"links":"ban"}), 99)?;
    f.app.store.set_role(-1001, 11, "free")?;
    let mut m = json!({"message_id":3,"chat":chat_info(-1001),"from":{"id":100,"is_bot":true},
        "guest_bot_caller_user":{"id":11},"text":"https://example.org"});
    f.app.update(&json!({"message":m}), 100).await?;
    m["guest_bot_caller_user"]["id"] = 12.into();
    m["text"] = "Обсуждение".into();
    m["message_id"] = 4.into();
    m["reply_to_message"] = json!({"is_automatic_forward":true,"message_id":2});
    f.app.update(&json!({"message":m}), 101).await?;
    assert!(f.requests("deleteMessage").is_empty());
    assert!(f.requests("banChatMember").is_empty());
    m["message_id"] = 5.into();
    m["text"] = "https://example.org".into();
    f.app.update(&json!({"message":m}), 102).await?;
    assert_eq!(f.requests("banChatMember")[0]["user_id"], 12);
    Ok(())
}

#[tokio::test]
async fn all_group_panels_open_in_private_without_mutating_the_group() -> Result<()> {
    use std::collections::{BTreeSet, VecDeque};
    let f = Fixture::new()?;
    let group = -1001;
    let original = f.app.config(group)?;
    let mut visited = BTreeSet::new();
    let mut sections = BTreeSet::new();
    let mut pending = VecDeque::from(["main".to_string()]);
    while let Some(page) = pending.pop_front() {
        if !visited.insert(page.clone()) {
            continue;
        }
        let data = format!("s:{group}:{page}");
        f.click(10, 10, &data).await?;
        let calls = f.calls.borrow();
        let answer = &calls.last().unwrap().1;
        assert_eq!(answer["show_alert"], false, "{data} — {answer}");
        let (method, view) = &calls[calls.len() - 2];
        assert_eq!(method, "editMessageText", "{data}");
        assert_eq!(view["chat_id"], 10);
        let units = text(&view["text"]).encode_utf16().count();
        assert!((1..=4096).contains(&units), "{data}");
        let mut count = 0;
        for row in view["reply_markup"]["inline_keyboard"].as_array().unwrap() {
            let row = row.as_array().unwrap();
            assert!((1..=8).contains(&row.len()), "{data}");
            count += row.len();
            for button in row {
                let Some(next) = button["callback_data"].as_str() else {
                    continue;
                };
                assert!((1..=64).contains(&next.len()), "{data} -> {next}");
                if let Some(key) = next.strip_prefix("s:-1001:") {
                    if matches!(page.as_str(), "main" | "more")
                        && !matches!(key, "main" | "more" | "lang")
                    {
                        sections.insert(key.to_owned());
                    }
                    pending.push_back(key.to_owned());
                }
            }
        }
        assert!(count <= 100, "{data}");
    }
    assert_eq!(sections.len(), 31);
    for expected in [
        "edit_rules",
        "delete_timer",
        "delete_bulk",
        "media3",
        "command_access",
        "anonymous",
        "bind_aliases",
        "magic_help",
        "mention_filter",
        "comment",
    ] {
        assert!(visited.contains(expected), "{expected}");
    }
    assert_eq!(f.app.config(group)?, original);
    assert!(f.requests("deleteMessages").is_empty());
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn mentions_are_utf16_aware_and_never_redirect_the_reason() -> Result<()> {
    let f = Fixture::new()?;
    for (mid, body, offset, length, id) in [
        (1, "/mute 👋 Тест 2m спам", 6, 7, 42),
        (2, "/ban 44 2m за @name", 14, 5, 45),
    ] {
        f.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":10},"message_id":mid,
        "date":100,"text":body,"entities":[{"type":"text_mention","offset":offset,"length":length,"user":{"id":id}}]}}),100).await?;
    }
    assert_eq!(f.requests("restrictChatMember")[0]["user_id"], 42);
    assert_eq!(f.requests("banChatMember")[0]["user_id"], 44);
    f.message(-1001, 10, 3, "/mute").await?;
    f.message(-1001, 10, 4, "/ban @unknown").await?;
    let out = f.requests("sendMessage");
    for m in &out[out.len() - 2..] {
        assert_eq!(m["ephemeral_message_parameters"]["receiver_user_id"], 10);
    }
    assert!(text(&out.last().unwrap()["text"]).contains("Не удалось выполнить /ban"));
    Ok(())
}

#[tokio::test]
async fn delmute_deletes_only_after_a_successful_restriction() -> Result<()> {
    let f = Fixture::new()?;
    for (mid, id, body) in [
        (1, 10, "/delmute 5m"),
        (2, 42, "/delmute 2s"),
        (3, 42, "/delmute 1 hour"),
    ] {
        f.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":10},"message_id":mid,"date":100,
            "text":body,"reply_to_message":{"message_id":mid+10,"from":{"id":id}}}}),100).await?;
    }
    assert_eq!(
        f.requests("deleteMessage"),
        vec![json!({"chat_id":-1001,"message_id":13})]
    );
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    Ok(())
}

fn callback_for(message: &Value, label: &str) -> String {
    let b = message["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .find(|b| b["text"] == label)
        .unwrap_or_else(|| panic!("Missing {label} in {message}"));
    text(&b["callback_data"]).to_owned()
}

impl Fixture {
    // Model Telegram's post-action member state, including third-party changes.
    fn track_target(&mut self, uid: i64) -> Rc<RefCell<Value>> {
        let user = json!({"id":uid,"first_name":"Тест <&>","username":"demo"});
        let current = Rc::new(RefCell::new(json!({"user":user,"status":"member"})));
        let record = current.clone();
        let base = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let base_result = base(method, body)?;
            if body["user_id"] != uid {
                return Ok(base_result);
            }
            let mut s = record.borrow_mut();
            match method {
                "getChatMember" => return Ok(s.clone()),
                "restrictChatMember" if body["until_date"].is_number() => {
                    *s = body["permissions"].clone();
                    s["user"] = user.clone();
                    s["status"] = json!("restricted");
                    s["is_member"] = json!(true);
                    s["until_date"] = body["until_date"].clone();
                }
                "banChatMember" => {
                    *s = json!({"status":"kicked","until_date":body["until_date"],"user":user})
                }
                "unbanChatMember" | "restrictChatMember" => {
                    *s = json!({"user":user,"status":"member"})
                }
                _ => {}
            }
            Ok(base_result)
        }));
        current
    }
}

#[tokio::test]
async fn moderator_can_only_cancel_the_current_restriction() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    f.message(-1001, 10, 1, "/mute 42 1m <проверка>&").await?;
    let notice = f.requests("sendMessage").pop().unwrap();
    let body = text(&notice["text"]);
    assert!(body.starts_with("<b>🔇 Мут</b>\n"));
    assert!(body.contains("@demo</a> [<code>42</code>]"));
    assert!(body.contains("<tg-time unix=") && body.contains("format=\"dt\""));
    assert!(body.contains("<b>Причина</b>  &lt;проверка&gt;&amp;"));
    let first = callback_for(&notice, "🔊 Снять мут");
    f.click(-1001, 11, &first).await?;
    f.click(-2002, 10, &first).await?;
    f.click(-1001, 10, &first.replace(":unmute", ":unban"))
        .await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.message(-1001, 10, 2, "/mute 42 1m").await?;
    let second = callback_for(&f.requests("sendMessage").pop().unwrap(), "🔊 Снять мут");
    assert_ne!(first, second);
    f.click(-1001, 10, &first).await?;
    live.borrow_mut()["can_send_photos"] = json!(true);
    f.click(-1001, 10, &second).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    live.borrow_mut()["can_send_photos"] = json!(false);
    f.click(-1001, 10, &second).await?;
    f.click(-1001, 10, &second).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 3);
    let edits = f.requests("editMessageText");
    assert_eq!(edits.len(), 1);
    assert!(text(&edits[0]["text"]).ends_with("✅ <b>Мут снят</b>"));
    assert_eq!(edits[0]["reply_markup"]["inline_keyboard"], json!([]));
    Ok(())
}

#[tokio::test]
async fn ban_undo_edits_the_notice_and_posts_a_receipt_once() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.message(-1001, 10, 1, "/ban 42 2m проверка").await?;
    let notice = f.requests("sendMessage").pop().unwrap();
    assert!(text(&notice["text"]).starts_with("<b>⛔️ Бан</b>\n"));
    let undo = callback_for(&notice, "🔓 Снять бан");
    f.click(-1001, 10, &undo).await?;
    f.click(-1001, 10, &undo).await?;
    assert_eq!(f.requests("unbanChatMember").len(), 1);
    assert!(text(&f.requests("editMessageText")[0]["text"]).contains("✅ <b>Бан снят</b>"));
    assert!(text(&f.requests("sendMessage")[1]["text"]).starts_with("<b>✅ Бан снят</b>\n"));
    Ok(())
}

#[tokio::test]
async fn sanction_receipts_distinguish_deadlines_open_ended_bans_and_one_time_actions() -> Result<()>
{
    for (command, title, permanent) in [
        ("/ban 42", "⛔️ Бан", true),
        ("/mute 42", "🔇 Мут", true),
        ("/kick 42", "🚪 Исключение из группы", false),
    ] {
        let f = Fixture::new()?;
        f.message(-1001, 10, 1, command).await?;
        let notice = f.requests("sendMessage").pop().unwrap();
        let body = text(&notice["text"]);
        assert!(body.starts_with(&format!("<b>{title}</b>\n")), "{body}");
        assert_eq!(body.contains("Бессрочно"), permanent, "{body}");
        assert!(!body.contains("Причина") && !body.contains("<tg-time"));
    }
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"warnLimit":2,"warnAction":"mute","warnDuration":3600}),
        99,
    )?;
    f.message(-1001, 10, 1, "/warn 42 первая").await?;
    f.message(-1001, 10, 2, "/warn 42 повтор").await?;
    let notice = f.requests("sendMessage").pop().unwrap();
    let body = text(&notice["text"]);
    assert!(
        body.contains("Предупреждение 2/2") && body.contains("Лимит достигнут. <b>🔇 Мут</b>"),
        "{body}"
    );
    assert_eq!(body.matches("tg://user?id=42").count(), 1);
    assert_eq!(body.matches("<tg-time").count(), 1);
    assert!(!body.contains("Бессрочно"));
    assert!(callback_for(&notice, "🔊 Снять мут").ends_with(":unmute"));
    Ok(())
}

#[tokio::test]
async fn a_cancel_button_removes_only_its_own_warning_and_cannot_be_replayed() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/warn 42 5m первая").await?;
    let notice = f.requests("sendMessage").pop().unwrap();
    assert!(text(&notice["text"]).contains("⚠️ <b>Предупреждение 1/3</b>"));
    assert!(text(&notice["text"]).contains("unix=\"400\""));
    let cancel = callback_for(&notice, "Отменить предупреждение");
    f.message(-1001, 10, 2, "/warn 42 вторая").await?;
    f.click(-1001, 11, &cancel).await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 2);
    f.click(-1001, 10, &cancel).await?;
    f.click(-1001, 10, &cancel).await?;
    assert_eq!(f.app.store.warning_list(-1001, 42)?[0]["reason"], "вторая");
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    let plus = callback_for(&f.requests("editMessageText")[0], "+1");
    f.click(-1001, 10, &plus).await?;
    f.click(-1001, 10, &plus).await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 2);
    let minus = callback_for(&f.requests("editMessageText")[1], "-1");
    f.click(-1001, 10, &minus).await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    let reset = callback_for(
        &f.requests("editMessageText")[2],
        "Снять все предупреждения",
    );
    f.click(-1001, 10, &reset).await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 0);
    let last = f.requests("editMessageText").pop().unwrap();
    assert!(text(&last["text"]).contains("Активных предупреждений нет."));
    assert_eq!(
        last["reply_markup"]["inline_keyboard"][0]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn warning_policy_and_chat_scoped_clear_require_fresh_confirmation() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "t:-1001:warnLimit.4").await?;
    f.click(10, 10, "t:-1001:warnAction.ban").await?;
    f.click(10, 10, "e:-1001:warnDuration").await?;
    f.message(10, 10, 1, "2ч 30м").await?;
    let c = f.app.config(-1001)?;
    assert_eq!(c["warnLimit"], 4);
    assert_eq!(c["warnDuration"], 9000);
    assert_eq!(c["duration"], 3600);
    f.message(-1001, 10, 2, "/warn 42 первая").await?;
    f.message(-1002, 10, 3, "/warn 42 другая").await?;
    f.click(10, 10, "s:-1001:warning_user.42").await?;
    assert!(text(&f.requests("editMessageText").pop().unwrap()["text"]).contains("первая"));
    f.click(10, 10, "warnall:-1001:ask").await?;
    let confirm = callback_for(
        &f.requests("editMessageText").pop().unwrap(),
        "Да, снять предупреждения",
    );
    f.message(-1001, 10, 4, "/warn 42 новая").await?;
    f.click(10, 10, &confirm).await?;
    f.click(10, 10, &confirm).await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    assert_eq!(f.app.store.member(-1002, 42)?["warns"], 1);
    assert_eq!(f.app.store.warning_list(-1001, 42)?[0]["reason"], "новая");
    Ok(())
}

#[tokio::test]
async fn private_permission_editor_preserves_unrelated_rights_and_rejects_stale_saves() -> Result<()>
{
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    f.message(-1001, 10, 1, "/mute 42 5m").await?;
    let post = f.requests("sendMessage").pop().unwrap();
    let url = text(&post["reply_markup"]["inline_keyboard"][0][0]["url"]);
    let command = format!("/start {}", url.split_once("?start=").unwrap().1);
    assert!(f.message(11, 11, 2, &command).await.is_err());
    f.message(10, 10, 3, &command).await?;
    let draft = f.requests("sendMessage").pop().unwrap();
    let toggle = callback_for(&draft, "Фото ❌");
    let original = callback_for(&draft, "Сохранить ✔️");
    f.click(10, 10, &toggle).await?;
    let save = callback_for(
        &f.requests("editMessageText").pop().unwrap(),
        "Сохранить ✔️",
    );
    f.click(10, 10, &original).await?;
    f.click(11, 11, &save).await?;
    f.admin.set(false);
    f.click(10, 10, &save).await?;
    f.admin.set(true);
    live.borrow_mut()["can_send_videos"] = json!(true);
    f.click(10, 10, &save).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    live.borrow_mut()["can_send_videos"] = json!(false);
    f.click(10, 10, &save).await?;
    f.click(10, 10, &save).await?;
    let changes = f.requests("restrictChatMember");
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["until_date"], changes[1]["until_date"]);
    assert_eq!(changes[1]["permissions"]["can_send_photos"], true);
    assert_eq!(changes[1]["permissions"]["can_send_messages"], false);
    assert_eq!(changes[1]["permissions"]["can_pin_messages"], false);
    assert_eq!(changes[1]["permissions"]["can_invite_users"], false);
    assert_eq!(changes[1]["use_independent_chat_permissions"], true);
    Ok(())
}

#[tokio::test]
async fn profile_grants_independent_roles_and_never_promotes_telegram_admins() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    f.message(-1001, 10, 1, "/info 42").await?;
    let card = f.requests("sendMessage").pop().unwrap();
    assert!(text(&card["text"]).contains("#id42"));
    assert!(text(&card["text"]).contains("Тест &lt;&amp;&gt;"));
    f.click(-1001, 10, &callback_for(&card, "➰ Роли")).await?;
    let roles = f.requests("editMessageText").pop().unwrap();
    let muter = callback_for(&roles, "🙊 Ограничитель");
    f.click(-1001, 11, &muter).await?;
    assert!(f.app.store.roles(-1001, 42)?.is_empty());
    f.click(-1001, 10, &muter).await?;
    let roles = f.requests("editMessageText").pop().unwrap();
    f.click(-1001, 10, &callback_for(&roles, "🛃 Очиститель"))
        .await?;
    assert_eq!(f.app.store.roles(-1001, 42)?, vec!["cleaner", "muter"]);
    let group = json!({"id":-1001});
    let target = json!({"id":42});
    let ctx = f
        .app
        .context(&group, &target, &Value::Null, &Value::Null, "muter", 100);
    assert!(ctx.allowed("del") && ctx.allowed("mute"));
    assert!(!ctx.allowed("ban") && !ctx.allowed("role"));
    live.borrow_mut()["status"] = json!("administrator");
    let roles = f.requests("editMessageText").pop().unwrap();
    f.click(-1001, 10, &callback_for(&roles, "👷🏻 Модератор"))
        .await?;
    assert_eq!(f.app.store.roles(-1001, 42)?, vec!["cleaner", "muter"]);
    assert!(f.requests("promoteChatMember").is_empty());
    f.app.store.set_role(-1001, 42, "user")?;
    assert!(f.app.store.roles(-1001, 42)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn private_info_only_moderates_its_source_group() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/infopvt 42").await?;
    let card = &f.requests("sendMessage")[0];
    assert_eq!(card["chat_id"], 10);
    f.click(10, 10, &callback_for(card, "🔇 Ограничить"))
        .await?;
    let choice = f.requests("editMessageText").pop().unwrap();
    let action = callback_for(&choice, "5 мин");
    f.click(-1001, 10, &action).await?;
    f.click(10, 10, &action).await?;
    f.click(10, 10, &action).await?;
    let restrictions = f.requests("restrictChatMember");
    assert_eq!(restrictions.len(), 1);
    assert_eq!(restrictions[0]["chat_id"], -1001);
    assert_eq!(restrictions[0]["user_id"], 42);
    Ok(())
}

impl Fixture {
    async fn join(&self, group: i64, uid: i64, mid: i64) -> Result<()> {
        let user = json!({"id":uid,"first_name":"Тест","username":"demo"});
        self.app
            .update(
                &json!({"message":{"chat":chat_info(group),"message_id":mid,
            "date":100,"from":user,"new_chat_members":[user]}}),
                100,
            )
            .await?;
        self.app.update(&json!({"chat_member":{"chat":chat_info(group),"from":user,"date":100,
            "old_chat_member":{"status":"left","user":user},"new_chat_member":{"status":"member","user":user}}}),100).await
    }
}

#[tokio::test]
async fn group_quiz_uses_the_saved_answer_and_cleans_the_service_only_on_failure() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.app.store.save(-1001,&json!({"captcha":true,"captchaTime":15,"captchaMode":"quiz","captchaAction":"kick","captchaDeleteService":true,
        "captchaQuestion":"{MENTION}, выберите А","captchaAnswers":["А","Б","В"],"captchaTopic":177,"checkJoin":false}),100)?;
    f.join(-1001, 42, 33).await?;
    let posts = f.requests("sendMessage");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["message_thread_id"], 177);
    let correct = callback_for(&posts[0], "А");
    let wrong = callback_for(&posts[0], "Б");
    let s = f.app.store.get("captcha:-1001:42", 100)?;
    assert_eq!(s["expires"], 115);
    assert_eq!(s["until"], 205);
    f.click(-1001, 43, &correct).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.click(-1001, 42, &wrong).await?;
    f.click(-1001, 42, &correct).await?;
    assert_eq!(f.requests("unbanChatMember").len(), 1);
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    assert!(
        f.requests("deleteMessage")
            .iter()
            .any(|m| m["message_id"] == 33)
    );
    assert!(f.app.store.get("captcha:-1001:42", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn group_button_uses_local_time_limit_and_only_the_newcomer_can_press_it() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.app.store.save(
        -1001,
        &json!({"captcha":true,"checkJoin":false,"captchaDeleteService":true}),
        100,
    )?;
    f.join(-1001, 42, 33).await?;
    let notice = f.requests("sendMessage").pop().unwrap();
    let data = callback_for(&notice, "Подтвердить вход");
    assert!(text(&notice["text"]).contains("Время на проверку — 3 мин"));
    f.click(-1001, 43, &data).await?;
    f.click(-1001, 42, &data).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    assert!(
        !f.requests("deleteMessage")
            .iter()
            .any(|m| m["message_id"] == 33)
    );
    Ok(())
}

#[tokio::test]
async fn presentation_accepts_clean_text_but_never_a_command_or_filtered_post() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.app.store.save(-1001,&json!({"captcha":true,"captchaMode":"presentation","checkJoin":false,"welcomeOn":true,"welcome":"Привет, {name}","deleteEdited":true}),100)?;
    f.join(-1001, 42, 33).await?;
    let mute = &f.requests("restrictChatMember")[0];
    assert_eq!(mute["permissions"]["can_send_messages"], true);
    assert_eq!(mute["permissions"]["can_send_photos"], false);
    f.message(-1001, 42, 34, "/help").await?;
    f.message(-1001, 42, 35, "+").await?;
    f.app.update(&json!({"edited_message":{"message_id":8,"from":{"id":42},"chat":chat_info(-1001),"text":"Изменение"}}),101).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    assert_eq!(f.requests("sendMessage").len(), 1);
    f.message(-1001, 42, 36, "Всем привет! Я Никита").await?;
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    assert_eq!(f.requests("sendMessage").len(), 2);
    assert!(f.app.store.get("captcha:-1001:42", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn rules_refusal_and_expiration_never_approve_a_pending_join() -> Result<()> {
    for refuse in [true, false] {
        let mut f = Fixture::new()?;
        f.track_target(42);
        f.app.store.save(
            -1001,
            &json!({"captcha":true,"captchaMode":"rules","rules":"Без <рекламы>","captchaTime":15,
            "captchaAction":"ban","checkJoin":false}),
            100,
        )?;
        f.join(-1001, 42, 33).await?;
        let q = &f.requests("sendMessage")[0];
        assert!(text(&q["text"]).contains("Без &lt;рекламы&gt;"));
        if refuse {
            f.click(-1001, 42, &callback_for(q, "Не принимаю")).await?;
        }
        f.app.sweep(115).await?;
        f.app.sweep(116).await?;
        f.click(-1001, 42, &callback_for(q, "Принимаю правила"))
            .await?;
        assert_eq!(f.requests("banChatMember").len(), 1);
        assert_eq!(f.requests("restrictChatMember").len(), 1);
        use tgmoderator::storage::AdmissionEvent::*;
        let stats = f.app.store.admission_stats(-1001, 116, 1)?;
        assert_eq!(stats.count(Group), 1);
        assert_eq!(stats.count(Wrong), i64::from(refuse));
        assert_eq!(stats.count(Expired), i64::from(!refuse));
        assert_eq!(stats.count(Passed), 0);
    }
    Ok(())
}

#[tokio::test]
async fn automatic_approval_respects_the_group_captcha_before_admission() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"approval":"auto","captcha":true,"captchaMode":"button","captchaTime":1800}),
        100,
    )?;
    f.app.update(&json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42000}}),100).await?;
    assert!(f.requests("approveChatJoinRequest").is_empty());
    assert_eq!(f.app.store.get("captcha:-1001:42", 100)?["expires"], 340);
    let data = callback_for(&f.requests("sendMessage")[0], "Подтвердить вход");
    f.click(42000, 42, &data).await?;
    assert_eq!(f.requests("approveChatJoinRequest").len(), 1);
    Ok(())
}

#[tokio::test]
async fn captcha_settings_preview_and_timers_match_the_active_configuration() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "s:-1001:captcha").await?;
    let off = f.requests("editMessageText").pop().unwrap();
    assert_eq!(callback_for(&off, "Включить капчу"), "t:-1001:captcha.on");
    f.click(10, 10, "t:-1001:captcha.on").await?;
    f.click(10, 10, "s:-1001:cap_modes").await?;
    let modes = f.requests("editMessageText").pop().unwrap();
    assert_eq!(
        modes["reply_markup"]["inline_keyboard"][1][0]["style"],
        "primary"
    );
    assert_eq!(
        callback_for(&modes, "Викторина"),
        "t:-1001:captchaMode.quiz"
    );
    f.click(10, 10, "t:-1001:captchaMode.quiz").await?;
    f.click(10, 10, "t:-1001:captchaTime.1800").await?;
    f.click(10, 10, "t:-1001:captchaAction.ban").await?;
    f.click(10, 10, "e:-1001:captchaDuration").await?;
    f.message(10, 10, 3, "20м").await?;
    f.click(10, 10, "e:-1001:captchaQuestion").await?;
    f.message(10, 10, 4, "{MENTION} <Выбери один вариант>")
        .await?;
    f.click(10, 10, "e:-1001:captchaAnswers").await?;
    f.message(10, 10, 5, "да\nДА").await?;
    assert!(f.app.config(-1001)?["captchaAnswers"].is_null());
    f.message(10, 10, 6, "первый\nвторой\nтретий").await?;
    f.click(10, 10, "s:-1001:cap_preview").await?;
    let view = f.requests("editMessageText").pop().unwrap();
    assert!(text(&view["text"]).contains("&lt;Выбери один вариант&gt;"));
    assert_eq!(callback_for(&view, "первый"), "demo:-1001:noop");
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["captchaMode"], "quiz");
    assert_eq!(cfg["captchaDuration"], 1200);
    assert_eq!(cfg["captchaTime"], 1800);
    assert_eq!(cfg["captchaAction"], "ban");
    assert_eq!(cfg["guardCaptcha"], false);
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn a_quiz_can_be_prepared_validated_and_reset_before_enabling_captcha() -> Result<()> {
    for guard in [false, true] {
        let f = Fixture::new()?;
        let (prefix, page) = if guard {
            ("guard", "guard_edit")
        } else {
            ("captcha", "cap_edit")
        };
        let question = format!("{prefix}Question");
        let answers = format!("{prefix}Answers");
        f.click(10, 10, &format!("t:-1001:{prefix}Mode.quiz"))
            .await?;
        f.click(10, 10, &format!("s:-1001:{page}")).await?;
        let latest = || f.requests("editMessageText").pop().unwrap();
        let data = callback_for(&latest(), "✏️ Задать вопрос и ответы");
        assert_eq!(data, format!("e:-1001:{prefix}Quiz"));
        f.click(10, 10, &data).await?;
        f.message(10, 10, 2, "Сколько минут в часе?\n60\n25\n50")
            .await?;
        let saved = f.app.config(-1001)?;
        assert_eq!(saved[&question], "Сколько минут в часе?");
        assert_eq!(saved[&answers], json!(["60", "25", "50"]));
        assert_eq!(saved["captcha"], false);
        assert_eq!(saved["botGuard"], false);
        f.click(10, 10, &data).await?;
        f.message(10, 10, 3, "Вот другой вопрос\nДА\nда").await?;
        assert_eq!(f.app.config(-1001)?[&question], saved[&question]);
        assert_eq!(f.app.config(-1001)?[&answers], saved[&answers]);
        f.message(10, 10, 4, "-").await?;
        let reset = f.app.config(-1001)?;
        assert!(reset[&question].is_null() && reset[&answers].is_null());
        assert_eq!(reset["captcha"], false);
        assert_eq!(reset["botGuard"], false);
        assert!(f.requests("restrictChatMember").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn guard_switches_do_not_enable_post_join_captcha_or_change_approval() -> Result<()> {
    let f = Fixture::new()?;
    for op in [
        "guardMode.quiz",
        "guardCaptcha.on",
        "guardRules.on",
        "guardWelcomeLocation.group",
        "guardPenalty.ban",
    ] {
        f.click(10, 10, &format!("t:-1001:{op}")).await?;
    }
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["botGuard"], true);
    assert_eq!(cfg["guardRules"], true);
    assert_eq!(cfg["guardCaptcha"], true);
    assert_eq!(cfg["guardWelcomeLocation"], "group");
    assert_eq!(cfg["guardPenalty"], "ban");
    assert_eq!(cfg["captcha"], false);
    assert_eq!(cfg["approval"], "off");
    f.click(10, 10, "t:-1001:guardRules.off").await?;
    assert_eq!(f.app.config(-1001)?["botGuard"], true);
    f.click(10, 10, "t:-1001:guardCaptcha.off").await?;
    assert_eq!(f.app.config(-1001)?["botGuard"], false);
    Ok(())
}

#[tokio::test]
async fn reactions_can_be_restricted_without_taking_away_posting() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    f.message(-1001, 11, 1, "/rmute 42").await?;
    f.message(-1001, 10, 2, "/rmute 42 5s").await?;
    assert!(f.requests("restrictChatMember").is_empty());
    let before = Utc::now().timestamp();
    f.message(-1001, 10, 3, "/рмут 42 5м <флуд>").await?;
    let result = &f.requests("restrictChatMember")[0];
    let activated = num(&result["until_date"]);
    assert!((before + 300..=Utc::now().timestamp() + 300).contains(&activated));
    assert_eq!(result["permissions"]["can_send_messages"], true);
    assert_eq!(result["permissions"]["can_send_photos"], true);
    assert_eq!(result["permissions"]["can_react_to_messages"], false);
    assert!(text(&f.requests("sendMessage").last().unwrap()["text"]).contains("&lt;флуд&gt;"));
    f.message(-1001, 10, 4, "/runmute 42").await?;
    assert_eq!(live.borrow()["can_react_to_messages"], true);
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    assert!(f.app.store.get("react:-1001:42", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn reaction_timer_keeps_other_restrictions_and_respects_manual_edits() -> Result<()> {
    for changed in [false, true] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        let until = Utc::now().timestamp() + 3600;
        {
            let mut current = live.borrow_mut();
            *current = app::permissions(true);
            current["user"] = json!({"id":42,"first_name":"Test"});
            current["status"] = json!("restricted");
            current["is_member"] = json!(true);
            current["until_date"] = json!(until);
            current["can_send_photos"] = json!(false);
        }
        f.message(-1001, 10, 2, "/rmute 42 5m").await?;
        assert_eq!(live.borrow()["until_date"], until);
        assert_eq!(live.borrow()["can_send_photos"], false);
        assert_eq!(live.borrow()["can_react_to_messages"], false);
        if changed {
            live.borrow_mut()["can_send_messages"] = json!(false);
        }
        let expires = num(&f.app.store.get("react:-1001:42", 0)?["expires"]);
        f.app.sweep_reactions(expires - 1).await?;
        assert_eq!(f.requests("restrictChatMember").len(), 1);
        f.app.store.cleanup(expires)?;
        f.app.sweep_reactions(expires).await?;
        f.app.sweep_reactions(expires + 10).await?;
        assert_eq!(
            f.requests("restrictChatMember").len(),
            if changed { 1 } else { 2 }
        );
        assert_eq!(live.borrow()["can_react_to_messages"], !changed);
        assert_eq!(live.borrow()["can_send_photos"], false);
        assert_eq!(live.borrow()["can_send_messages"], !changed);
        assert_eq!(live.borrow()["until_date"], until);
        assert!(f.app.store.get("react:-1001:42", 0)?.is_null());
    }
    Ok(())
}

#[tokio::test]
async fn remove_reaction_targets_its_author_instead_of_the_replied_author() -> Result<()> {
    let f = Fixture::new()?;
    for (uid, body) in [(10, "/rdel"), (11, "/rdel 42"), (10, "/rdel 42")] {
        f.app
            .update(
                &json!({"message":{"chat":chat_info(-1001),"message_id":24,"text":body,"date":100,
        "from":{"id":uid},"reply_to_message":{"message_id":23,"from":{"id":55}}}}),
                100,
            )
            .await?;
    }
    f.message(-1001, 10, 25, "/rdel 42").await?;
    f.message(-1001, 10, 26, "/rdelall 42").await?;
    assert_eq!(
        f.requests("deleteMessageReaction"),
        vec![json!({"chat_id":-1001,"message_id":23,"user_id":42})]
    );
    assert_eq!(
        f.requests("deleteAllMessageReactions"),
        vec![json!({"chat_id":-1001,"user_id":42})]
    );
    assert!(f.requests("restrictChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn admission_temporarily_disables_only_reactions_once_per_newcomer() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    let cfg = settings::defaults();
    assert!(settings::change(&cfg, "reactionDelay", Some("29")).is_err());
    let (cfg, _) = settings::change(&cfg, "reactionDelay", Some("15м")).unwrap();
    assert_eq!(cfg["reactionDelay"], 900);
    f.app.store.save(-1001, &cfg, 100)?;
    f.join(-1001, 42, 1).await?;
    f.join(-1001, 10, 2).await?;
    f.join(-1002, 43, 1).await?;
    let changes = f.requests("restrictChatMember");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["permissions"]["can_send_messages"], true);
    assert_eq!(changes[0]["permissions"]["can_react_to_messages"], false);
    Ok(())
}

#[tokio::test]
async fn free_user_can_post_links_but_is_still_checked_for_flood_and_words() -> Result<()> {
    let f = Fixture::new()?;
    let policy = json!({"links":"delete","floodLimit":3,"flood":"delete","words":"delete","bannedWords":["testword"]});
    f.app.store.save(-1001, &policy, 100)?;
    f.app.store.save(-1002, &policy, 100)?;
    f.message(-1001, 10, 1, "/free 42").await?;
    let keyboard = f.requests("sendMessage").pop().unwrap();
    let flood = callback_for(&keyboard, "🌊 Флуд и повторы");
    let checks = callback_for(&keyboard, "📋 Слова и проверки");
    f.click(-1001, 10, &flood).await?;
    f.click(-1001, 10, &checks).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    let next = callback_for(
        f.requests("editMessageText").last().unwrap(),
        "📋 Слова и проверки",
    );
    f.click(-1001, 10, &next).await?;
    f.message(-1001, 42, 3, "https://example.org").await?;
    f.message(-1001, 42, 4, "testword").await?;
    f.message(-1001, 42, 5, "текст").await?;
    f.message(-1002, 42, 6, "https://example.org").await?;
    let ids = f
        .requests("deleteMessage")
        .iter()
        .map(|d| num(&d["message_id"]))
        .collect::<Vec<_>>();
    assert_eq!(ids, vec![4, 5, 6]);
    assert_eq!(f.app.store.config(-1001)?, policy);
    assert_eq!(f.app.store.member(-1001, 42)?["role"], "free");
    f.message(-1001, 10, 7, "/free 42").await?;
    let again = f.requests("sendMessage").pop().unwrap();
    assert_eq!(again["reply_markup"]["inline_keyboard"][0][1]["text"], "❌");
    assert_eq!(again["reply_markup"]["inline_keyboard"][1][1]["text"], "✅");
    Ok(())
}

#[tokio::test]
async fn exemption_buttons_cannot_outlive_a_role_or_apply_in_other_chats() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/free 42").await?;
    let k = callback_for(
        f.requests("sendMessage").last().unwrap(),
        "🔗 Спам и ссылки",
    );
    f.click(-1001, 42, &k).await?;
    f.click(-1002, 10, &k).await?;
    f.click(-1001, 11, &k).await?;
    f.admin.set(false);
    f.click(-1001, 10, &k).await?;
    f.admin.set(true);
    f.message(-1001, 10, 2, "/unfree 42").await?;
    assert!(f.app.store.get("free:-1001:42", 0)?.is_null());
    f.message(-1001, 10, 3, "/free 42").await?;
    f.click(-1001, 10, &k).await?;
    assert!(f.requests("editMessageText").is_empty());
    assert!(f.app.store.get("free:-1001:42", 0)?["spam"].is_null());
    Ok(())
}

#[tokio::test]
async fn free_checks_exemption_is_applied_to_join_and_selected_media_overrides() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.app.store.save(
        -1001,
        &json!({"captcha":true,"checkJoin":false,
       "mediaRules":{"photo":{"action":"delete","delete":true}},"wordsDelete":true,
       "bannedWords":["testword"],"discussionOnly":true,"lengthDelete":true,"maxLength":2}),
        100,
    )?;
    f.message(-1001, 10, 1, "/free 42").await?;
    f.join(-1001, 42, 2).await?;
    assert!(f.requests("restrictChatMember").is_empty());
    let k = callback_for(f.requests("sendMessage").last().unwrap(), "🌙 Ночной режим");
    f.click(-1001, 10, &k).await?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"from":{"id":42},"message_id":12,"date":100,
           "photo":[{"file_unique_id":"one"}],"caption":"testword"}}),
            100,
        )
        .await?;
    assert!(f.requests("deleteMessage").is_empty());
    f.app
        .store
        .put("free:-1001:42", &json!({"checks":false}), 0)?;
    f.app.store.remove("membership:-1001:42")?;
    f.join(-1001, 42, 3).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    Ok(())
}

impl Fixture {
    fn permit_cleanup(&mut self) {
        let original = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let mut answer = original(method, body)?;
            if method == "getChatMember"
                && (answer["status"] == "administrator" || body["user_id"] == 999)
            {
                answer["status"] = json!("administrator");
                answer["can_delete_messages"] = json!(true);
            }
            Ok(answer)
        }));
    }
    async fn reply_in_topic(&self, mid: i64, answer: i64, topic: i64, body: &str) -> Result<()> {
        self.app.update(&json!({"message":{"chat":chat_info(-1001),"message_id":mid,
            "from":{"id":10},"date":100,"message_thread_id":topic,"is_topic_message":true,
            "text":body,"reply_to_message":{"chat":chat_info(-1001),"message_id":answer,"is_topic_message":true,"message_thread_id":topic,"from":{"id":42}}}}),100).await
    }
}

#[tokio::test]
async fn range_commands_require_a_matching_topic_and_single_use_admin_confirmation() -> Result<()> {
    let mut f = Fixture::new()?;
    f.permit_cleanup();
    for (id, topic) in [(7, 4), (8, 3), (9, 4), (10, 4), (12, 4)] {
        f.app.store.track_deletion(-1001, id, 100, 0, topic)?;
    }
    f.reply_in_topic(20, 7, 4, "/delall").await?;
    f.reply_in_topic(21, 8, 3, "/delallgo").await?;
    f.reply_in_topic(22, 10, 4, "/delall go").await?;
    let preview = f.requests("sendMessage").pop().unwrap();
    assert_eq!(preview["message_thread_id"], 4);
    assert!(text(&preview["text"]).contains("<b>3</b>"));
    let button = callback_for(&preview, "🗑 Подтвердить удаление");
    f.click(-1001, 11, &button).await?;
    f.admin.set(false);
    f.click(-1001, 10, &button).await?;
    assert!(f.requests("deleteMessages").is_empty());
    f.admin.set(true);
    f.click(-1001, 10, &button).await?;
    f.click(-1001, 10, &button).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":-1001,"message_ids":[7,9,10]})]
    );
    Ok(())
}

#[tokio::test]
async fn multidel_excludes_the_command_and_any_subsequent_messages() -> Result<()> {
    let mut f = Fixture::new()?;
    f.permit_cleanup();
    for i in 1..=107 {
        f.app.store.track_deletion(-1001, i, 99, 0, 0)?;
    }
    f.message(-1001, 10, 108, "/mdel 105").await?;
    let k = callback_for(
        f.requests("sendMessage").last().unwrap(),
        "🗑 Подтвердить удаление",
    );
    f.message(-1001, 42, 109, "Новое сообщение").await?;
    f.click(-1001, 10, &k).await?;
    let batches = f.requests("deleteMessages");
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0]["message_ids"][0], 3);
    assert_eq!(batches[1]["message_ids"], json!([103, 104, 105, 106, 107]));
    f.message(-1001, 10, 111, "/purge 5").await?;
    let cancel = callback_for(f.requests("sendMessage").last().unwrap(), "✖️ Отмена");
    f.click(-1001, 10, &cancel).await?;
    assert_eq!(f.requests("deleteMessages").len(), 2);
    Ok(())
}

#[tokio::test]
async fn private_settings_lists_only_groups_the_user_can_still_manage() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/config").await?;
    f.message(10, 10, 2, "/settings").await?;
    let my_groups = f.requests("sendMessage").pop().unwrap();
    assert!(text(&my_groups["text"]).contains("Выберите чат"));
    assert_eq!(callback_for(&my_groups, "Группа"), "s:-1001:main");
    assert_eq!(
        callback_for(&my_groups, "🔎 Выбрать группу"),
        "h:pick_group"
    );
    f.message(11, 11, 3, "/settings").await?;
    assert!(
        !f.requests("sendMessage")
            .last()
            .unwrap()
            .to_string()
            .contains("-1001")
    );
    f.admin.set(false);
    f.click(10, 10, "h:groups.0").await?;
    let unavailable = f.requests("editMessageText").pop().unwrap();
    assert!(!unavailable.to_string().contains("-1001"));
    assert!(text(&unavailable["text"]).contains("Добавьте меня в группу"));
    assert!(text(&unavailable["text"]).contains("/reload"));
    f.click(10, 10, "s:-1001:main").await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    f.admin.set(true);
    f.app.update(&json!({"my_chat_member":{"chat":chat_info(-1001),"old_chat_member":{"status":"administrator"},
        "new_chat_member":{"status":"left"},"from":{"id":10}}}),100).await?;
    assert!(f.app.store.management_groups(10, 7, 0)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn group_picker_uses_a_private_single_use_request_and_checks_authority() -> Result<()> {
    let f = Fixture::new()?;
    f.click(-1001, 10, "h:pick_group").await?;
    assert!(f.requests("sendMessage").is_empty());
    f.click(10, 10, "h:pick_group").await?;
    let picker = f.requests("sendMessage").pop().unwrap();
    let request = &picker["reply_markup"]["keyboard"][0][0]["request_chat"];
    assert_eq!(request["chat_is_channel"], false);
    assert_eq!(request["bot_is_member"], true);
    let response = |user: i64, id: i64| {
        json!({"message":{"chat":chat_info(user),"from":{"id":user},"message_id":7,"date":100,
                    "chat_shared":{"chat_id":-1001,"request_id":id}}})
    };
    let id = num(&request["request_id"]);
    f.app.update(&response(10, id + 1), 100).await?;
    f.app.update(&response(11, id), 100).await?;
    assert!(f.requests("getChat").is_empty());
    f.app.update(&response(10, id), 100).await?;
    f.app.update(&response(10, id), 100).await?;
    assert_eq!(f.requests("getChat").len(), 1);
    assert!(
        f.requests("sendMessage")
            .last()
            .unwrap()
            .to_string()
            .contains("s:-1001:")
    );
    f.click(11, 11, "h:pick_group").await?;
    let forged = num(
        &f.requests("sendMessage").last().unwrap()["reply_markup"]["keyboard"][0][0]["request_chat"]
            ["request_id"],
    );
    assert!(f.app.update(&response(11, forged), 100).await.is_err());
    assert_eq!(f.requests("getChat").len(), 1);
    Ok(())
}

#[tokio::test]
async fn private_group_list_paginates_without_losing_groups() -> Result<()> {
    let f = Fixture::new()?;
    for i in 1..=8 {
        f.app.store.remember_group(-1000 - i, 10)?;
    }
    let first = f.app.my_groups(10, 0, 100).await?;
    assert_eq!(callback_for(&first, "›"), "h:groups.1");
    assert!(!first.to_string().contains("s:-1001:"));
    f.click(10, 10, "h:groups.1").await?;
    let last = f.requests("editMessageText").pop().unwrap();
    assert!(last.to_string().contains("s:-1001:"));
    assert_eq!(callback_for(&last, "‹"), "h:groups.0");
    assert_eq!(f.requests("getChat").len(), 8);
    Ok(())
}

impl Fixture {
    async fn photo_scan(&mut self, uid: i64, mid: i64) -> Result<media_scan::Scan> {
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        self.app.models = Some(tx);
        let now = Utc::now().timestamp();
        self.app.store.save(
            -1001,
            &json!({"porn":"warn","scanMedia":true,"pornThreshold":95,"flood":"off"}),
            now,
        )?;
        self.app.update(&json!({"message":{"chat":chat_info(-1001),"message_id":mid,
            "from":{"id":uid},"date":now,"photo":[{"file_id":"xyz","file_unique_id":"x","width":320,"height":320}]}}),now).await?;
        let local_models::Job::Media(scan) = rx.try_recv()? else {
            panic!("expected media")
        };
        Ok(scan)
    }
}

#[tokio::test]
async fn image_decisions_use_the_group_threshold_and_do_not_apply_twice() -> Result<()> {
    let mut f = Fixture::new()?;
    let scan = f.photo_scan(42, 1).await?;
    for score in [0.0, 0.9499, f64::NAN, 1.1] {
        scan.apply(&f.app, score).await?;
    }
    assert!(f.requests("deleteMessage").is_empty());
    scan.apply(&f.app, 0.95).await?;
    scan.apply(&f.app, 0.99).await?;
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":-1001,"message_id":1})]
    );
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    assert!(
        f.requests("sendMessage").last().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("18+")
    );
    Ok(())
}

#[tokio::test]
async fn outdated_media_results_never_moderate_edits_exemptions_or_administrators() -> Result<()> {
    let mut f = Fixture::new()?;
    let scan = f.photo_scan(42, 1).await?;
    let now = Utc::now().timestamp();
    f.app.update(&json!({"edited_message":{"chat":chat_info(-1001),"message_id":1,"from":{"id":42},"date":now,"edit_date":now,"text":"правка"}}),now).await?;
    scan.apply(&f.app, 1.0).await?;
    let scan = f.photo_scan(43, 2).await?;
    f.app.store.set_role(-1001, 43, "free")?;
    scan.apply(&f.app, 1.0).await?;
    let scan = f.photo_scan(44, 3).await?;
    f.app
        .store
        .save(-1001, &json!({"porn":"ban","scanMedia":true}), now)?;
    scan.apply(&f.app, 1.0).await?;
    let scan = f.photo_scan(10, 4).await?;
    scan.apply(&f.app, 1.0).await?;
    let scan = f.photo_scan(45, 5).await?;
    f.app
        .store
        .save(-1001, &json!({"porn":"warn","scanMedia":false}), now)?;
    scan.apply(&f.app, 1.0).await?;
    assert!(f.requests("deleteMessage").is_empty());
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("sendMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn file_analysis_needs_opt_in_and_reuses_cached_scores_without_downloading_again()
-> Result<()> {
    let mut f = Fixture::new()?;
    let now = Utc::now().timestamp();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    f.app.models = Some(tx);
    let photo = json!({"message":{"chat":chat_info(-1001),"message_id":50,
        "from":{"id":42},"date":now,"photo":[{"file_id":"xyz","file_unique_id":"x"}]}});
    f.app.store.save(-1001, &json!({"porn":"delete"}), now)?;
    f.app.update(&photo, now).await?;
    assert!(rx.try_recv().is_err());
    let scan = f.photo_scan(42, 51).await?;
    f.app
        .store
        .put("score:v1:-1001:x", &json!(0.98), now + 300)?;
    scan.process(&f.app, std::path::Path::new("/no-such-service"))
        .await?;
    assert!(f.requests("getFile").is_empty());
    assert_eq!(f.requests("deleteMessage").len(), 1);
    let next = f.photo_scan(43, 52).await?;
    f.app.store.remove("score:v1:-1001:x")?;
    assert!(
        next.process(&f.app, std::path::Path::new("/no-such-service"))
            .await
            .is_err()
    );
    assert_eq!(f.requests("deleteMessage").len(), 1);
    assert_eq!(f.requests("getFile").len(), 1);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn queued_translation_is_local_and_replies_to_the_original_message_in_its_topic() -> Result<()>
{
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixListener,
    };
    let mut f = Fixture::new()?;
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    f.app.models = Some(tx);
    let now = Utc::now().timestamp();
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"from":{"id":12},"message_id":13,"date":now,
        "text":"/trad ru","is_topic_message":true,"message_thread_id":8,
        "reply_to_message":{"message_id":12,"from":{"id":99},"caption":"Hello!"}}}),
            now,
        )
        .await?;
    let local_models::Job::Translate(job) = rx.try_recv()? else {
        panic!("expected translate")
    };
    let path = std::env::temp_dir().join(format!("tg-{:016x}.sock", rand::random::<u64>()));
    let socket = UnixListener::bind(&path)?;
    let server = async {
        let (mut client, _) = socket.accept().await.unwrap();
        let mut bytes = [0; 15];
        client.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"TGM1\x02\0\0\0\x06Hello!");
        let body = json!({"translatedText":"Привет!"}).to_string();
        client.write_u32(body.len() as u32).await.unwrap();
        client.write_all(body.as_bytes()).await.unwrap();
    };
    let (_, result) = tokio::join!(server, job.process(&f.app, &path));
    std::fs::remove_file(path)?;
    result?;
    let sent = f.requests("sendMessage").pop().unwrap();
    assert_eq!(sent["chat_id"], -1001);
    assert_eq!(sent["reply_parameters"]["message_id"], 12);
    assert_eq!(sent["message_thread_id"], 8);
    assert_eq!(sent["text"], "🌐 Перевод · RU\n\nПривет!");
    Ok(())
}

fn partial_permissions(id: i64, until: i64) -> Value {
    let mut before = app::permissions(true);
    before["status"] = json!("restricted");
    before["is_member"] = json!(true);
    before["user"] = json!({"id":id,"first_name":"Тест"});
    before["can_send_photos"] = json!(false);
    before["until_date"] = json!(until);
    before
}

#[tokio::test]
async fn expiry_of_a_shorter_mute_restores_the_original_permissions_even_after_cleanup()
-> Result<()> {
    for prior in [0, Utc::now().timestamp() + 7200] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        *live.borrow_mut() = partial_permissions(42, prior);
        f.message(-1001, 10, 1, "/mute 42 15m").await?;
        let key = "sanction:-1001:42";
        let ticket = f.app.store.get(key, 0)?;
        let ends = num(&ticket["until"]);
        assert_eq!(ticket["telegramUntil"], prior);
        assert!(ends > 0);
        f.app.sweep_sanctions(ends - 1).await?;
        assert_eq!(live.borrow()["can_send_messages"], false);
        f.app.store.cleanup(ends)?;
        f.app.sweep_sanctions(ends).await?;
        f.app.sweep_sanctions(ends + 2).await?;
        assert_eq!(live.borrow()["can_send_messages"], true);
        assert_eq!(live.borrow()["can_send_photos"], false);
        assert_eq!(live.borrow()["until_date"], prior);
        assert_eq!(f.requests("restrictChatMember").len(), 2);
        assert!(f.app.store.get(key, 0)?.is_null());
    }
    Ok(())
}

#[tokio::test]
async fn mute_undo_preserves_prior_restrictions_and_respects_new_admin_changes() -> Result<()> {
    for mode in ["button", "command", "changed"] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        let prior = Utc::now().timestamp() + 5400;
        *live.borrow_mut() = partial_permissions(42, prior);
        f.message(-1001, 10, 1, "/mute 42 5m").await?;
        f.message(-1001, 10, 2, "/mute 42 15m").await?;
        let undo = callback_for(f.requests("sendMessage").last().unwrap(), "🔊 Снять мут");
        let ends = num(&f.app.store.get("sanction:-1001:42", 0)?["until"]);
        if mode == "changed" {
            live.borrow_mut()["can_send_audios"] = json!(true);
        }
        if mode == "command" {
            f.message(-1001, 10, 3, "/unmute 42").await?;
        } else {
            f.click(-1001, 10, &undo).await?;
        }
        f.app.sweep_sanctions(ends).await?;
        assert_eq!(live.borrow()["can_send_messages"], mode != "changed");
        assert_eq!(live.borrow()["can_send_photos"], false);
        assert_eq!(live.borrow()["until_date"], prior);
        assert_eq!(
            f.requests("restrictChatMember").len(),
            if mode == "changed" { 2 } else { 3 }
        );
    }
    Ok(())
}

#[tokio::test]
async fn external_edits_between_member_lookups_invalidate_a_mute_button() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.message(-1001, 10, 1, "/mute 42 15m").await?;
    let undo = callback_for(f.requests("sendMessage").last().unwrap(), "🔊 Снять мут");
    let base = f.app.api.mock.take().unwrap();
    let seen = Cell::new(false);
    f.app.api.mock = Some(Box::new(move |method, body| {
        let mut result = base(method, body)?;
        if method == "getChatMember" && body["user_id"] == 42 && seen.replace(true) {
            result["until_date"] = json!(0);
        }
        Ok(result)
    }));
    f.click(-1001, 10, &undo).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn admin_with_only_pin_rights_cannot_punish_or_undo_a_mute() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.message(-1001, 10, 1, "/mute 42 10m").await?;
    let k = callback_for(f.requests("sendMessage").last().unwrap(), "🔊 Снять мут");
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let mut v = base(method, body)?;
        if method == "getChatMember" && body["user_id"] == 10 {
            v["can_restrict_members"] = json!(false);
            v["can_delete_messages"] = json!(false);
        }
        Ok(v)
    }));
    assert!(f.message(-1001, 10, 2, "/ban 42").await.is_err());
    assert!(f.message(-1001, 10, 3, "/rdelall 42").await.is_err());
    f.click(-1001, 10, &k).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("deleteAllMessageReactions").is_empty());
    f.message(-1001, 10, 4, "/pin Объявление").await?;
    assert_eq!(f.requests("pinChatMessage").len(), 1);
    Ok(())
}

#[tokio::test]
async fn bulk_mutes_resolve_multiple_identifiers_and_require_original_confirmation() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.app
        .store
        .observe(-1001, &json!({"id":42,"username":"Demo"}), 99, "seen")?;
    f.app.store.set_role(-1001, 44, "helper")?;
    f.message(-1001, 10, 1, "/mmute @demo, t.me/demo 43 44 | 2ч 5м <флуд>")
        .await?;
    let preview = f.requests("sendMessage").pop().unwrap();
    assert!(text(&preview["text"]).contains("0 из 3"));
    assert!(text(&preview["text"]).contains("&lt;флуд&gt;"));
    let ok = callback_for(&preview, "✅ Подтвердить");
    f.click(-1001, 11, &ok).await?;
    f.click(-1002, 10, &ok).await?;
    f.app.multi_step(100).await?;
    assert!(f.requests("restrictChatMember").is_empty());
    f.click(-1001, 10, &ok).await?;
    f.click(-1001, 10, &ok).await?;
    f.app.store.cleanup(100)?;
    let before = Utc::now().timestamp();
    for now in 100..=105 {
        f.app.multi_step(now).await?;
    }
    let applied = f.requests("restrictChatMember");
    assert_eq!(applied.len(), 2);
    assert_eq!(applied[0]["user_id"], 42);
    assert_eq!(applied[1]["user_id"], 43);
    assert!(
        (before + 7500..=Utc::now().timestamp() + 7500).contains(&num(&applied[0]["until_date"]))
    );
    let last = f.requests("editMessageText").pop().unwrap();
    assert!(text(&last["text"]).contains("3 из 3"));
    assert!(text(&last["text"]).contains("защищён"));
    assert_eq!(last["reply_markup"]["inline_keyboard"], json!([]));
    Ok(())
}

#[tokio::test]
async fn bulk_jobs_honor_stop_demotion_and_changed_usernames() -> Result<()> {
    for mode in ["stop", "demoted", "changed", "crash"] {
        let f = Fixture::new()?;
        f.app
            .store
            .observe(-1001, &json!({"id":43,"username":"past_name"}), 99, "seen")?;
        f.message(-1001, 10, 1, "/multiban 42, @past_name, 44 | 1д спам")
            .await?;
        let ok = callback_for(f.requests("sendMessage").last().unwrap(), "✅ Подтвердить");
        f.click(-1001, 10, &ok).await?;
        let stop = callback_for(
            f.requests("editMessageText").last().unwrap(),
            "⏹ Остановить",
        );
        f.app.multi_step(100).await?;
        match mode {
            "stop" => f.click(-1001, 10, &stop).await?,
            "demoted" => f.admin.set(false),
            "crash" => {
                let (k, mut state) = f.app.store.due("multi-run:", 101)?.pop().unwrap();
                state["cursor"] = json!(2);
                state["results"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("❔ нет ответа"));
                f.app.store.put(&k, &state, 101)?;
            }
            _ => {}
        }
        for now in 101..=105 {
            f.app.multi_step(now).await?;
        }
        let banned = f.requests("banChatMember");
        assert_eq!(banned[0]["user_id"], 42);
        assert_eq!(
            banned.len(),
            if matches!(mode, "stop" | "demoted") {
                1
            } else {
                2
            },
            "{mode}"
        );
        if banned.len() == 2 {
            assert_eq!(banned[1]["user_id"], 44);
        }
        assert!(f.app.store.due("multi-run:", 500)?.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn invalid_or_expired_mass_commands_have_no_side_effects() -> Result<()> {
    let f = Fixture::new()?;
    for (uid, input) in [
        (11, "/mban 42 43"),
        (10, "/mban 42 43 | 9s"),
        (10, "/mmute 10 42"),
        (10, "/mkick 999 42"),
        (10, "/mmute @unknown, 42"),
        (10, "/mban 42 t.me/demo/1"),
    ] {
        assert!(f.message(-1001, uid, 1, input).await.is_err(), "{input}");
    }
    let many = (100..=120)
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        f.message(-1001, 10, 1, &format!("/mban {many}"))
            .await
            .is_err()
    );
    f.message(-1001, 10, 2, "/mban 42").await?;
    let button = callback_for(f.requests("sendMessage").last().unwrap(), "✅ Подтвердить");
    f.app.store.cleanup(223)?;
    f.click(-1001, 10, &button).await?;
    f.app.multi_step(224).await?;
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("restrictChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn per_rule_warning_expiry_reason_and_silence_reach_real_updates() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"links":"warn","autoWarnDuration":600,"flood":"off"}),
        99,
    )?;
    for (op, value) in [("warn", "2ч"), ("reason", "Ссылка <вне списка>")] {
        f.click(10, 10, &format!("e:-1001:period:links:{op}"))
            .await?;
        f.message(10, 10, 1, value).await?;
    }
    f.message(-1001, 11, 7, "https://example.org").await?;
    let list = f.app.store.warning_list(-1001, 11)?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["expires"], 7300);
    assert_eq!(list[0]["reason"], "Ссылка <вне списка>");
    let sent = f.requests("sendMessage");
    assert!(text(&sent.last().unwrap()["text"]).contains("Ссылка &lt;вне списка&gt;"));
    f.click(10, 10, "t:-1001:period:links:silent").await?;
    let count = f.requests("sendMessage").len();
    f.message(-1001, 12, 8, "https://example.org").await?;
    assert_eq!(f.requests("sendMessage").len(), count);
    assert_eq!(f.app.store.warning_list(-1001, 12)?.len(), 1);
    assert_eq!(f.app.store.expire_warnings(7299)?, 0);
    assert_eq!(f.app.store.expire_warnings(7300)?, 2);
    Ok(())
}

#[tokio::test]
async fn role_deadlines_and_revoke_only_affect_the_named_role() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/muter 42 1ч 30м смена <А>")
        .await?;
    assert_eq!(
        f.app.store.role_deadlines(-1001, 42)?,
        json!({"muter":5500})
    );
    let sent = f.requests("sendMessage");
    assert!(text(&sent.last().unwrap()["text"]).contains("&lt;А&gt;"));
    f.message(-1001, 10, 2, "/helper 42 1д").await?;
    f.message(-1001, 10, 3, "/cleaner 42").await?;
    f.message(-1001, 10, 4, "/unhelper 42").await?;
    assert_eq!(f.app.store.roles(-1001, 42)?, ["cleaner", "muter"]);
    f.message(-1001, 10, 5, "/muter 42 2ч").await?;
    assert_eq!(
        f.app.store.role_deadlines(-1001, 42)?,
        json!({"muter":7300})
    );
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":6,"date":5600,
        "from":{"id":42,"first_name":"test"},"text":"/mute 74 1ч"}}),
            5600,
        )
        .await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":7,"date":7300,
        "from":{"id":42,"first_name":"test"},"text":"/mute 75 1ч"}}),
            7300,
        )
        .await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    assert_eq!(f.app.store.roles(-1001, 42)?, ["cleaner"]);
    Ok(())
}

#[tokio::test]
async fn free_is_timed_and_cofounder_is_owner_only() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/cofounder 42").await?;
    assert!(f.app.store.roles(-1001, 42)?.is_empty());
    f.message(-1001, 10, 2, "/free 42 30м").await?;
    assert_eq!(f.app.store.role_deadlines(-1001, 42)?, json!({"free":1900}));
    assert!(text(&f.requests("sendMessage").last().unwrap()["text"]).contains("unix=\"1900\""));
    f.message(-1001, 10, 3, "/free 42").await?;
    assert_eq!(f.app.store.role_deadlines(-1001, 42)?, json!({"free":1900}));
    f.message(-1001, 10, 4, "/free 42 0").await?;
    assert_eq!(f.app.store.expire_roles(2000)?, 0);
    assert_eq!(f.app.store.roles(-1001, 42)?, ["free"]);
    Ok(())
}

#[tokio::test]
async fn private_restriction_lists_check_the_current_rights_and_receipt() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    f.message(-1001, 10, 1, "/mute 42 2ч реклама <ссылка>")
        .await?;
    f.message(-1001, 10, 2, "/mutelist").await?;
    let report = f
        .requests("sendMessage")
        .into_iter()
        .find(|m| m["chat_id"] == 10)
        .unwrap();
    assert!(text(&report["text"]).contains("реклама &lt;ссылка&gt;"));
    let show = callback_for(&report, "1. @demo");
    f.click(-1001, 10, &show).await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    f.admin.set(false);
    f.click(10, 10, &show).await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    f.admin.set(true);
    f.click(10, 10, &show).await?;
    let item = f.requests("sendMessage").pop().unwrap();
    assert_eq!(item["chat_id"], 10);
    let cancel = callback_for(&item, "🔊 Снять мут");
    f.message(-1001, 10, 3, "/mute 42 3ч").await?;
    f.click(10, 10, &cancel).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    let late = json!({"status":"member","user":{"id":42}});
    f.app.reconcile_restriction(-1001, 42, &late, 100).await?;
    assert_eq!(f.app.store.sanctions(-1001, "mute", 100, 0)?.len(), 1);
    *live.borrow_mut() = late.clone();
    f.app.reconcile_restriction(-1001, 42, &late, 100).await?;
    assert!(f.app.store.sanctions(-1001, "mute", 100, 0)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn activity_reports_do_not_expose_a_hidden_roster_and_stop_after_demotion() -> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .save(-1001, &json!({"hideUsers":true,"flood":"off"}), 99)?;
    for id in 21..=35 {
        f.message(-1001, id, id, "текст").await?;
    }
    f.message(-1001, 10, 50, "/top10 7").await?;
    let first = f.requests("sendMessage");
    let images = f.requests("sendPhoto");
    if let Some(photo) = images.first() {
        assert_eq!(photo["chat_id"], 10);
        assert_eq!(photo["protect_content"], true);
        assert_eq!(text(&photo["caption"]).matches("tg://user").count(), 10);
    } else {
        assert_eq!(first[0]["chat_id"], 10);
        assert_eq!(text(&first[0]["text"]).matches("tg://user").count(), 10);
    }
    assert!(
        first
            .iter()
            .filter(|m| m["chat_id"] == -1001)
            .all(|m| !text(&m["text"]).contains("tg://user"))
    );
    f.message(-1001, 10, 51, "/views 7").await?;
    let reports = f.requests("sendMessage");
    let list = reports.iter().rev().find(|s| s["chat_id"] == 10).unwrap();
    let next = callback_for(list, "➡️");
    f.click(10, 10, &next).await?;
    assert_eq!(
        text(&f.requests("editMessageText")[0]["text"])
            .matches("tg://user")
            .count(),
        5 // Fifteen speakers. The person requesting the report has only issued commands.
    );
    f.admin.set(false);
    f.click(10, 10, &next).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn warning_list_shortcut_and_chat_id_preserve_the_right_scope() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(-1001, &json!({"hideUsers":true}), 100)?;
    f.message(-1001, 10, 1, "/warn 42 тест").await?;
    f.message(-1001, 10, 2, "/ammoniti").await?;
    let report = f
        .requests("sendMessage")
        .into_iter()
        .find(|m| m["chat_id"] == 10)
        .unwrap();
    assert!(
        report["reply_markup"]
            .to_string()
            .contains("s:-1001:warning_user.42")
    );
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":3,"date":100,
        "message_thread_id":22,"is_topic_message":true,"from":{"id":10},"text":"/chatid"}}),
            100,
        )
        .await?;
    let sent = f.requests("sendMessage").pop().unwrap();
    assert!(text(&sent["text"]).contains("<code>-1001</code>"));
    assert!(text(&sent["text"]).contains("<code>22</code>"));
    assert_eq!(sent["message_thread_id"], 22);
    Ok(())
}

#[tokio::test]
async fn rich_rules_keep_telegram_entities_in_text_captions_and_previews() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "t:-1001:accessRules.private").await?;
    f.click(10, 10, "e:-1001:rules").await?;
    let value = "  👋 {MENTION}, привет!  ";
    f.app.update(&json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":1,
        "text":value,"entities":[{"type":"bold","offset":5,"length":9},{"type":"italic","offset":16,"length":7}]}}),100).await?;
    f.message(-1001, 11, 2, "/rules").await?;
    let mut messages = f.requests("sendMessage");
    let notice = messages.pop().unwrap();
    assert_eq!(notice["chat_id"], -1001);
    assert!(text(&notice["text"]).contains("Открыть ответ в личном чате"));
    let sent = messages.pop().unwrap();
    assert_eq!(sent["chat_id"], 11);
    assert_eq!(sent["text"], "👋 Test, привет!");
    assert_eq!(
        sent["entities"][0],
        json!({"type":"bold","offset":3,"length":4})
    );
    assert_eq!(sent["entities"][1]["url"], "tg://user?id=11");
    assert_eq!(
        sent["entities"][2],
        json!({"type":"italic","offset":9,"length":7})
    );
    f.click(10, 10, "m:-1001:rules").await?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":3,
        "photo":[{"file_id":"original"}]}}),
            100,
        )
        .await?;
    f.message(-1001, 11, 4, "/rules").await?;
    let caption = f.requests("sendPhoto").pop().unwrap();
    assert_eq!(caption["caption"], sent["text"]);
    assert_eq!(caption["caption_entities"], sent["entities"]);
    f.click(10, 10, "v:-1001:rules.all").await?;
    let preview = f.requests("sendPhoto").pop().unwrap();
    assert_eq!(preview["chat_id"], 10);
    assert_eq!(preview["caption_entities"][1]["url"], "tg://user?id=10");
    f.click(10, 10, "e:-1001:rules").await?;
    f.message(10, 10, 5, "Новый текст").await?;
    f.message(-1001, 11, 6, "/rules").await?;
    assert!(f.requests("sendPhoto").last().unwrap()["caption_entities"].is_null());
    Ok(())
}

#[tokio::test]
async fn emoji_fallback_is_only_used_after_an_explicit_bad_request() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let result = base(method, body)?;
        if body["entities"][0]["type"] == "custom_emoji" {
            if body["text"] == "🚀" {
                return Api::decode(method, json!({"ok":false,"error_code":400}));
            }
            anyhow::bail!("timeout");
        }
        Ok(result)
    }));
    let body = json!({"text":"🚀","entities":[{"type":"custom_emoji","offset":0,"length":2,"custom_emoji_id":"123"},
        {"type":"bold","offset":0,"length":2}]});
    f.app.api.send(10, body.clone()).await?;
    let sent = f.requests("sendMessage");
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1]["entities"],
        json!([{"type":"bold","offset":0,"length":2}])
    );
    let mut other = body;
    other["text"] = json!("💬");
    assert!(f.app.api.send(10, other).await.is_err());
    assert_eq!(f.requests("sendMessage").len(), 3);
    Ok(())
}

#[tokio::test]
async fn pin_commands_preserve_notification_choice_and_native_formatting() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        Ok(if method == "copyMessage" {
            json!({"message_id":77})
        } else {
            v
        })
    }));
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":1,"date":100,
        "message_thread_id":22,"is_topic_message":true,"from":{"id":10},"text":"/spin 👋 Важно",
        "entities":[{"type":"bold","offset":9,"length":5}]}}),
            100,
        )
        .await?;
    let sent = f.requests("sendMessage");
    assert_eq!(sent[0]["text"], "👋 Важно");
    assert_eq!(sent[0]["entities"][0]["offset"], 3);
    assert_eq!(sent[0]["disable_notification"], true);
    assert_eq!(sent[0]["message_thread_id"], 22);
    let mut reply = json!({"message":{"chat":chat_info(-1001),"message_id":2,"date":100,"from":{"id":10},
        "text":"/npin","reply_to_message":{"message_id":42,"from":{"id":11}}}});
    f.app.update(&reply, 100).await?;
    reply["message"]["text"] = json!("/pin");
    reply["message"]["message_id"] = json!(3);
    f.app.update(&reply, 100).await?;
    assert_eq!(f.requests("copyMessage").len(), 1);
    let pins = f.requests("pinChatMessage");
    assert_eq!(pins[0]["disable_notification"], true);
    assert_eq!(pins[1]["message_id"], 77);
    assert_eq!(pins[1]["disable_notification"], false);
    assert_eq!(pins[2]["message_id"], 42);
    Ok(())
}

#[tokio::test]
async fn clear_pins_binds_the_actor_message_topic_and_current_permissions() -> Result<()> {
    for (forum, topic, method) in [
        (false, 0, "unpinAllChatMessages"),
        (true, 0, "unpinAllGeneralForumTopicMessages"),
        (true, 27, "unpinAllForumTopicMessages"),
    ] {
        let f = Fixture::new()?;
        let mut group = chat_info(-1001);
        group["is_forum"] = json!(forum);
        let mut message = json!({"chat":group,"from":{"id":10},"message_id":17,"text":"/unpinall","date":100,
            "is_topic_message":topic>0,"message_thread_id":topic});
        f.app.update(&json!({"message":message}), 100).await?;
        let sent = f.requests("sendMessage").pop().unwrap();
        let data = callback_for(&sent, "✅ Снять все");
        message["from"]["id"] = json!(999);
        message["message_id"] = json!(88);
        let mut click =
            json!({"callback_query":{"id":"q","message":message,"data":data,"from":{"id":11}}});
        f.app.update(&click, 101).await?;
        click["callback_query"]["from"]["id"] = json!(10);
        f.admin.set(false);
        f.app.update(&click, 102).await?;
        f.admin.set(true);
        let mut other = click.clone();
        other["callback_query"]["message"]["message_id"] = json!(89);
        f.app.update(&other, 103).await?;
        other["callback_query"]["message"]["message_id"] = json!(88);
        other["callback_query"]["message"]["is_topic_message"] = json!(true);
        other["callback_query"]["message"]["message_thread_id"] = json!(99);
        f.app.update(&other, 104).await?;
        assert!(f.requests(method).is_empty());
        f.app.update(&click, 105).await?;
        f.app.update(&click, 106).await?;
        assert_eq!(f.requests(method).len(), 1);
        assert!(f.requests("deleteMessage").is_empty());
        if topic > 0 {
            assert_eq!(f.requests(method)[0]["message_thread_id"], topic);
        }
        if forum {
            assert!(f.requests("unpinAllChatMessages").is_empty());
        }
    }
    Ok(())
}

#[tokio::test]
async fn log_sends_a_copy_only_to_the_configured_destination_without_deleting() -> Result<()> {
    let mut f = Fixture::new()?;
    f.log_channel();
    f.app.store.save(-1001, &json!({"logChat":-1009}), 99)?;
    let mut event = json!({"message":{"chat":chat_info(-1001),"message_id":7,"from":{"id":11},"text":"/log для проверки",
        "reply_to_message":{"message_id":5,"from":{"id":44}}}});
    f.app.update(&event, 100).await?;
    assert!(f.requests("copyMessage").is_empty());
    event["message"]["from"]["id"] = json!(10);
    f.app.update(&event, 100).await?;
    assert_eq!(
        f.requests("copyMessage"),
        [
            json!({"chat_id":-1009,"from_chat_id":-1001,"message_id":5,"disable_notification":true,"protect_content":true})
        ]
    );
    assert!(f.requests("deleteMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn personal_commands_deliver_media_variants_and_keep_scope_after_edits() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/personal привет = Привет, {MENTION}!")
        .await?;
    let entry = f.requests("sendMessage").pop().unwrap();
    let private = callback_for(&entry, "👥 Куда · В группу");
    f.click(-1001, 10, &private).await?;
    let current = f.requests("editMessageText").pop().unwrap();
    let add = callback_for(&current, "➕ Добавить ответ");
    f.click(10, 10, &add).await?;
    f.app.update(&json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":4,
        "photo":[{"file_id":"file"}],"caption":"👋 Салют","caption_entities":[{"type":"bold","offset":3,"length":5}]}}),100).await?;
    let edit = f.requests("sendMessage").pop().unwrap();
    let preview = callback_for(&edit, "👁 Посмотреть");
    f.click(10, 10, &preview).await?;
    assert_eq!(f.requests("sendPhoto").last().unwrap()["chat_id"], 10);
    let button = callback_for(&edit, "🔗 Кнопки");
    f.click(10, 10, &button).await?;
    f.message(10, 10, 5, "Сайт - https://example.org").await?;
    f.message(-1001, 11, 6, "/привет").await?;
    let caption = f.requests("sendPhoto").pop().unwrap();
    assert_eq!(caption["chat_id"], 11);
    assert_eq!(caption["caption_entities"][0]["type"], "bold");
    assert_eq!(
        caption["reply_markup"]["inline_keyboard"][0][0]["url"],
        "https://example.org"
    );
    let body = f.requests("sendMessage").pop().unwrap();
    assert_eq!(body["entities"][0]["url"], "tg://user?id=11");
    f.click(-1001, 10, &private).await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    f.message(-1001, 10, 7, "/remove привет").await?;
    assert!(f.app.config(-1001)?["responseOptions"]["custom"]["привет"].is_null());
    Ok(())
}

#[tokio::test]
async fn custom_phrases_obey_visibility_and_do_not_replace_other_triggers() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/reply из какой группы = {GROUP}")
        .await?;
    let message = f.requests("sendMessage").pop().unwrap();
    let restrict = callback_for(&message, "👤 Кто вызывает · Все");
    f.click(-1001, 10, &restrict).await?;
    let count = f.requests("sendMessage").len();
    f.message(-1001, 11, 2, "Из   какой группы").await?;
    assert_eq!(f.requests("sendMessage").len(), count);
    f.message(-1001, 10, 3, "из какой группы").await?;
    assert_eq!(f.requests("sendMessage").last().unwrap()["text"], "Test");
    f.message(-1001, 10, 4, "/unreply из какой группы").await?;
    assert!(f.app.config(-1001)?["replies"]["из какой группы"].is_null());
    f.message(-1001, 10, 5, "/personal abc").await?;
    f.message(-1001, 10, 6, "это не ответ").await?;
    assert!(f.app.config(-1001)?["custom"]["abc"].is_null());
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"from":{"id":10},"message_id":7,
        "reply_to_message":{"message_id":88},"text":"текст команды"}}),
            100,
        )
        .await?;
    assert_eq!(f.app.config(-1001)?["custom"]["abc"], "текст команды");
    Ok(())
}

#[tokio::test]
async fn word_and_alias_shortcuts_share_validation_and_prevent_privilege_escalation() -> Result<()>
{
    let f = Fixture::new()?;
    f.message(-1001, 11, 1, "/badd тест").await?;
    assert_eq!(f.app.config(-1001)?["bannedWords"], json!([]));
    f.message(-1001, 10, 2, "/badd тест, спам").await?;
    f.message(-1001, 10, 3, "/badd реклама").await?;
    f.message(-1001, 10, 4, "/bdel тест").await?;
    f.message(-1001, 10, 5, "/b2add второй список").await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["bannedWords"], json!(["спам", "реклама"]));
    assert_eq!(cfg["bannedWords2"], json!(["второй список"]));
    f.message(-1001, 10, 6, "/alias выдать = /mute").await?;
    f.message(-1001, 11, 7, "/выдать 12 2ч").await?;
    assert!(f.requests("restrictChatMember").is_empty());
    f.message(-1001, 10, 8, "/выдать 12 2ч").await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.message(-1001, 10, 9, "/unalias выдать").await?;
    assert!(f.app.config(-1001)?["aliases"]["выдать"].is_null());
    Ok(())
}

#[tokio::test]
async fn block_one_sticker_or_a_pack_with_group_and_actor_bound_buttons() -> Result<()> {
    let f = Fixture::new()?;
    let sticker = json!({"file_id":"first","file_unique_id":"AA1","set_name":"Set_A","emoji":"👍"});
    let cmd = json!({"message":{"chat":chat_info(-1001),"message_id":1,"from":{"id":10},"text":"/block",
        "reply_to_message":{"message_id":10,"sticker":sticker}}});
    f.app.update(&cmd, 100).await?;
    let choice = f.requests("sendMessage").pop().unwrap();
    let pack = callback_for(&choice, "📦 Весь набор Set_A");
    let file = callback_for(&choice, "🎟 Только этот стикер");
    f.click(-1001, 11, &pack).await?;
    f.click(-1002, 10, &pack).await?;
    assert!(f.app.config(-1001)?["blockedMedia"].is_null());
    f.click(-1001, 10, &pack).await?;
    f.click(-1001, 10, &file).await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["blockedMedia"].as_object().unwrap().len(), 1);
    assert_eq!(cfg["blockedMedia"]["pack:set_a"]["file"], "first");
    for (chat, uid, mid, set) in [
        (-1001, 11, 11, "set_a"),
        (-1001, 10, 12, "Set_A"),
        (-1002, 11, 13, "Set_A"),
        (-1001, 11, 14, "set_b"),
    ] {
        f.app.update(&json!({"message":{"chat":chat_info(chat),"message_id":mid,"from":{"id":uid},"date":100,
            "sticker":{"file_id":"second","file_unique_id":"AA2","set_name":set}}}),100).await?;
    }
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":-1001,"message_id":11})]
    );
    f.click(10, 10, "s:-1001:blocked.0").await?;
    let menu = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&menu, "📦 Set_A")).await?;
    assert_eq!(f.requests("sendSticker")[0]["sticker"], "first");
    f.click(10, 10, &callback_for(&menu, "🔓")).await?;
    let confirm = f.requests("editMessageText").pop().unwrap();
    let drop = callback_for(&confirm, "✅ Снять блокировку");
    f.click(10, 10, &drop).await?;
    assert!(f.app.config(-1001)?["blockedMedia"]["pack:set_a"].is_null());
    f.app.update(&cmd, 100).await?;
    let old = f.requests("sendMessage").pop().unwrap();
    f.click(-1001, 10, &callback_for(&old, "📦 Весь набор Set_A"))
        .await?;
    f.click(10, 10, &drop).await?;
    assert!(f.app.config(-1001)?["blockedMedia"]["pack:set_a"].is_object());
    Ok(())
}

#[tokio::test]
async fn gif_blocks_survive_file_id_changes_but_never_turn_into_global_media_bans() -> Result<()> {
    let f = Fixture::new()?;
    let mut command = json!({"message":{"chat":chat_info(-1001),"message_id":1,"from":{"id":10},"text":"/block",
        "reply_to_message":{"message_id":10,"animation":{"file_id":"old","file_unique_id":"unique"}}}});
    f.app.update(&command, 100).await?;
    let gif = |id: i64, unique: &str| {
        json!({"message":{"chat":chat_info(-1001),"message_id":id,"date":100,"from":{"id":11},
        "animation":{"file_id":"new","file_unique_id":unique}}})
    };
    f.app.update(&gif(2, "unique"), 100).await?;
    f.app.update(&gif(3, "other"), 100).await?;
    command["message"]["text"] = json!("/unblock");
    f.app.update(&command, 100).await?;
    f.app.update(&gif(4, "unique"), 100).await?;
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":-1001,"message_id":2})]
    );
    Ok(())
}

#[tokio::test]
async fn guard_batch_preserves_per_applicant_order_barriers_and_restart_offset() -> Result<()> {
    let f = Fixture::new()?;
    let make = |id, uid| {
        json!({"update_id":id,"chat_join_request":{
        "chat":chat_info(-1001),"from":{"id":uid},"user_chat_id":uid,"query_id":format!("q{id}")}})
    };
    let mut batch = vec![make(10, 4), make(11, 42), make(12, 43), make(13, 42)];
    batch.push(json!({"update_id":14,"message":{"chat":chat_info(-1001),"from":{"id":10},"message_id":51,"text":"/help","date":100}}));
    batch.push(make(15, 51));
    let (_signal, stop) = Stop::channel();
    let offset = f
        .app
        .dispatch_batch(&batch, "offset:test", 11, &stop)
        .await?;
    assert_eq!(offset, 16);
    assert_eq!(f.app.store.get("offset:test", 0)?, 16);
    f.app
        .dispatch_batch(&batch, "offset:test", 11, &stop)
        .await?;
    let responses = f.requests("answerChatJoinRequestQuery");
    assert_eq!(responses.len(), 4);
    let logged = f.calls.borrow();
    let position = |name| {
        logged
            .iter()
            .position(|(_, v)| v["chat_join_request_query_id"] == name)
            .unwrap()
    };
    let help = logged.iter().position(|(m, _)| m == "sendMessage").unwrap();
    assert!(position("q11") < position("q13") && position("q13") < help);
    assert!(position("q12") < help && help < position("q15"));
    Ok(())
}

impl Fixture {
    fn bot_admin(&mut self) -> Rc<RefCell<Value>> {
        let rights = self.track_target(999);
        *rights.borrow_mut() = json!({"user":{"id":999,"is_bot":true},"status":"administrator",
            "can_delete_messages":true,"can_restrict_members":true,"can_invite_users":true,"can_pin_messages":true});
        rights
    }
}

#[tokio::test]
async fn global_silence_exempts_staff_and_expires_without_a_timer_job() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.message(-1001, 10, 1, "/silence 15м").await?;
    assert_eq!(f.app.config(-1001)?["silenceUntil"], 1000);
    for (uid, role) in [(12, "moderator"), (14, "free"), (15, "helper")] {
        f.app
            .store
            .observe(-1001, &json!({"id":uid}), 100, "seen")?;
        f.app.store.set_role(-1001, uid, role)?;
    }
    for uid in [10, 11, 12, 14, 15] {
        f.message(-1001, uid, uid, "привет").await?;
    }
    f.message(-2002, 11, 40, "другая группа").await?;
    f.app
        .update(
            &json!({"edited_message":{"chat":chat_info(-1001),"message_id":50,
       "from":{"id":11},"text":"правка","date":100}}),
            999,
        )
        .await?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":51,
       "from":{"id":11},"text":"после срока","date":1000}}),
            1000,
        )
        .await?;
    let deleted = f.requests("deleteMessage");
    assert_eq!(
        deleted
            .iter()
            .map(|m| num(&m["message_id"]))
            .collect::<Vec<_>>(),
        [11, 50]
    );
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(f.requests("setChatPermissions").is_empty());
    Ok(())
}

#[tokio::test]
async fn temporary_protection_does_not_overwrite_the_groups_captcha_or_entry_rules() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app.store.save(
        -1001,
        &json!({"captcha":false,"captchaMode":"presentation","massLimit":2}),
        100,
    )?;
    f.message(-1001, 10, 1, "/protezione 1ч").await?;
    let saved = f.app.config(-1001)?;
    assert_eq!(saved["captchaMode"], "presentation");
    assert_eq!(saved["captcha"], false);
    assert_eq!(saved["lockMass"], false);
    assert_eq!(saved["protectionUntil"], 3700);
    assert_eq!(f.app.admission_config(-1001, 3700)?, saved);
    f.join(-1001, 42, 2).await?;
    let challenge = f.app.store.get("captcha:-1001:42", 100)?;
    assert_eq!(challenge["mode"], "math");
    assert_eq!(challenge["action"], "kick");
    f.join(-1001, 43, 3).await?;
    assert_eq!(f.requests("unbanChatMember")[0]["user_id"], 43);
    f.message(-1001, 10, 4, "/unprotection").await?;
    assert_eq!(f.app.admission_config(-1001, 100)?["captcha"], false);
    f.join(-1001, 44, 5).await?;
    assert!(f.app.store.get("captcha:-1001:44", 100)?.is_null());
    assert_eq!(f.requests("unbanChatMember").len(), 1);
    Ok(())
}

#[tokio::test]
async fn separate_mode_buttons_require_live_permission_and_valid_durations() -> Result<()> {
    let mut f = Fixture::new()?;
    let bot = f.bot_admin();
    let root = panel::view(&chat_info(-1001), &f.app.config(-1001)?, "delete");
    f.click(10, 10, &callback_for(&root, "🤫 Полная тишина"))
        .await?;
    let view = f.requests("editMessageText").pop().unwrap();
    let one_hour = callback_for(&view, "1 час");
    assert!(f.message(-1001, 10, 1, "/silence 1с").await.is_err());
    assert!(f.message(-1001, 11, 2, "/protection").await.is_err());
    bot.borrow_mut()["can_delete_messages"] = json!(false);
    f.click(10, 10, &one_hour).await?;
    assert!(f.app.config(-1001)?["silenceUntil"].is_null());
    bot.borrow_mut()["can_delete_messages"] = json!(true);
    f.click(10, 10, &one_hour).await?;
    assert_eq!(f.app.config(-1001)?["silenceUntil"], 3700);
    assert_ne!(f.app.config(-1001)?["silent"], true);
    f.message(-1001, 10, 3, "/unsilence").await?;
    f.click(10, 10, "t:-1001:silent").await?;
    assert_eq!(f.app.config(-1001)?["silent"], true);
    assert_eq!(f.app.config(-1001)?["silenceUntil"], 0);
    Ok(())
}

#[tokio::test]
async fn only_the_owner_or_delegated_cofounder_can_open_settings_to_all_admins() -> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(20);
    owner.borrow_mut()["status"] = json!("creator");
    let other = f.track_target(21);
    *other.borrow_mut() =
        json!({"user":{"id":21},"status":"administrator","can_change_info":false});
    assert!(f.app.panel_chat(-1001, 21).await.is_err());
    assert!(f.message(-1001, 10, 1, "/chimpostazioni").await.is_err());
    f.click(10, 10, "t:-1001:requireChangeInfo.off").await?;
    assert_eq!(f.app.config(-1001)?["requireChangeInfo"], true);
    f.message(-1001, 20, 2, "/whosettings").await?;
    let menu = f.requests("sendMessage").pop().unwrap();
    let open = callback_for(&menu, "Все администраторы");
    f.click(-1001, 20, &open).await?;
    assert_eq!(f.app.config(-1001)?["requireChangeInfo"], false);
    assert!(f.app.panel_chat(-1001, 21).await.is_ok());
    f.app.store.set_role(-1001, 22, "cofounder")?;
    f.click(22, 22, "t:-1001:requireChangeInfo.on").await?;
    assert!(f.app.panel_chat(-1001, 21).await.is_err());
    f.app.store.set_role(-1001, 22, "user")?;
    f.click(22, 22, &open).await?;
    assert_eq!(f.app.config(-1001)?["requireChangeInfo"], true);
    Ok(())
}

#[tokio::test]
async fn language_is_separate_for_each_group_and_private_conversation() -> Result<()> {
    let f = Fixture::new()?;
    f.message(10, 10, 1, "/lang en").await?;
    assert_eq!(f.app.store.get("language:10", 100)?, "en");
    assert_eq!(f.app.config(-1001)?["lang"], "ru");
    f.message(-1001, 10, 2, "/lang en").await?;
    assert_eq!(f.app.config(-1001)?["lang"], "en");
    assert_eq!(f.app.config(-2002)?["lang"], "ru");
    assert!(f.message(-1001, 11, 3, "/lang ru").await.is_err());
    assert_eq!(f.app.config(-1001)?["lang"], "en");
    f.message(10, 10, 4, "/язык ru").await?;
    assert_eq!(f.app.store.get("language:10", 100)?, "ru");
    Ok(())
}

impl Fixture {
    async fn private_backup(&self, user: i64) -> Result<(Value, String)> {
        self.message(-1001, user, 77, "/backup").await?;
        let msg = self
            .requests("sendMessage")
            .into_iter()
            .rev()
            .find(|m| m["chat_id"] == user && text(&m["text"]).contains("/restore "))
            .unwrap();
        let data = callback_for(&msg, "🗑 Удалить копию");
        let code = data.strip_prefix("savecfg:revoke:").unwrap().to_string();
        Ok((msg, code))
    }
    async fn preview_restore(&self, user: i64, code: &str) -> Result<Value> {
        self.message(-2002, user, 83, &format!("/restore {code}"))
            .await?;
        Ok(self
            .requests("sendMessage")
            .into_iter()
            .rev()
            .find(|m| m["chat_id"] == user && text(&m["text"]).contains("Восстановление настроек"))
            .unwrap())
    }
}

#[tokio::test]
async fn forwarded_snapshot_moves_templates_commands_and_stickers_and_can_be_undone() -> Result<()>
{
    let mut f = Fixture::new()?;
    f.track_target(20).borrow_mut()["status"] = json!("creator");
    let source = json!({"rules":"Правила","formatting":{"rules":[{"type":"bold","offset":0,"length":7}]},
       "welcome":"Привет, {name}","attachments":{"welcome":{"type":"photo","file_id":"photo"}},
       "welcomeOn":true,"custom":{"помощь2":"контакты"},"aliases":{"чат":"staff"},"replies":{"привет":"привет!"},
       "magic":{"stable":"mute 15м"},"responseOptions":{"custom":{"помощь2":{"private":true}}},
       "guardMode":"quiz","guardAnswers":["да","нет"],"replyMode":"ignore","captchaMode":"images",
       "blacklist":[777],"logChat":-5005,"requiredChannel":-3003,"staffChat":-6006,"subscription":"ban",
       "requireChangeInfo":false,"defaultTopic":2,"repeatText":"чужой анонс","repeatEnabled1":true});
    let target = json!({"rules":"старый текст","custom":{"старое":"значение"},"blacklist":[321],
        "logChat":-4444,"staffChat":-5555,"requiredChannel":-9999,"subscription":"mute","defaultTopic":44});
    f.app.store.save(-1001, &source, 95)?;
    f.app.store.save(-2002, &target, 95)?;
    f.app.store.set_role(-2002, 42, "helper")?;
    let (msg, code) = f.private_backup(20).await?;
    assert!(!text(&msg["text"]).contains("контакты"));
    let snap = f.app.store.get(&format!("backup:{code}"), 100)?;
    for item in [
        "blacklist",
        "requiredChannel",
        "staffChat",
        "logChat",
        "requireChangeInfo",
        "defaultTopic",
        "replyMode",
    ] {
        assert!(snap["config"].get(item).is_none());
    }
    let raw = format!("Копия настроек\n\n/restore {code}");
    let forward = |id| {
        json!({"message":{"message_id":88,"chat":chat_info(-2002),"text":raw,"date":100,
        "from":{"id":20},"forward_origin":{"type":"user","sender_user":{"id":id}}}})
    };
    assert!(backup::forwarded(&forward(123)["message"], &f.app.bot).is_none());
    f.app.update(&forward(999), 100).await?;
    let preview = f
        .requests("sendMessage")
        .into_iter()
        .rev()
        .find(|m| m["chat_id"] == 20)
        .unwrap();
    let apply = callback_for(&preview, "✅ Восстановить");
    f.click(10, 10, &apply).await?;
    f.click(-2002, 20, &apply).await?;
    assert_eq!(f.app.store.config(-2002)?, target);
    f.click(20, 20, &apply).await?;
    let restored = f.app.config(-2002)?;
    for k in [
        "rules",
        "formatting",
        "welcome",
        "welcomeOn",
        "attachments",
        "custom",
        "responseOptions",
        "replies",
        "aliases",
        "magic",
        "guardMode",
        "guardAnswers",
    ] {
        assert_eq!(restored[k], source[k], "{k}");
    }
    for k in [
        "blacklist",
        "logChat",
        "staffChat",
        "requiredChannel",
        "subscription",
        "defaultTopic",
    ] {
        assert_eq!(restored[k], target[k], "{k}");
    }
    assert_eq!(restored["requireChangeInfo"], true);
    assert_eq!(restored["repeatEnabled1"], false);
    assert_eq!(restored["repeatText"], source["repeatText"]);
    assert_eq!(f.app.store.roles(-2002, 42)?, ["helper"]);
    let undo = callback_for(
        &f.requests("editMessageText").pop().unwrap(),
        "↩️ Вернуть прежние настройки",
    );
    f.click(20, 20, &apply).await?;
    assert_eq!(f.app.config(-2002)?, restored);
    f.click(20, 20, &undo).await?;
    assert_eq!(f.app.store.config(-2002)?, target);
    assert_eq!(f.app.store.config(-1001)?, source);
    f.click(20, 20, &apply).await?;
    assert_eq!(f.app.store.config(-2002)?, target);
    Ok(())
}

#[tokio::test]
async fn backup_revocation_replacement_demotion_and_destination_changes_invalidate_previews()
-> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(20);
    owner.borrow_mut()["status"] = json!("creator");
    f.app.store.save(-1001, &json!({"rules":"новые"}), 90)?;
    assert!(f.message(-1001, 10, 1, "/backup").await.is_err());
    let (_, old) = f.private_backup(20).await?;
    let (saved, code) = f.private_backup(20).await?;
    assert!(
        f.message(-2002, 20, 2, &format!("/restore {old}"))
            .await
            .is_err()
    );
    assert!(
        f.message(-2002, 10, 3, &format!("/restore {code}"))
            .await
            .is_err()
    );
    let first = f.preview_restore(20, &code).await?;
    let apply = callback_for(&first, "✅ Восстановить");
    owner.borrow_mut()["status"] = json!("member");
    f.click(20, 20, &apply).await?;
    assert_eq!(f.app.store.config(-2002)?, json!({}));
    owner.borrow_mut()["status"] = json!("creator");
    f.app
        .store
        .save(-2002, &json!({"rules":"изменены вручную"}), 101)?;
    f.click(20, 20, &apply).await?;
    assert_eq!(f.app.config(-2002)?["rules"], "изменены вручную");
    let second = f.preview_restore(20, &code).await?;
    f.click(20, 20, &callback_for(&saved, "🗑 Удалить копию"))
        .await?;
    f.click(20, 20, &callback_for(&second, "✅ Восстановить"))
        .await?;
    assert_eq!(f.app.config(-2002)?["rules"], "изменены вручную");
    assert!(f.app.store.get(&format!("backup:{code}"), 100)?.is_null());
    Ok(())
}

impl Fixture {
    fn publication_groups(&mut self, groups: &[i64]) -> Result<()> {
        self.bot_admin();
        let base = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let mut out = base(method, body)?;
            if method == "copyMessage" {
                out = json!({"message_id":77});
            } else if method == "getChat" {
                out["title"] = json!(format!("Чат {}", body["chat_id"]));
            }
            Ok(out)
        }));
        for &g in groups {
            self.app.store.remember_group(g, 10)?;
        }
        Ok(())
    }

    async fn publish_button(&self, label: &str) -> Result<Value> {
        let last = self
            .calls
            .borrow()
            .iter()
            .rev()
            .find(|(method, b)| {
                matches!(method.as_str(), "editMessageText" | "sendMessage")
                    && b["reply_markup"]["inline_keyboard"].is_array()
            })
            .unwrap()
            .1
            .clone();
        let data = callback_for(&last, label);
        self.click(10, 10, &data).await?;
        Ok(self.requests("editMessageText").pop().unwrap())
    }
}

#[tokio::test]
async fn multisend_freezes_a_private_preview_and_rechecks_each_group_before_publication()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.publication_groups(&[-1001, -2002, -3003])?;
    f.app.store.save(-1001, &json!({"defaultTopic":29}), 100)?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":2,"date":100,
        "text":"/multisend 🔔 Собрание","entities":[{"type":"bold","offset":14,"length":8}]}}),
            100,
        )
        .await?;
    let sent = f.requests("sendMessage");
    assert_eq!(sent[0]["text"], "🔔 Собрание");
    assert_eq!(sent[0]["entities"][0]["offset"], 3);
    let stale = callback_for(&sent[1], "▫️ Чат -1001");
    f.click(11, 11, &stale).await?;
    f.click(-1001, 10, &stale).await?;
    assert!(f.requests("editMessageText").is_empty());
    let first = f.publish_button("▫️ Чат -1001").await?;
    f.click(10, 10, &stale).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    assert!(!callback_for(&first, "✅ Чат -1001").is_empty());
    f.publish_button("▫️ Чат -2002").await?;
    f.publish_button("🔔 Со звуком").await?;
    let review = f.publish_button("Далее →").await?;
    let body = text(&review["text"]);
    assert!(body.contains("-1001") && body.contains("-2002") && !body.contains("-3003"));
    assert!(f.requests("copyMessage").is_empty());
    f.publish_button("✅ Опубликовать").await?;
    f.click(10, 10, &callback_for(&review, "✅ Опубликовать"))
        .await?;
    f.app.store.cleanup(101)?;
    f.app.post_step(101).await?;
    f.admin.set(false);
    f.app.post_step(102).await?;
    f.app.post_step(103).await?;
    assert_eq!(
        f.requests("copyMessage"),
        vec![json!({"chat_id":-1001,"message_thread_id":29,
       "from_chat_id":10,"message_id":88,"disable_notification":true})]
    );
    let done = f.requests("editMessageText").pop().unwrap();
    assert!(text(&done["text"]).contains("нет доступа"));
    assert!(f.app.store.get("multisend-job:10", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn private_photo_can_be_selected_across_pages_and_stopped_after_one_delivery() -> Result<()> {
    let mut f = Fixture::new()?;
    f.publication_groups(&[-1, -2, -3, -4, -5, -6, -7])?;
    f.message(10, 10, 1, "/multisend").await?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":3,"date":100,
        "photo":[{"file_id":"example"}],"caption":"Фото"}}),
            100,
        )
        .await?;
    let copies = f.requests("copyMessage");
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["chat_id"], 10);
    f.publish_button("▫️ Чат -7").await?;
    f.publish_button("›").await?;
    f.publish_button("▫️ Чат -1").await?;
    f.publish_button("Далее →").await?;
    let run = f.publish_button("✅ Опубликовать").await?;
    let stop = callback_for(&run, "⏹ Остановить");
    f.app.post_step(101).await?;
    f.click(10, 10, &stop).await?;
    f.app.post_step(103).await?;
    let copies = f.requests("copyMessage");
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[1]["message_id"], 77);
    assert_eq!(copies[1]["chat_id"], -7);
    assert!(f.app.store.get("multisend-job:10", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn an_interrupted_delivery_is_never_replayed_after_a_restart() -> Result<()> {
    let mut f = Fixture::new()?;
    f.publication_groups(&[-1001, -2002])?;
    let key = "multisend-job:10";
    let job = json!({"actor":10,"source":77,"panel":88,"stage":"run","deadline":600,"nonce":"example",
        "results":["❔"],"selected":[{"id":-1001,"title":"первая"},{"id":-2002,"title":"вторая"}]});
    f.app.store.put(key, &job, 160)?;
    f.app.post_step(159).await?;
    assert!(f.requests("copyMessage").is_empty());
    f.app.post_step(160).await?;
    assert_eq!(f.requests("copyMessage").len(), 1);
    assert_eq!(f.requests("copyMessage")[0]["chat_id"], -2002);
    assert!(text(&f.requests("editMessageText")[0]["text"]).contains("❔ Не получено"));
    Ok(())
}

#[tokio::test]
async fn only_the_owner_can_promote_with_explicit_rights_in_a_bound_private_dialog() -> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(20);
    owner.borrow_mut()["status"] = json!("creator");
    let bot = f.bot_admin();
    bot.borrow_mut()["can_promote_members"] = json!(true);
    f.message(-1001, 10, 1, "/admin 42").await?;
    assert!(f.requests("promoteChatMember").is_empty());
    assert!(f.app.store.get("promote:10:-1001", 0)?.is_null());
    f.message(-1001, 20, 2, "/admin 42").await?;
    let private = f
        .requests("sendMessage")
        .into_iter()
        .find(|x| x["chat_id"] == 20)
        .unwrap();
    let delete = callback_for(&private, "▫️ Удалять сообщения");
    let fake = delete.rsplit_once(':').unwrap().0;
    f.click(20, 20, &format!("{fake}:yes")).await?;
    f.click(20, 20, &format!("{fake}:r5")).await?;
    f.click(-1001, 20, &delete).await?;
    f.click(10, 10, &delete).await?;
    assert!(f.requests("editMessageText").is_empty());
    f.click(20, 20, &delete).await?;
    let edited = f.requests("editMessageText").pop().unwrap();
    f.click(20, 20, &delete).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    f.click(20, 20, &callback_for(&edited, "Далее →")).await?;
    let review = f.requests("editMessageText").pop().unwrap();
    assert!(text(&review["text"]).contains("Удалять сообщения"));
    let yes = callback_for(&review, "✅ Подтвердить");
    assert!(f.requests("promoteChatMember").is_empty());
    f.click(20, 20, &yes).await?;
    f.click(20, 20, &yes).await?;
    let sent = f.requests("promoteChatMember");
    assert_eq!(sent.len(), 1);
    let params = &sent[0];
    assert_eq!(params["user_id"], 42);
    assert_eq!(params["chat_id"], -1001);
    for (flag, value) in params
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, v)| v.is_boolean())
    {
        assert_eq!(
            *value,
            matches!(flag.as_str(), "can_manage_chat" | "can_delete_messages"),
            "{flag}"
        );
    }
    assert!(f.app.store.roles(-1001, 42)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn demotion_needs_an_editable_admin_and_rechecks_owner_bot_and_target_on_confirmation()
-> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(20);
    owner.borrow_mut()["status"] = json!("creator");
    let bot = f.bot_admin();
    bot.borrow_mut()["can_promote_members"] = json!(true);
    let other = f.track_target(42);
    other.borrow_mut()["status"] = json!("administrator");
    assert!(f.message(-1001, 20, 1, "/unadmin 42").await.is_err());
    other.borrow_mut()["can_be_edited"] = json!(true);
    other.borrow_mut()["can_manage_chat"] = json!(true);
    other.borrow_mut()["can_restrict_members"] = json!(true);
    f.message(-1001, 20, 2, "/unadmin 42").await?;
    let card = f
        .requests("sendMessage")
        .into_iter()
        .find(|x| x["chat_id"] == 20)
        .unwrap();
    let yes = callback_for(&card, "Снять права");
    other.borrow_mut()["can_restrict_members"] = json!(false);
    f.click(20, 20, &yes).await?;
    other.borrow_mut()["can_restrict_members"] = json!(true);
    bot.borrow_mut()["can_promote_members"] = json!(false);
    f.click(20, 20, &yes).await?;
    bot.borrow_mut()["can_promote_members"] = json!(true);
    owner.borrow_mut()["status"] = json!("administrator");
    f.click(20, 20, &yes).await?;
    assert!(f.requests("promoteChatMember").is_empty());
    owner.borrow_mut()["status"] = json!("creator");
    f.click(20, 20, &yes).await?;
    let sent = f.requests("promoteChatMember");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["user_id"], 42);
    assert!(
        sent[0]
            .as_object()
            .unwrap()
            .values()
            .filter(|v| v.is_boolean())
            .all(|v| v == false)
    );
    Ok(())
}

#[tokio::test]
async fn the_log_channel_filters_event_classes_and_deduplicates_joins() -> Result<()> {
    let mut f = Fixture::new()?;
    f.log_channel();
    f.app
        .store
        .save(-1001, &json!({"logChat":-1009,"checkJoin":false}), 90)?;
    f.click(10, 10, "s:-1001:log").await?;
    let root = f.requests("editMessageText").pop().unwrap();
    let joins = callback_for(&root, "📥 Вступления ❌");
    let manual = callback_for(&root, "👮 Действия модераторов ✅");
    f.click(10, 10, &joins).await?;
    f.click(10, 10, &manual).await?;
    f.join(-1001, 42, 1).await?;
    f.message(-1001, 10, 2, "/warn 42 спам").await?;
    let logs = f
        .requests("sendMessage")
        .into_iter()
        .filter(|x| x["chat_id"] == -1009)
        .collect::<Vec<_>>();
    assert_eq!(logs.len(), 1);
    assert!(text(&logs[0]["text"]).contains("Вступление"));
    assert_eq!(logs[0]["disable_notification"], true);
    f.click(10, 10, "audit:-1001:-1009.settings.on").await?;
    f.click(10, 10, "t:-1001:welcomeOn").await?;
    assert!(
        f.requests("sendMessage")
            .iter()
            .any(|m| m["chat_id"] == -1009 && text(&m["text"]).contains("Приветствие"))
    );
    f.click(10, 10, "audit:-1001:-1009.ask").await?;
    let confirm = f.requests("editMessageText").pop().unwrap();
    assert_eq!(f.app.config(-1001)?["logChat"], -1009);
    f.click(10, 10, &callback_for(&confirm, "Отключить"))
        .await?;
    f.click(10, 10, &joins).await?;
    assert!(f.app.config(-1001)?["logChat"].is_null());
    assert!(f.app.config(-1001)?["logEvents"].is_null());
    Ok(())
}

#[tokio::test]
async fn evidence_needs_consent_and_the_channel_must_still_be_private_when_copying() -> Result<()> {
    let mut f = Fixture::new()?;
    let founder = f.track_target(20);
    founder.borrow_mut()["status"] = json!("creator");
    let public = Rc::new(Cell::new(false));
    let changed = public.clone();
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let mut out = base(method, body)?;
        if method == "getChat" && body["chat_id"] == -1009 {
            out["type"] = json!("channel");
            if changed.get() {
                out["username"] = json!("now_public");
            }
        }
        Ok(out)
    }));
    f.app
        .store
        .save(-1001, &json!({"logChat":-1009,"links":"delete"}), 90)?;
    let toggle = "audit:-1001:-1009.evidence.on";
    f.click(10, 10, toggle).await?;
    f.message(-1001, 42, 1, "https://example.org").await?;
    assert!(f.requests("copyMessage").is_empty());
    f.click(20, 20, toggle).await?;
    f.message(-1001, 42, 2, "https://example.org").await?;
    public.set(true);
    f.message(-1001, 42, 3, "https://example.org").await?;
    public.set(false);
    founder.borrow_mut()["status"] = json!("administrator");
    f.message(-1001, 42, 4, "https://example.org").await?;
    assert_eq!(
        f.requests("copyMessage"),
        [json!({"chat_id":-1009,"from_chat_id":-1001,"message_id":2,
       "disable_notification":true,"protect_content":true})]
    );
    assert_eq!(f.requests("deleteMessage").len(), 4);
    let calls = f.calls.borrow();
    let ix = |method: &str| {
        calls
            .iter()
            .position(|(m, b)| m == method && b["message_id"] == 2)
            .unwrap()
    };
    assert!(ix("copyMessage") < ix("deleteMessage"));
    Ok(())
}

#[tokio::test]
async fn charts_are_sent_to_the_requesting_topic_and_track_only_their_own_group() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        Ok(if method == "getChatMemberCount" {
            json!(103)
        } else {
            v
        })
    }));
    f.message(-1001, 10, 1, "/graphic 9").await?;
    assert!(text(&f.requests("sendMessage")[0]["text"]).contains("7, 14 или 30"));
    assert!(f.requests("getChatMemberCount").is_empty());
    f.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":10,"first_name":"T"},
        "message_id":2,"text":"/graphic 7","is_topic_message":true,"message_thread_id":76,"date":100}}),100).await?;
    let photos = f.requests("sendPhoto");
    if let Some(photo) = photos.last() {
        assert_eq!(photo["message_thread_id"], 76);
        assert!(text(&photo["caption"]).contains("103"));
        assert_eq!(photo["chat_id"], -1001);
    } else {
        assert!(
            text(&f.requests("sendMessage").last().unwrap()["text"])
                .contains("Вступления за 7 дней")
        );
    }
    assert_eq!(f.app.store.population(-1001, 100)?, [(0, 103)]);
    assert!(f.app.store.population(-1002, 100)?.is_empty());
    f.app.store.cleanup(87000)?;
    f.app.sample_groups(87000).await?;
    assert_eq!(f.app.store.population(-1001, 87000)?, [(0, 103), (1, 103)]);
    f.app.sample_groups(87100).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 2);
    f.app.update(&json!({"my_chat_member":{"chat":chat_info(-1001),"new_chat_member":{"status":"kicked"}}}),87100).await?;
    f.app.sample_groups(180000).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 2);
    Ok(())
}

#[tokio::test]
async fn unavailable_counts_are_retried_without_inventing_zeroes() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.put(
        "population:-1001",
        &json!({"group":-1001,"until":8888}),
        100,
    )?;
    f.app.sample_groups(100).await?;
    f.app.sample_groups(200).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 1);
    assert!(f.app.store.population(-1001, 200)?.is_empty());
    f.app.sample_groups(3700).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 2);
    f.app.sample_groups(8888).await?;
    assert!(f.app.store.due("population:", 9000)?.is_empty());
    Ok(())
}

impl Fixture {
    fn games(&mut self, group_size: i64) {
        let base = self.app.api.mock.take().unwrap();
        let roll = Cell::new(0);
        self.app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            match method {
                "sendDice" => {
                    roll.set(roll.get() + 1);
                    Ok(json!({"dice":{"value":roll.get(),"emoji":body["emoji"]}}))
                }
                "getChatMemberCount" => Ok(json!(group_size)),
                _ => Ok(v),
            }
        }));
    }
}

#[tokio::test]
async fn game_turns_belong_to_two_members_of_one_chat_and_cannot_be_replayed() -> Result<()> {
    let mut f = Fixture::new()?;
    f.games(2);
    f.message(-1001, 10, 1, "/game").await?;
    let choose = callback_for(&f.requests("sendMessage")[0], "🎯 Дартс");
    f.click(-1002, 10, &choose).await?;
    f.click(-1001, 42, &choose).await?;
    assert!(f.requests("editMessageText").is_empty());
    f.click(-1001, 10, &choose).await?;
    let join = callback_for(&f.requests("editMessageText")[0], "🙋 Принять вызов");
    f.click(-1001, 10, &join).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    f.app
        .store
        .put("captcha:-1001:42", &json!({"mode":"button"}), 999)?;
    f.click(-1001, 42, &join).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    f.app.store.remove("captcha:-1001:42")?;
    f.click(-1001, 42, &join).await?;
    f.click(-1001, 43, &join).await?;
    let first = callback_for(&f.requests("editMessageText")[1], "🎯 Мой ход");
    f.click(-1001, 42, &first).await?;
    assert!(f.requests("sendDice").is_empty());
    f.click(-1001, 10, &first).await?;
    f.click(-1001, 10, &first).await?;
    assert_eq!(f.requests("sendDice").len(), 1);
    let second = callback_for(&f.requests("editMessageText")[2], "🎯 Мой ход");
    f.click(-1001, 43, &second).await?;
    f.click(-1001, 42, &second).await?;
    f.click(-1001, 42, &second).await?;
    assert_eq!(f.requests("sendDice").len(), 2);
    let edits = f.requests("editMessageText");
    assert_eq!(edits.len(), 4);
    assert!(text(&edits[3]["text"]).contains("Победа за <a href=\"tg://user?id=42\""));
    assert!(edits[3]["reply_markup"].is_null());
    Ok(())
}

#[tokio::test]
async fn native_dice_sum_topic_and_bounds() -> Result<()> {
    let mut f = Fixture::new()?;
    f.games(501);
    f.message(-1001, 42, 1, "/dice 4").await?;
    f.message(-1001, 10, 2, "/dice 5").await?;
    f.message(-1001, 10, 3, "/lotteria").await?;
    assert!(text(&f.requests("sendMessage").last().unwrap()["text"]).contains("до 500"));
    assert!(f.requests("sendDice").is_empty());
    f.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":10,"first_name":"T"},
        "message_id":4,"text":"/dice 4","is_topic_message":true,"message_thread_id":76,"date":100}}),100).await?;
    let dice = f.requests("sendDice");
    assert_eq!(dice.len(), 4);
    assert!(
        dice.iter()
            .all(|d| d["emoji"] == "🎲" && d["message_thread_id"] == 76)
    );
    assert_eq!(
        f.requests("sendMessage").last().unwrap()["text"],
        "🎲 1 + 2 + 3 + 4 = 10"
    );
    f.message(-1001, 10, 5, "/slot").await?;
    assert_eq!(f.requests("sendDice").last().unwrap()["emoji"], "🎰");
    Ok(())
}

#[tokio::test]
async fn draw_cannot_pick_other_groups_departures_or_bots() -> Result<()> {
    let mut f = Fixture::new()?;
    f.games(500);
    for (group, id, bot, event) in [
        (-1001, 11, true, "join"),
        (-1001, 12, false, "leave"),
        (-1002, 13, false, "message"),
    ] {
        f.app.store.observe(
            group,
            &json!({"id":id,"first_name":"A","is_bot":bot}),
            90,
            event,
        )?;
    }
    f.message(-1001, 10, 1, "/жребий").await?;
    assert_eq!(f.app.store.draw_candidates(-1001)?, [10]);
    let messages = f.requests("sendMessage");
    let winner = messages.last().unwrap();
    assert!(text(&winner["text"]).contains("tg://user?id=10"));
    assert_eq!(winner["parse_mode"], "HTML");
    Ok(())
}

#[tokio::test]
async fn recurring_posts_filter_counts_respect_topics_and_replace_only_after_success() -> Result<()>
{
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    let attempts = Cell::new(0);
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method == "sendMessage" && body["text"] == "Тест" {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 2 {
                anyhow::bail!("временно недоступно");
            }
            return Ok(json!({"message_id":100+attempts.get()}));
        }
        Ok(v)
    }));
    let cfg = json!({"repeatText50":"Тест","repeatEnabled50":true,"repeatMode50":"messages","repeatInterval50":1,
        "repeatWindow50":"08:00–09:00","timezone":0,"repeatTopic50":72,"repeatSilent50":true,"repeatReplace50":true,"defaultTopic":23});
    f.app.store.save(-1001, &cfg, 1)?;
    f.app.schedule_repeats(-1001, &cfg, 1)?;
    f.app.repeat_message(-1001, &cfg, 60)?;
    assert_eq!(f.app.store.get("repeat:-1001:50", 0)?["count"], 0);
    let at = 8 * 3600;
    f.app.repeat_message(-1001, &cfg, at)?;
    f.app.sweep_repeats(at).await?;
    let post = &f.requests("sendMessage")[0];
    assert_eq!(post["disable_notification"], true);
    assert_eq!(post["message_thread_id"], 72);
    f.app.repeat_message(-1001, &cfg, at + 5)?;
    f.app.sweep_repeats(at + 5).await?;
    assert!(f.requests("deleteMessages").is_empty());
    f.app.sweep_repeats(at + 65).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":-1001,"message_ids":[101]})]
    );
    f.app.stop_repeats(-1001, at + 70)?;
    assert_eq!(f.app.config(-1001)?["repeatEnabled50"], false);
    assert!(f.app.store.get("repeat:-1001:50", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn calendar_controls_round_trip_in_private_settings() -> Result<()> {
    let f = Fixture::new()?;
    for n in 1..=50 {
        let key = if n == 1 {
            "repeatText".to_owned()
        } else {
            format!("repeatText{n}")
        };
        let mut cfg = f.app.store.config(-1001)?;
        cfg[key] = json!(format!("Текст №{n}"));
        cfg[format!("repeatEnabled{n}")] = json!(false);
        f.app.store.save(-1001, &cfg, 1)?;
    }
    let full = f.app.config(-1001)?;
    assert!(repeat::change(&full, "repeatAdd", None).is_err());
    let last = repeat::render(-1001, &full, "repeat_list_6").unwrap();
    assert_eq!(callback_for(&last, "❌ 50. Текст №50"), "s:-1001:repeat_50");
    f.click(10, 10, "s:-1001:repeat_calendar_50").await?;
    f.click(10, 10, "t:-1001:repeatDays50.weekend").await?;
    f.click(10, 10, "e:-1001:repeatWindow50").await?;
    f.message(10, 10, 1, "23:00-07:00").await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["repeatDays50"], 96);
    assert_eq!(cfg["repeatWindow50"], "23:00–07:00");
    assert!(cfg["repeatDays1"].is_null());
    f.click(10, 10, "t:-1001:repeatRemove50").await?;
    assert!(f.app.config(-1001)?["repeatDays50"].is_null());
    Ok(())
}

#[tokio::test]
async fn reply_chains_keep_private_delivery_and_cooldowns_per_participant() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(-1001,&json!({
        "replies":{"ссылка":"Напоминание"},
        "custom":{"faq":"Материалы группы {GROUP}"},
        "responseOptions":{"replies":{"ссылка":{"then":"faq","match":"word","private":true,"cooldown":60}}}
    }),90)?;
    f.message(-1001, 11, 1, "ссылками").await?;
    assert!(f.requests("sendMessage").is_empty());
    f.message(-1001, 11, 2, "А где ссылка?").await?;
    f.message(-1001, 11, 3, "Ещё ссылка?").await?;
    f.message(-1001, 12, 4, "Ссылка.").await?;
    let sent = f.requests("sendMessage");
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[1]["text"], "Материалы группы Test");
    assert_eq!(
        sent.iter().map(|s| num(&s["chat_id"])).collect::<Vec<_>>(),
        [11, 11, 12, 12]
    );
    let mut cfg = f.app.config(-1001)?;
    cfg["responseOptions"]["custom"]["faq"]["staff"] = json!(true);
    f.app.store.save(-1001, &cfg, 110)?;
    f.message(-1001, 13, 5, "Ссылка").await?;
    assert_eq!(f.requests("sendMessage").len(), 4);
    f.message(-1001, 10, 6, "Вот ссылка!").await?;
    assert_eq!(f.requests("sendMessage").len(), 6);
    Ok(())
}

#[tokio::test]
async fn keyword_editor_wires_an_existing_command_and_handles_media_captions() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/personal contact = Отправьте /staff")
        .await?;
    f.message(-1001, 10, 2, "/reply справка = Инструкция")
        .await?;
    let first = f.requests("sendMessage").pop().unwrap();
    f.click(10, 10, &callback_for(&first, "🔎 Точное совпадение"))
        .await?;
    let changed = f.requests("editMessageText").pop().unwrap();
    f.click(
        10,
        10,
        &callback_for(&changed, "🔗 Следующая команда · нет"),
    )
    .await?;
    f.message(10, 10, 3, "/contact").await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(
        cfg["responseOptions"]["replies"]["справка"]["then"],
        "contact"
    );
    let before = f.requests("sendMessage").len();
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":4,"from":{"id":17},
        "caption":"Тут нужна справка!","photo":[{"file_id":"f","file_unique_id":"p"}]}}),
            120,
        )
        .await?;
    let posted = f.requests("sendMessage");
    assert_eq!(posted.len(), before + 2);
    assert_eq!(posted[before]["text"], "Инструкция");
    assert_eq!(posted[before + 1]["text"], "Отправьте /staff");
    Ok(())
}

impl Fixture {
    fn memberships(&mut self) -> Rc<RefCell<Value>> {
        let states = Rc::new(RefCell::new(
            json!({"-5001":"left","-5002":"member","bot":"administrator"}),
        ));
        let copy = states.clone();
        let base = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            let target = match &body["chat_id"] {
                h if h == "@required" => -5001,
                n => num(n),
            };
            if !matches!(target, -5001 | -5002) {
                return Ok(v);
            }
            if method == "getChat" {
                let mut info = json!({"id":target,"title":"Закрытый <чат>","type":"channel","invite_link":"https://t.me/+must_not_leak"});
                if target == -5001 {
                    info["username"] = json!("required");
                }
                return Ok(info);
            }
            if method == "getChatMember" {
                let state = copy.borrow();
                let uid = num(&body["user_id"]);
                let status = match uid {
                    999 => &state["bot"],
                    10 => return Ok(v),
                    _ => &state[target.to_string()],
                };
                if status == "error" {
                    anyhow::bail!("проверка недоступна");
                }
                return Ok(json!({"status":status,"user":{"id":uid}}));
            }
            Ok(v)
        }));
        states
    }
}

#[tokio::test]
async fn membership_editor_verifies_both_admins_resolves_aliases_and_removes_last_requirement()
-> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.memberships();
    let page = panel::view(&chat_info(-1001), &f.app.config(-1001)?, "checks");
    assert_eq!(
        callback_for(&page, "📢 Обязательные подписки · 0"),
        "s:-1001:subscriptions"
    );
    f.click(10, 10, "e:-1001:subAdd").await?;
    f.message(10, 10, 1, "https://t.me/required").await?;
    assert_eq!(subscriptions::ids(&f.app.config(-1001)?), [-5001]);
    f.click(10, 10, "e:-1001:subAdd").await?;
    f.message(10, 10, 2, "-5002").await?;
    assert_eq!(subscriptions::ids(&f.app.config(-1001)?), [-5001, -5002]);
    for value in [
        "-1001",
        "10",
        "https://t.me/+private",
        "@required",
        "https://t.me/required/7",
    ] {
        assert!(f.app.add_subscription(-1001, 10, value).await.is_err());
    }
    let menu = subscriptions::render(-1001, &f.app.config(-1001)?, "subscriptions").unwrap();
    assert!(text(&menu["text"]).contains("&lt;чат&gt;"));
    assert!(!menu.to_string().contains("must_not_leak"));
    f.click(10, 10, "t:-1001:subscription.mute").await?;
    f.click(10, 10, "sub:-1001:self").await?;
    f.click(10, 10, "sub:-1001:any").await?;
    assert_eq!(f.app.config(-1001)?["subscriptionAny"], true);
    f.click(10, 10, "sub:-1001:remove.-5001").await?;
    assert_eq!(f.app.config(-1001)?["requiredChannel"], -5002);
    f.click(10, 10, "sub:-1001:remove.-5002").await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["subscription"], "off");
    assert_eq!(cfg["subscriptionSelf"], false);
    live.borrow_mut()["bot"] = json!("member");
    assert!(
        f.app
            .add_subscription(-1001, 10, "@required")
            .await
            .is_err()
    );
    live.borrow_mut()["bot"] = json!("administrator");
    assert!(
        f.app
            .add_subscription(-1001, 11, "@required")
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn subscription_recheck_matches_one_automute_and_never_undoes_moderator_actions() -> Result<()>
{
    let mut f = Fixture::new()?;
    f.track_target(42);
    let status = f.memberships();
    let config = json!({"subscription":"mute","subscriptionSelf":true,"requiredChannel":-5001,"requiredChats":[-5002]});
    f.app.store.save(-1001, &config, 90)?;
    f.message(-1001, 42, 1, "Тест").await?;
    let first = f.requests("sendMessage").pop().unwrap();
    let recheck = callback_for(&first, "✅ Проверить подписку");
    assert!(first.to_string().contains("https://t.me/required"));
    assert!(!first.to_string().contains("must_not_leak"));
    f.click(-1001, 42, &recheck).await?;
    f.click(-1001, 10, &recheck).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    status.borrow_mut()["-5001"] = json!("member");
    f.click(-1001, 42, &recheck).await?;
    f.click(-1001, 42, &recheck).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    assert!(f.app.store.get("sanction:-1001:42", 0)?.is_null());
    status.borrow_mut()["-5001"] = json!("left");
    f.message(-1001, 42, 2, "Тест 2").await?;
    let other = callback_for(
        &f.requests("sendMessage").pop().unwrap(),
        "✅ Проверить подписку",
    );
    f.message(-1001, 10, 3, "/mute 42 1ч флуд").await?;
    status.borrow_mut()["-5001"] = json!("member");
    f.click(-1001, 42, &other).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 4);
    assert_eq!(f.app.store.get("sanction:-1001:42", 0)?["moderator"], 10);
    Ok(())
}

#[tokio::test]
async fn membership_checks_handle_unknown_status_lost_rights_and_any_mode() -> Result<()> {
    let mut f = Fixture::new()?;
    let state = f.memberships();
    let mut cfg = json!({"subscription":"ban","requiredChannel":-5001,"requiredChats":[-5002],"subscriptionAny":true});
    f.app.store.save(-1001, &cfg, 90)?;
    f.message(-1001, 42, 1, "Есть одна подписка").await?;
    state.borrow_mut()["-5002"] = json!("error");
    f.message(-1001, 43, 2, "Статус неизвестен").await?;
    cfg["subscriptionAny"] = json!(false);
    state.borrow_mut()["bot"] = json!("member");
    f.app.store.save(-1001, &cfg, 90)?;
    f.message(-1001, 44, 3, "Нет прав в канале").await?;
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("deleteMessage").is_empty());
    state.borrow_mut()["bot"] = json!("administrator");
    state.borrow_mut()["-5002"] = json!("member");
    f.message(-1001, 45, 4, "Не подписан").await?;
    assert_eq!(f.requests("banChatMember")[0]["user_id"], 45);
    Ok(())
}

#[tokio::test]
async fn confirming_a_subscription_does_not_skip_the_join_captcha() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    let state = f.memberships();
    f.app.store.save(
        -1001,
        &json!({"subscription":"mute","subscriptionSelf":true,"requiredChannel":-5001,
        "captcha":true,"captchaMode":"button","checkJoin":true}),
        90,
    )?;
    f.join(-1001, 42, 1).await?;
    let recheck = callback_for(&f.requests("sendMessage")[0], "✅ Проверить подписку");
    assert!(f.app.store.get("captcha:-1001:42", 0)?.is_null());
    state.borrow_mut()["-5001"] = json!("member");
    f.click(-1001, 42, &recheck).await?;
    let challenge = f.app.store.get("captcha:-1001:42", 0)?;
    assert_eq!(challenge["mode"], "button");
    assert_eq!(f.requests("restrictChatMember").len(), 3);
    assert_eq!(
        f.requests("restrictChatMember")[2]["permissions"]["can_send_messages"],
        false
    );
    Ok(())
}

#[tokio::test]
async fn named_role_editor_rechecks_founder_and_stale_buttons() -> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(20);
    owner.borrow_mut()["status"] = json!("creator");
    f.click(10, 10, "e:-1001:roleset.new").await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    f.click(20, 20, "e:-1001:roleset.new").await?;
    owner.borrow_mut()["status"] = json!("administrator");
    owner.borrow_mut()["can_change_info"] = json!(true);
    assert!(f.message(20, 20, 1, "Редактор").await.is_err());
    assert!(crate::named_roles::names(&f.app.config(-1001)?).is_empty());
    owner.borrow_mut()["status"] = json!("creator");
    f.click(20, 20, "e:-1001:roleset.new").await?;
    f.message(20, 20, 2, "Редактор").await?;
    let card = f.requests("sendMessage").pop().unwrap();
    let grant = callback_for(&card, "Ограничить сообщения");
    let other = callback_for(&card, "Заблокировать");
    f.click(20, 20, &grant).await?;
    let updated = f.requests("editMessageText").pop().unwrap();
    assert!(text(&updated["text"]).contains("/mute"));
    let cfg = f.app.config(-1001)?;
    f.click(20, 20, &other).await?;
    assert_eq!(f.app.config(-1001)?, cfg);
    f.click(10, 10, &callback_for(&updated, "Заблокировать"))
        .await?;
    assert_eq!(f.app.config(-1001)?, cfg);
    f.message(-1001, 20, 10, "/role 42 Редактор").await?;
    assert_eq!(f.app.store.named_members(-1001, 100)?.len(), 1);
    f.click(20, 20, &callback_for(&updated, "🗑 Удалить"))
        .await?;
    let ask = f.requests("editMessageText").pop().unwrap();
    assert_eq!(f.app.store.named_members(-1001, 100)?.len(), 1);
    f.click(20, 20, &callback_for(&ask, "🗑 Удалить роль"))
        .await?;
    assert!(f.app.store.named_members(-1001, 100)?.is_empty());
    assert!(crate::named_roles::names(&f.app.config(-1001)?).is_empty());
    Ok(())
}

#[tokio::test]
async fn named_grants_allow_only_selected_commands_in_one_group_while_active() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(20).borrow_mut()["status"] = json!("creator");
    let mut cfg = json!({"namedRoles":{"009ccdaf881d":{"name":"Главный редактор","rights":{"mute":true,"admin":true,"settings":true,"role":true}}}});
    f.app.store.save(-1001, &cfg, 90)?;
    f.message(-1001, 10, 1, "/role 42 Главный редактор").await?;
    assert!(f.app.store.named_members(-1001, 100)?.is_empty());
    f.message(-1001, 20, 2, "/role 42 главный Редактор 2ч")
        .await?;
    assert_eq!(
        f.app.store.named_grants(-1001, 42, 100)?,
        json!({"009ccdaf881d":7300})
    );
    f.message(-1001, 42, 3, "/mute 24 1м").await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.message(-1001, 42, 4, "/ban 24").await?;
    f.message(-1001, 42, 5, "/unmute 24").await?;
    f.message(-1002, 42, 6, "/mute 24 1м").await?;
    f.message(-1001, 42, 7, "/role 24 moderator").await?;
    f.click(-1001, 42, "t:-1001:welcomeOn").await?;
    assert_eq!(f.app.config(-1001)?["welcomeOn"], false);
    assert_ne!(f.app.store.member(-1001, 24)?["role"], "moderator");
    assert!(f.requests("banChatMember").is_empty());
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    cfg["adminOnly"] = json!(["mute"]);
    f.app.store.save(-1001, &cfg, 99)?;
    f.message(-1001, 42, 8, "/mute 25 1м").await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    cfg["adminOnly"] = json!([]);
    f.app.store.save(-1001, &cfg, 100)?;
    f.message(-1001, 10, 9, "/role 42 user").await?;
    assert_eq!(f.app.store.named_members(-1001, 100)?.len(), 1);
    f.message(-1001, 20, 10, "/unrole 42 Главный редактор")
        .await?;
    assert!(f.app.store.named_members(-1001, 100)?.is_empty());
    f.message(-1001, 20, 11, "/role 42 Главный редактор 2ч")
        .await?;
    f.app.update(&json!({"message":{"chat":chat_info(-1001),"message_id":12,"from":{"id":42},"text":"/mute 31 1м"}}),7300).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    Ok(())
}

#[tokio::test]
async fn info_card_does_not_assign_a_role_if_the_definition_or_grant_has_changed() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(20).borrow_mut()["status"] = json!("creator");
    let mut cfg = json!({"namedRoles":{"009ccdaf881d":{"name":"Редактор","rights":{"mute":true}}}});
    f.app.store.save(-1001, &cfg, 90)?;
    for mid in 1..=4 {
        f.message(-1001, 20, mid, "/info 42").await?;
        let info = f.requests("sendMessage").pop().unwrap();
        f.click(-1001, 20, &callback_for(&info, "➰ Роли")).await?;
        let roles = f.requests("editMessageText").pop().unwrap();
        let label = if mid == 4 {
            "✅ Редактор"
        } else {
            "❌ Редактор"
        };
        let button = callback_for(&roles, label);
        match mid {
            1 => {
                cfg["namedRoles"]["009ccdaf881d"]["rights"]["ban"] = json!(true);
                f.app.store.save(-1001, &cfg, 100)?;
                f.click(-1001, 20, &button).await?;
                assert!(f.app.store.named_members(-1001, 100)?.is_empty());
            }
            2 => {
                f.message(-1001, 20, 90, "/role 42 Редактор 1ч").await?;
                f.click(-1001, 20, &button).await?;
                assert_eq!(
                    f.app.store.named_grants(-1001, 42, 100)?["009ccdaf881d"],
                    3700
                );
                f.message(-1001, 20, 91, "/unrole 42 Редактор").await?;
            }
            _ => {
                f.click(-1001, 20, &button).await?;
                assert_eq!(
                    f.app.store.named_members(-1001, 100)?.len(),
                    usize::from(mid == 3)
                );
            }
        }
    }
    Ok(())
}

impl Fixture {
    fn mock_invites(&mut self, fail_edit: bool) -> Rc<RefCell<Value>> {
        self.bot_admin();
        let admin = self.track_target(20);
        *admin.borrow_mut() =
            json!({"user":{"id":20},"status":"administrator","can_invite_users":true});
        let base = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let response = base(method, body)?;
            match method {
                "createChatInviteLink" => Ok(
                    json!({"creator":{"id":999},"invite_link":"https://t.me/+Demo-ABC",
                    "is_revoked":false,"is_primary":false,"member_limit":body["member_limit"],
                    "creates_join_request":body["creates_join_request"],"expire_date":body["expire_date"]}),
                ),
                "revokeChatInviteLink" => {
                    Ok(json!({"invite_link":body["invite_link"],"is_revoked":true}))
                }
                "editMessageText" if fail_edit => anyhow::bail!("Не удалось обновить карточку"),
                _ => Ok(response),
            }
        }));
        admin
    }
}

#[tokio::test]
async fn invite_editor_binds_the_creator_group_and_message_and_confirms_revoke() -> Result<()> {
    let mut f = Fixture::new()?;
    let admin = f.mock_invites(false);
    f.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":20},"message_id":1,"text":"/link 2ч 5","is_topic_message":true,"message_thread_id":77}}),100).await?;
    let preview = f.requests("sendMessage").pop().unwrap();
    assert_eq!(preview["message_thread_id"], 77);
    let issue = callback_for(&preview, "✅ Создать ссылку");
    assert!(f.requests("createChatInviteLink").is_empty());
    f.click(-1002, 20, &issue).await?;
    f.click(-1001, 10, &issue).await?;
    f.app.update(&json!({"callback_query":{"from":{"id":20},"id":"wrong","data":issue,"message":{"from":{"id":999},"message_id":89,"chat":chat_info(-1001)}}}),100).await?;
    admin.borrow_mut()["can_invite_users"] = json!(false);
    f.click(-1001, 20, &issue).await?;
    assert!(f.requests("createChatInviteLink").is_empty());
    admin.borrow_mut()["can_invite_users"] = json!(true);
    f.click(-1001, 20, &issue).await?;
    f.click(-1001, 20, &issue).await?;
    let created = f.requests("createChatInviteLink");
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["expire_date"], 7300);
    assert_eq!(created[0]["member_limit"], 5);
    assert_eq!(created[0]["creates_join_request"], false);
    assert!(f.requests("exportChatInviteLink").is_empty());
    let live = f.requests("editMessageText").pop().unwrap();
    assert_eq!(
        live["reply_markup"]["inline_keyboard"][0][0]["copy_text"]["text"],
        "https://t.me/+Demo-ABC"
    );
    let ask = callback_for(&live, "🚫 Отозвать ссылку");
    f.click(-1001, 20, &ask).await?;
    let confirm = callback_for(&f.requests("editMessageText").pop().unwrap(), "Отозвать");
    f.click(-1001, 10, &confirm).await?;
    assert!(f.requests("revokeChatInviteLink").is_empty());
    f.click(-1001, 20, &confirm).await?;
    f.click(-1001, 20, &confirm).await?;
    assert_eq!(
        f.requests("revokeChatInviteLink"),
        [json!({"chat_id":-1001,"invite_link":"https://t.me/+Demo-ABC"})]
    );
    assert!(f.app.store.get("invite:-1001:88", 100)?.is_null());
    Ok(())
}

#[tokio::test]
async fn invite_approval_removes_the_limit_and_invalidates_old_buttons_and_prompts() -> Result<()> {
    let mut f = Fixture::new()?;
    f.mock_invites(false);
    f.message(-1001, 20, 1, "/link").await?;
    let first = f.requests("sendMessage").pop().unwrap();
    f.click(-1001, 20, &callback_for(&first, "👥 Лимит участников"))
        .await?;
    let after = || f.requests("editMessageText").pop().unwrap();
    f.click(-1001, 20, &callback_for(&after(), "✏️ Указать число"))
        .await?;
    let input = |user: i64, id: i64, msg: &str| {
        json!({"message":{"chat":chat_info(-1001),"from":{"id":user},
        "message_id":12,"reply_to_message":{"message_id":id,"from":{"id":999}},"text":msg}})
    };
    f.app.update(&input(21, 88, "3"), 101).await?;
    f.app.update(&input(20, 89, "3"), 101).await?;
    f.app.update(&input(20, 88, "100000"), 101).await?;
    assert_eq!(f.app.store.get("invite:-1001:88", 101)?["limit"], 0);
    f.app.update(&input(20, 88, "12"), 102).await?;
    assert_eq!(f.app.store.get("invite:-1001:88", 102)?["limit"], 12);
    f.click(
        -1001,
        20,
        &callback_for(&after(), "📬 Вход по заявке · нет"),
    )
    .await?;
    f.click(-1001, 20, &callback_for(&after(), "⏱ Срок действия"))
        .await?;
    f.click(-1001, 20, &callback_for(&after(), "7 дней"))
        .await?;
    f.click(-1001, 20, &callback_for(&first, "✅ Создать ссылку"))
        .await?;
    assert!(f.requests("createChatInviteLink").is_empty());
    f.click(-1001, 20, &callback_for(&after(), "✅ Создать ссылку"))
        .await?;
    let created = f.requests("createChatInviteLink");
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["creates_join_request"], true);
    assert_eq!(created[0]["expire_date"], 604900);
    assert!(created[0].get("member_limit").is_none());
    assert!(f.app.store.get("invite:-1001:88", 604900)?.is_null());
    Ok(())
}

#[tokio::test]
async fn invite_is_revoked_when_publishing_fails_and_a_member_gets_only_the_configured_link()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.mock_invites(true);
    f.app
        .store
        .save(-1001, &json!({"link":"https://t.me/example"}), 99)?;
    f.message(-1001, 42, 1, "/link").await?;
    f.message(-1001, 43, 2, "/link").await?;
    assert_eq!(f.requests("sendMessage").len(), 1);
    assert_eq!(f.requests("sendMessage")[0]["text"], "https://t.me/example");
    f.message(-1001, 42, 3, "/link 2ч").await?;
    assert!(f.requests("createChatInviteLink").is_empty());
    f.message(-1001, 20, 4, "/link").await?;
    let create = callback_for(
        &f.requests("sendMessage").pop().unwrap(),
        "✅ Создать ссылку",
    );
    f.click(-1001, 20, &create).await?;
    f.click(-1001, 20, &create).await?;
    assert_eq!(f.requests("createChatInviteLink").len(), 1);
    assert_eq!(f.requests("revokeChatInviteLink").len(), 1);
    assert_eq!(f.app.config(-1001)?["link"], "https://t.me/example");
    Ok(())
}

#[tokio::test]
async fn group_help_opens_the_bots_own_private_command_reference() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 22, 1, "/help").await?;
    f.message(22, 22, 2, "/start help").await?;
    f.message(22, 22, 3, "/help").await?;
    let sent = f.requests("sendMessage");
    assert!(text(&sent[0]["text"]).contains("https://t.me/ExampleBot?start=help"));
    assert!(text(&sent[0]["text"]).contains("Справочник команд и примеры"));
    assert_eq!(sent[1], sent[2]);
    Ok(())
}

#[tokio::test]
async fn me_sends_only_personal_details_privately_and_commands_are_not_message_counts() -> Result<()>
{
    let f = Fixture::new()?;
    f.app.store.save(-1001,&json!({"rules":"Только для администраторов","bannedWords":["секретное слово"],"warnLimit":5}),80)?;
    f.message(-1001, 22, 10, "/help").await?;
    f.message(-1001, 22, 11, "Обычное сообщение").await?;
    f.app.update(&json!({"message":{"message_id":12,"from":{"id":22,"first_name":"Тест <&>","last_name":"Бот","username":"example"},
        "text":"/me","chat":{"id":-1001,"title":"Группа <вторая>","type":"supergroup"}}}),105).await?;
    let messages = f.requests("sendMessage");
    let body = text(&messages[1]["text"]);
    assert_eq!(messages[1]["chat_id"], 22);
    assert!(body.contains("Ваш профиль") && body.contains("ID чата  <code>-1001</code>"));
    assert!(
        body.contains("0/5")
            && body.contains("Группа &lt;вторая&gt;")
            && body.contains("Тест &lt;&amp;&gt; Бот")
    );
    assert!(body.contains("Сообщения  <b>1</b>") && body.contains("@example"));
    assert!(!body.contains("секретное слово") && !body.contains("Только для администраторов"));
    let notice = &messages[2];
    assert_eq!(notice["chat_id"], -1001);
    assert!(text(&notice["text"]).contains("https://t.me/ExampleBot"));
    assert!(!text(&notice["text"]).contains("0/5"));
    assert_eq!(f.app.store.member(-1001, 22)?["last"], 105);
    assert_eq!(f.app.store.member(-1001, 22)?["count"], 1);
    Ok(())
}

#[tokio::test]
async fn staff_groups_clickable_names_and_keeps_private_admins_hidden() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let result = base(method, body)?;
        Ok(if method == "getChatAdministrators" {
            json!([
                {"user":{"id":10,"first_name":"Владелец <чата>","username":"handle"},"status":"creator"},
                {"user":{"id":11,"first_name":"Не показывать"},"is_anonymous":true,"status":"administrator"},
                {"user":{"id":999,"is_bot":true,"first_name":"Бот"},"status":"administrator"}
            ])
        } else {
            result
        })
    }));
    f.app
        .store
        .observe(-1001, &json!({"id":33,"first_name":"Никита"}), 10, "seen")?;
    f.app.store.set_role(-1001, 33, "moderator")?;
    f.message(-1001, 42, 1, "/staff").await?;
    let first = f.requests("sendMessage").pop().unwrap();
    let staff = text(&first["text"]);
    assert!(staff.starts_with("<b>Команда чата</b>"));
    assert!(staff.contains("👑 Владелец") && staff.contains("Владелец &lt;чата&gt;</a>"));
    assert!(staff.contains("tg://user?id=33") && staff.contains("Никита"));
    assert!(!staff.contains("Не показывать") && !staff.contains("Бот"));
    f.app.store.save(
        -1001,
        &json!({"hideUsers":true,"accessStaff":"private"}),
        100,
    )?;
    f.message(-1001, 42, 2, "/staff").await?;
    let messages = f.requests("sendMessage");
    assert_eq!(messages[1]["chat_id"], 42);
    assert!(
        !messages[1].to_string().contains("Никита") && !messages[1].to_string().contains("user?id")
    );
    assert_eq!(messages[2]["chat_id"], -1001);
    Ok(())
}

#[tokio::test]
async fn unconfigured_rules_use_the_reference_heading_and_no_extra_markup() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/rules").await?;
    let rules = f.requests("sendMessage").pop().unwrap();
    assert_eq!(rules["text"], "Правила пока не опубликованы.");
    assert_eq!(rules["entities"][0]["type"], "bold");
    assert!(rules["reply_markup"].is_null());
    Ok(())
}

#[tokio::test]
async fn missing_target_is_private_and_keeps_the_typed_bot_handle() -> Result<()> {
    let f = Fixture::new()?;
    for (mid, cmd) in [
        "/info@ExampleBot",
        "/infopvt",
        "!варны",
        "/warn",
        "/mute@EXAMPLEBOT",
    ]
    .iter()
    .enumerate()
    {
        f.message(-1001, 10, mid as i64 + 1, cmd).await?;
        let messages = f.requests("sendMessage");
        let m = messages.last().unwrap();
        assert_eq!(
            m["ephemeral_message_parameters"]["receiver_user_id"], 10,
            "{cmd} {m}"
        );
        let body = app::text(&m["text"]);
        assert!(
            body.contains("<b>Кого выбрать?</b>")
                && body.contains(&format!("командой <code>{cmd}</code>")),
            "{body}"
        );
    }
    assert!(f.requests("restrictChatMember").is_empty());
    assert_eq!(f.app.store.member(-1001, 10)?["warns"], 0);
    Ok(())
}

#[tokio::test]
async fn reload_replaces_only_current_admins_and_preserves_local_cofounders() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let response = base(method, body)?;
        Ok(if method == "getChatAdministrators" {
            json!([{"status":"creator","user":{"id":11,"username":"founder","first_name":"Owner"}},
                   {"status":"administrator","user":{"id":10,"first_name":"Test"}},
                   {"status":"administrator","user":{"id":999,"is_bot":true,"first_name":"Bot"}}])
        } else {
            response
        })
    }));
    let db = &f.app.store;
    db.remember_group(-1001, 12)?;
    db.remember_group(-2002, 12)?;
    db.set_role(-1001, 13, "cofounder")?;
    f.message(-1001, 10, 1, "/reload@ExampleBot").await?;
    assert_eq!(db.management_groups(12, 10, 0)?, [-2002]);
    assert_eq!(db.management_groups(13, 10, 0)?, [-1001]);
    assert_eq!(db.management_groups(11, 10, 0)?, [-1001]);
    assert_eq!(db.by_username(-1001, "founder")?["id"], 11);
    assert!(db.management_groups(999, 10, 0)?.is_empty());
    assert_eq!(
        f.requests("sendMessage").last().unwrap()["text"],
        "✅ Список администраторов и расписание группы обновлены."
    );
    assert!(
        db.refresh_admins(
            -1001,
            &[
                json!({"status":"administrator","user":{"id":23}}),
                json!({})
            ],
            101
        )
        .is_err()
    );
    assert!(db.member(-1001, 23)?.is_null());
    assert_eq!(db.management_groups(11, 10, 0)?, [-1001]);
    Ok(())
}

#[tokio::test]
async fn private_trial_uses_the_real_quiz_but_cannot_moderate_or_resolve_an_application()
-> Result<()> {
    let f = Fixture::new()?;
    let cfg = json!({"captcha":true,"captchaMode":"quiz","captchaQuestion":"Три плюс один?","captchaAnswers":["4","314"],"captchaAction":"ban"});
    f.app.store.save(-1001, &cfg, 100)?;
    let ticket = json!({"nonce":"member-check","user":{"id":10},"expires":250});
    f.app.store.put("captcha:-1001:10", &ticket, 250)?;
    f.click(-1001, 10, "try:-1001:captcha").await?;
    let sample = f.requests("sendMessage").pop().unwrap();
    assert_eq!(sample["chat_id"], 10);
    assert!(text(&sample["text"]).contains("Три плюс один?"));
    let bad = callback_for(&sample, "314");
    let good = callback_for(&sample, "4");
    assert_ne!(bad, good);
    assert!(good.len() <= 64);
    f.click(-1001, 10, &good).await?;
    f.click(11, 11, &good).await?;
    f.click(10, 10, &format!("{good}:0")).await?;
    let check = f.app.store.get("trial:10", 100)?;
    assert_eq!(check["trial"], true);
    f.click(10, 10, &bad).await?;
    assert!(text(&f.requests("sendMessage").pop().unwrap()["text"]).contains("Бот заблокирует"));
    f.click(10, 10, &good).await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    f.click(10, 10, "try:-1001:captcha").await?;
    f.click(10, 10, &good).await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    let next = callback_for(&f.requests("sendMessage").pop().unwrap(), "4");
    f.click(10, 10, &next).await?;
    assert!(
        text(&f.requests("sendMessage").pop().unwrap()["text"]).contains("✅ Проверка пройдена")
    );
    assert_eq!(f.app.store.get("captcha:-1001:10", 100)?, ticket);
    assert!(f.app.store.get("trial:10", 100)?.is_null());
    for name in [
        "restrictChatMember",
        "banChatMember",
        "unbanChatMember",
        "approveChatJoinRequest",
        "declineChatJoinRequest",
        "answerChatJoinRequestQuery",
    ] {
        assert!(f.requests(name).is_empty(), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn guard_trial_shows_rules_then_image_with_a_shared_deadline() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        Ok(if method == "sendPhoto" {
            json!({"message_id":88,"chat":{"id":10}})
        } else {
            v
        })
    }));
    f.app.store.save(-1001,&json!({"guardRules":true,"rules":"Без рекламы.","guardCaptcha":true,"guardMode":"images","captchaTime":1800,"approval":"manual"}),100)?;
    f.click(10, 10, "try:-1001:guard").await?;
    let messages = f.requests("sendMessage");
    let rules = messages.last().unwrap();
    let state = f.app.store.get("trial:10", 100)?;
    if state["web"].is_object() {
        assert_eq!(state["web"]["rules"], "Без рекламы.");
        assert!(text(&state["web"]["image"]).starts_with("data:image/png;base64,"));
        return Ok(());
    }
    assert!(messages.iter().any(|m| m["text"] == "Без рекламы."));
    assert_eq!(state["mode"], "rules");
    assert_eq!(state["expires"], 340);
    let data = callback_for(rules, "Принимаю правила");
    f.app.update(&json!({"callback_query":{"from":{"id":10},"data":data,"id":"second","message":{"from":{"id":999},"chat":chat_info(10),"message_id":88}}}),125).await?;
    let s = f.app.store.get("trial:10", 125)?;
    assert_eq!(s["mode"], "images");
    assert_eq!(s["expires"], 340);
    assert_ne!(s["nonce"], state["nonce"]);
    assert_eq!(f.requests("sendPhoto").len(), 1);
    f.app.expire_trials(339).await?;
    assert_eq!(f.app.store.get("trial:10", 339)?, s);
    f.app.expire_trials(340).await?;
    f.app.expire_trials(341).await?;
    assert!(f.app.store.get("trial:10", 0)?.is_null());
    assert_eq!(
        f.requests("sendMessage")
            .iter()
            .filter(|m| text(&m["text"]).contains("Время пробной проверки"))
            .count(),
        1
    );
    assert!(f.requests("declineChatJoinRequest").is_empty());
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn presentation_rehearsal_only_consumes_a_reply_to_its_own_private_prompt() -> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .save(-1001, &json!({"captchaMode":"presentation"}), 100)?;
    f.click(10, 10, "try:-1001:captcha").await?;
    let mut m = json!({"chat":chat_info(10),"from":{"id":10},"reply_to_message":{"message_id":99,"from":{"id":999}},"text":"Меня зовут Андрей"});
    assert!(!f.app.trial_introduction(&m, 101).await?);
    m["reply_to_message"]["message_id"] = json!(88);
    m["text"] = json!("/mute");
    assert!(f.app.trial_introduction(&m, 102).await?);
    assert_eq!(f.app.store.get("trial:10", 102)?["mode"], "presentation");
    m["text"] = json!("Меня зовут Андрей");
    f.app.update(&json!({"message":m}), 103).await?;
    assert!(f.app.store.get("trial:10", 103)?.is_null());
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(f.requests("deleteMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn rich_message_checks_inside_blocks_do_not_treat_headings_as_commands() -> Result<()> {
    let f = Fixture::new()?;
    let now = Utc::now().timestamp();
    let post = |id, user, blocks| {
        json!({"message":{"chat":chat_info(-1001),"message_id":id,"date":now,
        "from":{"id":user},"rich_message":{"blocks":blocks}}})
    };
    f.app.store.save(-1001,&json!({"words":"warn","bannedWords":["казино"],"links":"delete","telegram":"mute","allowedLinks":["example.org"]}),now)?;
    f.app
        .update(
            &post(1, 10, json!([{"type":"heading","text":"/ban 42"}])),
            now,
        )
        .await?;
    assert!(f.requests("banChatMember").is_empty());
    let blocks = json!([{"type":"details","summary":"📰","blocks":[{"type":"paragraph","text":["ка",{"type":"italic","text":"зи"},"но"]}]}]);
    f.app.update(&post(2, 42, blocks), now).await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    let links = json!([{"type":"table","cells":[[{"text":{"type":"url","text":"Привет","url":"https://example.org/article"}}]]},
        {"type":"buttons","buttons":[[{"text":"Читать","url":"https://t.me/other"}]]}]);
    f.app.update(&post(3, 43, links), now).await?;
    assert_eq!(f.requests("restrictChatMember")[0]["user_id"], 43);
    f.app
        .store
        .save(-1001, &json!({"repeated":"delete","flood":"off"}), now)?;
    for (id, inline) in [
        (4, json!("Текст статьи")),
        (5, json!([{"type":"bold","text":"Текст"}," статьи"])),
    ] {
        f.app
            .update(
                &post(id, 44, json!([{"type":"paragraph","text":inline}])),
                now,
            )
            .await?;
    }
    assert_eq!(f.requests("deleteMessage").last().unwrap()["message_id"], 5);
    Ok(())
}

#[tokio::test]
async fn article_photos_share_a_revision_and_yield_to_other_jobs_between_files() -> Result<()> {
    let mut f = Fixture::new()?;
    let now = Utc::now().timestamp();
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    f.app.models = Some(tx);
    f.app.store.save(
        -1001,
        &json!({"porn":"warn","scanMedia":true,"pornThreshold":95,"flood":"off"}),
        now,
    )?;
    let pics = ["first", "first", "second", "third"]
        .map(|k| json!({"type":"photo","photo":[{"file_id":k,"file_unique_id":k}]}));
    f.app
        .update(
            &json!({"message":{"chat":chat_info(-1001),"message_id":515,"from":{"id":42},"date":now,
        "rich_message":{"blocks":[{"type":"collage","blocks":pics}]}}}),
            now,
        )
        .await?;
    for (id, score) in [("first", 0.12), ("second", 0.97), ("third", 0.99)] {
        f.app
            .store
            .put(&format!("score:v1:-1001:{id}"), &json!(score), now + 300)?;
    }
    for expected in [0, 1] {
        let local_models::Job::Media(scan) = rx.try_recv()? else {
            panic!("expected media")
        };
        scan.process(&f.app, std::path::Path::new("/no-such-service"))
            .await?;
        assert_eq!(f.requests("deleteMessage").len(), expected);
    }
    assert!(rx.try_recv().is_err());
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    assert!(f.requests("getFile").is_empty());
    Ok(())
}

#[tokio::test]
async fn rich_rules_preview_publication_and_replacement_use_the_current_template() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        Ok(if method == "sendRichMessage" {
            json!({"message_id":92})
        } else {
            v
        })
    }));
    f.click(10, 10, "e:-1001:rules").await?;
    let blocks = json!([{"type":"heading","size":1,"text":"Правила для {GROUP}"},
        {"type":"paragraph","text":["👋 ",{"type":"bold","text":"Здравствуйте, {MENTION}!"}]},
        {"type":"photo","photo":[{"file_id":"media123","file_unique_id":"hidden-id"}]}]);
    f.app.update(&json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":11,"rich_message":{"blocks":blocks}}}),100).await?;
    let cfg = f.app.config(-1001)?;
    assert!(
        cfg["formatting"]["rules"]["article"].is_object(),
        "{:?}",
        cfg["rules"]
    );
    assert!(!cfg.to_string().contains("hidden-id"));
    f.click(10, 10, "t:-1001:accessRules.all").await?;
    f.click(10, 10, "v:-1001:rules.all").await?;
    f.app.update(&json!({"message":{"chat":chat_info(-1001),"message_id":503,"text":"/rules","from":{"id":42,"first_name":"Вася <&>"},"is_topic_message":true,"message_thread_id":98}}),100).await?;
    let posts = f.requests("sendRichMessage");
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0]["chat_id"], 10);
    assert_eq!(posts[1]["message_thread_id"], 98);
    assert_eq!(
        posts[1]["rich_message"]["blocks"][0]["text"],
        "Правила для Test"
    );
    assert_eq!(
        posts[1]["rich_message"]["blocks"][1]["text"][1]["text"][1]["url"],
        "tg://user?id=42"
    );
    assert_eq!(
        posts[1]["rich_message"]["blocks"][2]["photo"]["media"],
        "media123"
    );
    assert!(posts[1].get("parse_mode").is_none());
    f.click(10, 10, "e:-1001:rules").await?;
    f.message(10, 10, 15, "Простые правила").await?;
    f.message(-1001, 42, 16, "/rules").await?;
    assert_eq!(f.requests("sendRichMessage").len(), 2);
    assert_eq!(
        f.requests("sendMessage").last().unwrap()["text"],
        "Простые правила"
    );
    Ok(())
}

#[tokio::test]
async fn articles_can_be_used_as_personal_replies_and_recurring_announcements() -> Result<()> {
    let f = Fixture::new()?;
    let post = json!({"message_id":98,"rich_message":{"blocks":[
        {"type":"heading","size":2,"text":"Встреча в {GROUP}"},
        {"type":"paragraph","text":"👋 {NAME}"}]}});
    let (scheduled, _) =
        panel::apply_input(json!({}), &json!({"op":"e","key":"repeatText"}), &post).unwrap();
    assert_eq!(
        scheduled["formatting"]["repeatText"]["article"]["blocks"][0]["type"],
        "heading"
    );
    f.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":10},"message_id":99,"reply_to_message":post,"text":"/personal meet"}}),100).await?;
    f.message(-1001, 42, 100, "/meet").await?;
    let sent = f.requests("sendRichMessage");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["rich_message"]["blocks"][1]["text"], "👋 Test");
    Ok(())
}

#[tokio::test]
async fn forwarding_rules_respect_private_editor_access_and_spam_exemptions() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "t:-1001:forward:channel.delete").await?;
    f.click(42, 42, "t:-1001:forward:channel.ban").await?;
    assert_eq!(
        f.app.store.config(-1001)?["forwardRules"]["channel"]["action"],
        "delete"
    );
    f.message(-1001, 10, 1, "/free 42").await?;
    let check = callback_for(
        f.requests("sendMessage").last().unwrap(),
        "📋 Слова и проверки",
    );
    f.click(-1001, 10, &check).await?;
    for user in [42, 43] {
        f.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":user},"date":100,
            "forward_origin":{"type":"channel","chat":{"id":-1002}},"message_id":user,"text":"новости"}}),100).await?;
    }
    let removed = f.requests("deleteMessage");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0]["message_id"], 43);
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn leaving_clears_all_local_privileges_and_never_clears_warnings_or_another_chat()
-> Result<()> {
    let f = Fixture::new()?;
    let db = &f.app.store;
    let user = json!({"id":42,"first_name":"Тест"});
    for group in [-1001, -1002] {
        db.save(group, &json!({"namedRoles":{"r1":{"name":"Редактор"}}}), 95)?;
        db.observe(group, &user, 96, "join")?;
        db.observe(group, &user, 97, "message")?;
        db.add_warning(group, 42, 10, 98, 0, "Нарушение")?;
        db.edit_roles(
            group,
            42,
            &["free".into(), "helper".into()],
            Some(("helper", 1000)),
        )?;
        db.remember_group(group, 42)?;
        db.set_named_grant(group, 42, "r1", Some(0))?;
    }
    for mid in [101, 102] {
        f.app
            .update(
                &json!({"message":{"message_id":mid,"date":mid,"from":user,
            "chat":chat_info(-1001),"left_chat_member":user}}),
                mid,
            )
            .await?;
    }
    assert!(db.roles(-1001, 42)?.is_empty());
    assert!(db.get("free:-1001:42", 103)?.is_null());
    assert_eq!(db.role_deadlines(-1001, 42)?, json!({}));
    assert_eq!(db.named_grants(-1001, 42, 103)?, json!({}));
    assert_eq!(db.management_groups(42, 10, 0)?, vec![-1002]);
    assert_eq!(db.roles(-1002, 42)?, ["free", "helper"]);
    assert_eq!(db.role_deadlines(-1002, 42)?, json!({"helper":1000}));
    assert_eq!(db.named_grants(-1002, 42, 103)?, json!({"r1":0}));
    assert!(db.get("free:-1002:42", 103)?.is_object());
    let return_event = |old: &str, new: &str| {
        json!({"chat_member":{"chat":chat_info(-1001),"from":user,
        "old_chat_member":{"status":old,"user":user},"new_chat_member":{"status":new,"user":user}}})
    };
    f.app.update(&return_event("left", "member"), 104).await?;
    db.set_role(-1001, 42, "cofounder")?;
    assert!(f.app.panel_chat(-1001, 42).await.is_ok());
    f.app.update(&return_event("member", "kicked"), 105).await?;
    f.app.update(&return_event("kicked", "member"), 106).await?;
    assert!(f.app.panel_chat(-1001, 42).await.is_err());
    assert!(db.roles(-1001, 42)?.is_empty());
    assert_eq!(db.member(-1001, 42)?["warns"], 1);
    assert_eq!(db.member(-1001, 42)?["count"], 1);
    assert_eq!(db.management_groups(42, 10, 0)?, vec![-1002]);
    Ok(())
}

#[tokio::test]
async fn telegram_staff_join_and_departure_bypass_newcomer_restrictions() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"captcha":true,"lockJoin":true,"lockLeave":true,"welcomeOn":true}),
        99,
    )?;
    for (id, role) in [(20, "creator"), (10, "administrator")] {
        let person = json!({"id":id,"first_name":"А"});
        for (old, new) in [("left", role), (role, "left")] {
            f.app
                .update(
                    &json!({"chat_member":{"chat":chat_info(-1001),"from":person,
                "old_chat_member":{"status":old,"user":person},
                "new_chat_member":{"status":new,"user":person}}}),
                    100,
                )
                .await?;
            assert_eq!(f.app.store.member(-1001, id)?["active"], new == role);
        }
    }
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("sendMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn personal_buttons_show_private_text_and_only_dismiss_the_original_bot_response()
-> Result<()> {
    let f = Fixture::new()?;
    let buttons = templates::response_buttons(
        "Новости - https://example.org | Что дальше? - popup:Привет, {NAME} - смотри /rules\nУбрать - del",
    )?;
    let cfg = json!({"custom":{"guide":"Инструкция"},"responseOptions":{"custom":{"guide":{"buttons":buttons}}}});
    f.app.store.save(-1001, &cfg, 100)?;
    f.message(-1001, 42, 1, "/guide").await?;
    let response = f.requests("sendMessage").pop().unwrap();
    assert_eq!(
        response["reply_markup"]["inline_keyboard"][0][0]["url"],
        "https://example.org"
    );
    let popup = callback_for(&response, "Что дальше?");
    let delete = callback_for(&response, "Убрать");
    assert!(popup.len() <= 64 && delete.len() <= 64);
    assert!(!response.to_string().contains("смотри"));
    let query = |id: i64, uid: i64, data: &str| {
        json!({"callback_query":{"id":"a","data":data,
        "from":{"id":uid,"first_name":"Саша"},"message":{"chat":chat_info(-1001),"message_id":id,"from":{"id":999}}}})
    };
    f.app.update(&query(88, 45, &popup), 101).await?;
    let answer = f.requests("answerCallbackQuery").pop().unwrap();
    assert_eq!(answer["show_alert"], true);
    assert_eq!(answer["text"], "Привет, Саша - смотри /rules");
    assert_eq!(f.requests("sendMessage").len(), 1);
    f.click(-1002, 42, &delete).await?;
    f.app.update(&query(89, 42, &delete), 101).await?;
    f.app
        .update(&query(88, 42, &popup.replace("popup:", "dismiss:")), 101)
        .await?;
    f.app.update(&query(88, 44, &delete), 101).await?;
    assert!(f.requests("deleteMessage").is_empty());
    f.app.update(&query(88, 42, &delete), 102).await?;
    f.app.update(&query(88, 42, &delete), 103).await?;
    assert_eq!(
        f.requests("deleteMessage"),
        vec![json!({"chat_id":-1001,"message_id":88})]
    );
    f.app.update(&query(88, 45, &popup), 104).await?;
    assert!(text(&f.requests("answerCallbackQuery").last().unwrap()["text"]).contains("устарела"));
    f.message(-1001, 42, 2, "/guide").await?;
    let again = f.requests("sendMessage").pop().unwrap();
    let next = callback_for(&again, "Убрать");
    assert_ne!(next, delete);
    f.click(-1001, 10, &next).await?;
    assert_eq!(f.requests("deleteMessage").len(), 2);
    Ok(())
}

#[test]
fn popup_and_delete_are_explicit_actions_only_for_personal_responses() -> Result<()> {
    let raw = format!("Полный текст - popup:{}", "я".repeat(200));
    assert!(templates::buttons(&raw).is_err());
    assert!(templates::buttons("Закрыть - del").is_err());
    assert!(templates::response_buttons("Пусто - popup:").is_err());
    assert!(templates::response_buttons(&(raw.clone() + "!")).is_err());
    assert!(templates::response_buttons("Запрет - callback_data:admin").is_err());
    let cfg = json!({"custom":{"faq":"FAQ"}});
    let key = tgmoderator::bindings::responses::path(&cfg, "custom", "faq").unwrap();
    let (edited, _) = personal::input(
        &cfg,
        &json!({"key":format!("{key}:buttons.0")}),
        &json!({"text":raw}),
    )
    .unwrap();
    assert_eq!(
        edited["responseOptions"]["custom"]["faq"]["buttons"][0][0]["action"]["popup"],
        "я".repeat(200)
    );
    Ok(())
}

#[test]
fn quote_filter_distinguishes_other_chats_forum_topics_and_plain_formatting() -> Result<()> {
    let f = Fixture::new()?;
    let (cfg, page) = settings::change(&f.app.config(-1001)?, "quote.warn", None).unwrap();
    assert_eq!(page, "action_quote");
    let matched = |cfg: &Value, mut msg: Value| {
        msg["chat"] = chat_info(-1001);
        let hit = tgmoderator::engine::evaluate(&json!({"config":cfg,"message":msg}));
        hit["rule"] == "quote"
    };
    let other = json!({"external_reply":{"chat":{"id":-1002}},"quote":{"text":"чужая цитата"}});
    let topic = json!({"external_reply":{"chat":{"id":-1001}}});
    let local = json!({"reply_to_message":{"message_id":1},"quote":{"text":"своя цитата"}});
    let format = json!({"caption":"цитата","caption_entities":[{"type":"expandable_blockquote","offset":0,"length":6}]});
    assert!(matched(&cfg, other));
    assert!(matched(
        &cfg,
        json!({"external_reply":{"origin":{"type":"hidden_user"}}})
    ));
    for msg in [&topic, &local, &format] {
        assert!(!matched(&cfg, msg.clone()));
    }
    let (with_local, back) = settings::change(&cfg, "quoteLocal", None).unwrap();
    assert_eq!(back, page);
    assert!(matched(&with_local, topic));
    assert!(matched(&with_local, local.clone()));
    assert!(!matched(&with_local, format.clone()));
    let (with_format, _) = settings::change(&cfg, "quoteFormatting", None).unwrap();
    assert!(!matched(&with_format, local.clone()));
    assert!(matched(&with_format, format.clone()));
    assert!(!matched(
        &with_format,
        json!({"reply_to_message":{"message_id":1}})
    ));
    f.app.store.save(-1001, &json!({"quote":"delete"}), 100)?;
    let legacy = f.app.config(-1001)?;
    assert!(matched(&legacy, format));
    assert!(matched(&legacy, local));
    Ok(())
}

impl Fixture {
    fn log_channel(&mut self) -> Rc<Cell<&'static str>> {
        let mode = Rc::new(Cell::new("private"));
        let current = mode.clone();
        let base = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let mut out = base(method, body)?;
            if body["chat_id"] == -1009 {
                match method {
                    "getChat" => {
                        out["type"] = json!("channel");
                        if current.get() == "public" {
                            out["active_usernames"] = json!(["open"]);
                        }
                    }
                    "getChatAdministrators" => {
                        return Ok(json!([{"status":"creator","user":{"id":10}}]));
                    }
                    "getChatMember" if body["user_id"] == 10 => {
                        out["status"] = json!(if current.get() == "transferred" {
                            "member"
                        } else {
                            "creator"
                        });
                    }
                    "getChatMember" if body["user_id"] == 999 => {
                        out["status"] = json!("administrator");
                        out["can_post_messages"] = json!(true);
                    }
                    "copyMessage" if current.get() == "failure" => anyhow::bail!("Недоступно"),
                    _ => {}
                }
            }
            Ok(out)
        }));
        mode
    }
}

#[tokio::test]
async fn failed_log_copy_never_deletes_the_source_or_publishes_to_a_new_owner() -> Result<()> {
    let mut f = Fixture::new()?;
    let mode = f.log_channel();
    f.click(10, 10, "e:-1001:logChat").await?;
    f.message(10, 10, 1, "-1009").await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["logLinkedBy"], 10);
    assert_eq!(cfg["logPublic"], false);
    assert!(cfg["logLink"].is_string());
    let event = |mid: i64, protected: bool| {
        json!({"message":{"chat":chat_info(-1001),"message_id":mid,
        "from":{"id":10},"text":"/logdel","reply_to_message":{"message_id":mid-1,
            "chat":chat_info(-1001),"from":{"id":42},"has_protected_content":protected}}})
    };
    for (i, state) in ["public", "transferred", "private"].iter().enumerate() {
        mode.set(state);
        f.app
            .update(&event(10 + i as i64, i == 2), 101 + i as i64)
            .await?;
    }
    assert!(f.requests("copyMessage").is_empty());
    assert!(f.requests("deleteMessage").is_empty());
    mode.set("failure");
    f.app.update(&event(20, false), 110).await?;
    assert_eq!(f.requests("copyMessage").len(), 1);
    assert!(f.requests("deleteMessage").is_empty());
    mode.set("private");
    f.app.update(&event(22, false), 111).await?;
    assert_eq!(f.requests("copyMessage").len(), 2);
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":-1001,"message_id":21})]
    );
    Ok(())
}

#[tokio::test]
async fn log_disconnect_requires_the_same_panel_actor_and_current_connection() -> Result<()> {
    let mut f = Fixture::new()?;
    let _mode = f.log_channel();
    let db = &f.app.store;
    db.save(
        -1001,
        &json!({"logChat":-1009,"logLink":"first","logLinkedBy":10}),
        90,
    )?;
    db.set_role(-1001, 20, "cofounder")?;
    let ask = "audit:-1001:-1009.ask";
    f.click(-1001, 10, ask).await?;
    let confirmation = f.requests("editMessageText").pop().unwrap();
    let action = callback_for(&confirmation, "Отключить");
    f.click(-1001, 20, &action).await?;
    f.click(10, 10, &action).await?;
    f.click(-1001, 10, "audit:-1001:-1009.remove").await?;
    assert_eq!(db.config(-1001)?["logChat"], -1009);
    f.click(-1001, 10, &callback_for(&confirmation, "Отмена"))
        .await?;
    f.click(-1001, 10, &action).await?;
    assert_eq!(db.config(-1001)?["logChat"], -1009);
    f.click(-1001, 10, ask).await?;
    let next = callback_for(&f.requests("editMessageText").pop().unwrap(), "Отключить");
    f.click(10, 10, "e:-1001:logChat").await?;
    f.message(10, 10, 1, "-1009").await?;
    f.click(-1001, 10, &next).await?;
    assert_eq!(db.config(-1001)?["logChat"], -1009);
    assert_ne!(db.config(-1001)?["logLink"], "first");
    Ok(())
}

#[tokio::test]
async fn shared_lists_apply_to_guard_queries_ordinary_requests_and_real_joins() -> Result<()> {
    use tgmoderator::storage::ListEntry;
    let f = Fixture::new()?;
    let deadline = chrono::Utc::now().timestamp() + 7200;
    let db = &f.app.store;
    let key = db.create_list(10, "Пример")?;
    db.edit_list_entries(
        &key,
        10,
        1,
        &[ListEntry {
            member: 42,
            expires: deadline,
            note: "спам".into(),
        }],
        false,
        95,
    )?;
    db.attach_list(-1001, 10, &key, None, 2, 95)?;
    for chat in [-1001, -1002] {
        db.save(chat, &json!({"approval":"auto","checkJoin":false}), 95)?;
    }
    let req = |g: i64, query: Value| {
        json!({"chat_join_request":{"chat":chat_info(g),"from":{"id":42},
        "user_chat_id":42,"query_id":query}})
    };
    f.app.update(&req(-1001, json!("first")), 100).await?;
    f.app.update(&req(-1002, json!("other")), 101).await?;
    f.app.update(&req(-1001, Value::Null), 102).await?;
    f.join(-1001, 42, 99).await?;
    f.app
        .update(&req(-1001, json!("later")), deadline + 1)
        .await?;
    let calls = f.requests("answerChatJoinRequestQuery");
    assert_eq!(calls[0]["result"], "decline");
    assert_eq!(calls[1]["result"], "approve");
    assert_eq!(calls[2]["result"], "approve");
    assert_eq!(f.requests("declineChatJoinRequest").len(), 1);
    assert_eq!(f.requests("banChatMember").len(), 1);
    assert_eq!(f.requests("banChatMember")[0]["user_id"], 42);
    assert_eq!(f.requests("banChatMember")[0]["until_date"], deadline);
    assert!(db.config(-1001)?["blacklist"].is_null());
    Ok(())
}

#[tokio::test]
async fn sharing_a_new_entry_during_a_guard_check_prevents_acceptance() -> Result<()> {
    use tgmoderator::storage::ListEntry;
    let f = Fixture::new()?;
    let db = &f.app.store;
    let key = db.create_list(10, "Новые заявки")?;
    db.attach_list(-1001, 10, &key, None, 1, 92)?;
    db.save(
        -1001,
        &json!({"approval":"auto","botGuard":true,"guardMode":"button","checkJoin":false}),
        92,
    )?;
    f.app.update(&json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42}}),100).await?;
    let prompt = f.requests("sendMessage").pop().unwrap();
    let data = text(&prompt["reply_markup"]["inline_keyboard"][0][0]["callback_data"]);
    assert!(data.starts_with("c:"), "{prompt}");
    db.edit_list_entries(
        &key,
        10,
        1,
        &[ListEntry {
            member: 42,
            expires: 0,
            note: "".into(),
        }],
        false,
        100,
    )?;
    f.click(42, 42, data).await?;
    assert_eq!(f.requests("declineChatJoinRequest").len(), 1);
    assert!(f.requests("approveChatJoinRequest").is_empty());
    assert!(db.get("verified:-1001:42", 102)?.is_null());
    Ok(())
}

#[tokio::test]
async fn owners_manage_entries_and_editors_only_in_private_chats_with_current_confirmations()
-> Result<()> {
    let f = Fixture::new()?;
    f.message(50, 50, 1, "/blacklist").await?;
    let root = f.requests("sendMessage").pop().unwrap();
    let create = callback_for(&root, "➕ Создать список");
    f.click(-1001, 50, &create).await?;
    assert!(f.app.store.get(&panel::pending(50, 50), 100)?.is_null());
    f.click(50, 50, &create).await?;
    f.message(50, 50, 2, "Антиспам <1>").await?;
    let card = f.requests("sendMessage").pop().unwrap();
    assert!(text(&card["text"]).contains("&lt;1&gt;"));
    let id = f.app.store.manageable_lists(50, 0, 100)?[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let add = callback_for(&card, "➕ Добавить");
    f.click(50, 50, &add).await?;
    f.message(50, 50, 3, "42 1ч перекрёстная реклама\n43")
        .await?;
    let confirmation = f.requests("sendMessage").pop().unwrap();
    let apply = callback_for(&confirmation, "✅ Подтвердить");
    f.click(51, 51, &apply).await?;
    assert!(f.app.store.list_entries(&id, 50, 0, 100)?.is_empty());
    f.click(50, 50, &apply).await?;
    f.click(50, 50, &apply).await?;
    let rows = f.app.store.list_entries(&id, 50, 0, 100)?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["expires"], 3700);
    assert_eq!(rows[0]["note"], "перекрёстная реклама");
    f.click(50, 50, &callback_for(&card, "👥 Редакторы"))
        .await?;
    let editors = f.requests("editMessageText").pop().unwrap();
    f.click(50, 50, &callback_for(&editors, "➕ Добавить редактора"))
        .await?;
    f.message(50, 50, 4, "51").await?;
    let confirm = f.requests("sendMessage").pop().unwrap();
    f.click(50, 50, &callback_for(&confirm, "✅ Подтвердить"))
        .await?;
    let list = f.requests("editMessageText").pop().unwrap();
    let remove = callback_for(&list, "➖ 51");
    f.click(51, 51, &add).await?;
    f.message(51, 51, 5, "44").await?;
    let old = f.requests("sendMessage").pop().unwrap();
    f.click(50, 50, &remove).await?;
    let check = f.requests("editMessageText").pop().unwrap();
    f.click(50, 50, &callback_for(&check, "✅ Подтвердить"))
        .await?;
    f.click(51, 51, &callback_for(&old, "✅ Подтвердить"))
        .await?;
    assert!(f.app.store.editable_list(&id, 51, 101).is_err());
    assert_eq!(f.app.store.list_entries(&id, 50, 0, 101)?.len(), 2);
    f.click(50, 50, &callback_for(&card, "🗑 Удалить список"))
        .await?;
    let check = f.requests("editMessageText").pop().unwrap();
    f.click(50, 50, &callback_for(&check, "❌ Отмена")).await?;
    f.click(50, 50, &callback_for(&check, "✅ Подтвердить"))
        .await?;
    assert!(f.app.store.editable_list(&id, 50, 101).is_ok());
    Ok(())
}

#[tokio::test]
async fn list_code_grants_a_single_group_link_only_after_fresh_telegram_authorization() -> Result<()>
{
    let mut f = Fixture::new()?;
    let bot = f.bot_admin();
    let db = &f.app.store;
    db.remember_group(-1001, 10)?;
    let id = db.create_list(55, "Внешний список")?;
    db.edit_list_entries(
        &id,
        55,
        1,
        &[tgmoderator::storage::ListEntry {
            member: 42,
            expires: 0,
            note: "не показывать".into(),
        }],
        false,
        90,
    )?;
    f.click(55, 55, &format!("bl:share.{id}")).await?;
    let photo = f.requests("sendPhoto").pop().unwrap();
    assert_eq!(photo["chat_id"], 55);
    assert!(!photo.to_string().contains("не показывать"));
    let code = text(&photo["reply_markup"]["inline_keyboard"][1][0]["copy_text"]["text"]);
    f.message(10, 10, 1, &format!("/start bl_{code}")).await?;
    let group_picker = f.requests("sendMessage").pop().unwrap();
    let target = callback_for(&group_picker, "Группа");
    assert!(target.len() <= 64);
    f.click(10, 10, &target).await?;
    let preview = f.requests("editMessageText").pop().unwrap();
    assert!(text(&preview["text"]).contains("<code>55</code>"));
    assert!(!preview.to_string().contains("не показывать"));
    let confirm = callback_for(&preview, "Подключить");
    f.click(-1001, 10, &confirm).await?;
    f.click(9, 9, &confirm).await?;
    f.admin.set(false);
    f.click(10, 10, &confirm).await?;
    assert!(!db.on_shared_list(-1001, 42, 110)?);
    f.admin.set(true);
    bot.borrow_mut()["can_restrict_members"] = json!(false);
    f.click(10, 10, &confirm).await?;
    assert!(!db.on_shared_list(-1001, 42, 110)?);
    bot.borrow_mut()["can_restrict_members"] = json!(true);
    f.click(55, 55, &format!("bl:revoke.{id}")).await?;
    f.click(10, 10, &confirm).await?;
    assert!(!db.on_shared_list(-1001, 42, 110)?);
    let code = db.list_share_code(&id, 55, 600)?.unwrap();
    f.click(10, 10, "blg:-1001:scan").await?;
    f.message(
        10,
        10,
        3,
        &format!("https://t.me/ExampleBot?start=bl_{code}"),
    )
    .await?;
    let prompt = f.requests("sendMessage").pop().unwrap();
    let accept = callback_for(&prompt, "Подключить");
    f.click(10, 10, &accept).await?;
    let connected = f.requests("editMessageText").pop().unwrap();
    assert!(db.on_shared_list(-1001, 42, 110)?);
    assert!(!db.on_shared_list(-1002, 42, 110)?);
    assert!(db.list_entries(&id, 10, 0, 110).is_err());
    let ask = callback_for(&connected, "➖ 📛 Внешний список · 1");
    f.click(10, 10, &ask).await?;
    let unbind = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&unbind, "Отключить")).await?;
    f.click(10, 10, &accept).await?;
    assert!(!db.on_shared_list(-1001, 42, 111)?);
    assert_eq!(db.editable_list(&id, 55, 111)?["count"], 1);
    Ok(())
}

#[tokio::test]
async fn both_telegram_upgrade_events_share_one_migration_and_one_schedule() -> Result<()> {
    for old_first in [true, false] {
        let f = Fixture::new()?;
        let (old, new) = (-23, -1000000000023i64);
        let cfg = json!({"rules":"Правила","repeatText":"Расписание","repeatEnabled1":true,
            "repeatMode1":"messages","repeatInterval1":2,"deleteService":true});
        let db = &f.app.store;
        db.save(old, &cfg, 90)?;
        db.observe(old, &json!({"id":42}), 90, "message")?;
        f.app.schedule_repeats(old, &cfg, 90)?;
        f.app.repeat_message(old, &cfg, 91)?;
        let from =
            json!({"message":{"chat":chat_info(new),"message_id":51,"migrate_from_chat_id":old}});
        let to = json!({"message":{"chat":{"type":"group","id":old},"message_id":50,"migrate_to_chat_id":new}});
        let pair = if old_first {
            [&to, &from]
        } else {
            [&from, &to]
        };
        for u in pair.into_iter().cycle().take(4) {
            f.app.update(u, 100).await?;
        }
        assert_eq!(db.config(new)?["rules"], "Правила");
        assert_eq!(db.member(new, 42)?["count"], 1);
        assert!(db.get("repeat:-23:1", 0)?.is_null());
        assert_eq!(db.get(&format!("repeat:{new}:1"), 0)?["count"], 1);
        f.click(10, 10, "t:-23:welcomeOn").await?;
        f.message(old, 10, 53, "/ban 42").await?;
        assert!(db.config(old)?.as_object().unwrap().is_empty());
        assert!(f.requests("banChatMember").is_empty());
        assert!(f.requests("deleteMessage").is_empty());
        f.app.repeat_message(new, &f.app.config(new)?, 110)?;
        f.app.sweep_repeats(111).await?;
        let sent = f.requests("sendMessage");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["chat_id"], new);
        assert_eq!(sent[0]["text"], "Расписание");
    }
    Ok(())
}

#[tokio::test]
async fn text_replies_and_forwarded_messages_cannot_migrate_group_settings() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(-7, &json!({"rules":"Защищено"}), 90)?;
    for item in [
        json!({"text":"migrate_from_chat_id","migrate_from_chat_id":-7}),
        json!({"reply_to_message":{"migrate_from_chat_id":-7}}),
        json!({"forward_origin":{"type":"user"},"migrate_from_chat_id":-7}),
        json!({"migrate_to_chat_id":-7}),
        json!({"migrate_from_chat_id":-7,"migrate_to_chat_id":-8}),
    ] {
        let mut m = item;
        m["chat"] = chat_info(-1001);
        m["message_id"] = json!(20);
        m["from"] = json!({"id":42});
        f.app.update(&json!({"message":m}), 100).await?;
    }
    f.app.update(&json!({"edited_message":{"chat":chat_info(-1001),"message_id":1,"migrate_from_chat_id":-7}}),101).await?;
    assert_eq!(f.app.store.config(-7)?["rules"], "Защищено");
    assert!(f.app.store.upgraded_to(-7)?.is_none());
    Ok(())
}

#[tokio::test]
async fn graceful_shutdown_commits_the_in_flight_update_and_leaves_the_rest_for_restart()
-> Result<()> {
    let mut f = Fixture::new()?;
    let (signal, stop) = Stop::channel();
    let make = |id: i64| {
        json!({"update_id":id,"message":{"chat":chat_info(-1001),"from":{"id":10},
        "message_id":id,"text":"/warn 42 проверка","date":Utc::now().timestamp()}})
    };
    let updates = vec![make(105), make(106)];
    let batch = json!(updates);
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method == "getUpdates" {
            return Ok(batch.clone());
        }
        if method == "sendMessage" {
            let _ = signal.send(true);
        }
        Ok(v)
    }));
    time::timeout(Duration::from_secs(2), f.app.poll(&stop)).await??;
    assert_eq!(f.requests("getUpdates").len(), 1);
    let offset = num(&f.app.store.get("offset:999", 0)?);
    assert_eq!(offset, 106);
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    let (_live, running) = Stop::channel();
    let next = f
        .app
        .dispatch_batch(&updates, "offset:999", offset, &running)
        .await?;
    assert_eq!(next, 107);
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 2);
    assert_eq!(f.requests("sendMessage").len(), 2);
    Ok(())
}

#[tokio::test]
async fn shutdown_wakes_idle_workers_and_ends_the_model_queue_without_dropping_the_sender()
-> Result<()> {
    let f = Fixture::new()?;
    let (signal, stop) = Stop::channel();
    signal.send(true)?;
    let (tx, rx) = tokio::sync::mpsc::channel(10);
    let (done, drain) = tokio::sync::oneshot::channel();
    done.send(()).unwrap();
    time::timeout(Duration::from_secs(2), async {
        tokio::try_join!(
            f.app.poll(&stop),
            f.app.maintenance(&stop),
            f.app.multi_loop(&stop),
            local_models::run(&f.app, Some("unused.sock".into()), rx, drain)
        )?;
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    assert!(tx.is_closed());
    assert!(f.requests("getUpdates").is_empty());
    Ok(())
}

#[test]
fn telegram_rejections_keep_only_the_retry_delay_and_method() {
    for (code, raw, expected) in [(429, 17, Some(17)), (429, -9, Some(60)), (400, 55, None)] {
        let err = Api::decode(
            "sendMessage",
            json!({
                "ok":false, "error_code":code, "parameters":{"retry_after":raw},
                "description":"Bot API returned private text https://example.org/private"
            }),
        )
        .unwrap_err()
        .context("message");
        assert_eq!(api::retry_after(&err), expected);
        assert!(api::rejected(&err, "sendMessage", code));
        assert!(!api::rejected(&err, "sendPhoto", code));
        assert!(!format!("{err:?}").contains("private"));
    }
    let fake = anyhow::anyhow!("timeout (sendMessage, 400)");
    assert!(!api::rejected(&fake, "sendMessage", 400));
    assert!(api::retry_after(&fake).is_none());
}

#[tokio::test]
async fn multisend_waits_on_an_explicit_rate_limit_then_checks_access_again() -> Result<()> {
    for (method, revoke) in [
        ("copyMessage", false),
        ("getChat", false),
        ("copyMessage", true),
    ] {
        let mut f = Fixture::new()?;
        f.publication_groups(&[-1001])?;
        let key = "multisend-job:10";
        let job = json!({"actor":10,"source":77,"panel":88,"stage":"run","deadline":600,"nonce":"example",
            "results":[],"selected":[{"id":-1001,"title":"первая"}]});
        f.app.store.put(key, &job, 100)?;
        let base = f.app.api.mock.take().unwrap();
        let initial = Cell::new(true);
        f.app.api.mock = Some(Box::new(move |name, body| {
            let v = base(name, body)?;
            if method == name && initial.replace(false) {
                return Api::decode(
                    name,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":75}}),
                );
            }
            Ok(v)
        }));
        f.app.post_step(100).await?;
        assert_eq!(f.app.store.get(key, 0)?, job);
        f.app.post_step(174).await?;
        assert_eq!(f.requests(method).len(), 1);
        if revoke {
            f.admin.set(false);
        }
        f.app.post_step(175).await?;
        assert!(f.app.store.get(key, 0)?.is_null());
        assert_eq!(
            f.requests("copyMessage").len(),
            usize::from(method == "copyMessage") + usize::from(!revoke)
        );
        assert_eq!(
            text(&f.requests("editMessageText").last().unwrap()["text"]).contains("нет доступа"),
            revoke
        );
    }
    Ok(())
}

fn private_poll() -> Value {
    json!({"message_id":302,"from":{"id":10},"chat":chat_info(10),"date":100,
         "poll":{"id":"abc","question":"Суббота < воскресенье & пятница?","type":"regular",
                 "options":[{"text":"Да"},{"text":"Нет"}],"is_anonymous":true,"is_closed":false,
                 "total_voter_count":8,"explanation":"not part of the saved state"}})
}

#[tokio::test]
async fn recurring_poll_preserves_the_vote_and_never_retries_a_deleted_source() -> Result<()> {
    let mut f = Fixture::new()?;
    f.click(10, 10, "t:-1001:repeatAdd").await?;
    let key = callback_for(f.requests("editMessageText").last().unwrap(), "📊 Опрос");
    f.click(-1001, 10, &key).await?;
    let prompt = f.requests("sendMessage").pop().unwrap();
    assert_eq!(prompt["chat_id"], 10);
    assert!(text(&prompt["text"]).contains("Группа"));
    let original = private_poll();
    f.app.update(&json!({"message":original}), 100).await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["repeatEnabled1"], false);
    assert_eq!(cfg["repeatPoll1"]["owner"], 10);
    assert_eq!(cfg["repeatPoll1"]["message"], 302);
    assert!(cfg["repeatPoll1"]["options"].is_null());
    assert!(cfg["repeatPoll1"]["explanation"].is_null());
    let card = f.requests("sendMessage").pop().unwrap();
    assert!(text(&card["text"]).contains("&lt; воскресенье &amp;"));
    assert!(!card.to_string().contains("edit_repeatText"));
    assert!(f.app.store.get("repeat:-1001:1", 0)?.is_null());
    let base = f.app.api.mock.take().unwrap();
    let count = Cell::new(0);
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method != "forwardMessage" {
            return Ok(v);
        }
        count.set(count.get() + 1);
        match count.get() {
            3 => Api::decode(
                method,
                json!({"ok":false,"error_code":429,"parameters":{"retry_after":90}}),
            ),
            5 => Api::decode(
                method,
                json!({"ok":false,"error_code":400,"description":"Bad Request: message to forward not found"}),
            ),
            i => Ok(json!({"message_id":900+i,"poll":{"id":"abc","is_closed":false}})),
        }
    }));
    f.click(-1001, 10, "v:-1001:repeatText.all").await?;
    assert_eq!(f.requests("forwardMessage")[0]["chat_id"], 10);
    f.click(10, 10, "t:-1001:repeatMode1.minutes").await?;
    f.click(10, 10, "e:-1001:repeatInterval1").await?;
    f.message(10, 10, 303, "1").await?;
    f.click(10, 10, "t:-1001:repeatSilent1").await?;
    f.click(10, 10, "t:-1001:repeatReplace1").await?;
    f.click(10, 10, "e:-1001:repeatTopic1").await?;
    f.message(10, 10, 304, "17").await?;
    f.click(10, 10, "t:-1001:repeatEnabled1").await?;
    f.app.sweep_repeats(159).await?;
    assert_eq!(f.requests("forwardMessage").len(), 1);
    f.app.sweep_repeats(160).await?;
    f.app.sweep_repeats(220).await?;
    f.app.sweep_repeats(309).await?;
    assert_eq!(f.requests("forwardMessage").len(), 3);
    assert!(f.requests("deleteMessages").is_empty());
    f.app.sweep_repeats(310).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":-1001,"message_ids":[902]})]
    );
    f.app.sweep_repeats(370).await?;
    f.app.sweep_repeats(5000).await?;
    let all = f.requests("forwardMessage");
    assert_eq!(all.len(), 5);
    for post in &all[1..] {
        assert_eq!(
            *post,
            json!({"chat_id":-1001,"from_chat_id":10,"message_id":302,"message_thread_id":17,"disable_notification":true})
        );
    }
    assert!(f.requests("sendPoll").is_empty());
    assert!(f.requests("copyMessage").is_empty());
    let stopped = f.app.config(-1001)?;
    assert_eq!(stopped["repeatPoll1"]["pause"], "source");
    assert_eq!(stopped["repeatEnabled1"], false);
    assert!(f.app.store.get("repeat:-1001:1", 0)?.is_null());
    assert!(repeat::poll::may_enable(&stopped, "repeatEnabled1", 10, 5010).is_err());
    assert!(
        text(&panel::view(&chat_info(-1001), &stopped, "repeat_1")["text"]).contains("удалено")
    );
    Ok(())
}

#[tokio::test]
async fn private_polls_have_a_bound_author_and_settings_revision() -> Result<()> {
    let f = Fixture::new()?;
    let draft = json!({"repeatEnabled50":false, "repeatInterval50":1});
    let state = json!({"key":"repeatText50","op":"poll","chat":-1001});
    let original = private_poll();
    for patch in [
        json!({"has_protected_content":true}),
        json!({"chat":chat_info(-1001)}),
        json!({"from":{"id":42}}),
        json!({"message_id":0}),
        json!({"poll":{"id":"1","question":"?","is_anonymous":false}}),
        json!({"poll":{"id":"1","question":"?","is_anonymous":true,"is_closed":true}}),
        json!({"poll":{"id":"1","question":"?","is_anonymous":true,"close_date":99}}),
    ] {
        let mut msg = original.clone();
        msg.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(repeat::poll::install(draft.clone(), &state, &msg, 100).is_err());
    }
    let (mut cfg, _) = repeat::poll::install(draft.clone(), &state, &original, 100).unwrap();
    assert!(repeat::poll::install(cfg.clone(), &state, &original, 100).is_err());
    assert!(repeat::poll::may_enable(&cfg, "repeatEnabled50", 42, 100).is_err());
    assert!(f.app.preview_poll(&cfg, "repeatText50", 42).await.is_err());
    assert!(
        panel::apply_input(
            cfg.clone(),
            &json!({"key":"repeatText50","op":"e"}),
            &json!({"text":"Старый ввод"})
        )
        .is_err()
    );
    assert!(
        repeat::poll::install(json!({"repeatText50":"Запись"}), &state, &original, 100).is_err()
    );
    cfg["repeatEnabled50"] = json!(true);
    f.app.store.save(-1001, &cfg, 100)?;
    f.app.schedule_repeats(-1001, &cfg, 100)?;
    f.admin.set(false);
    f.app.sweep_repeats(160).await?;
    let stopped = f.app.config(-1001)?;
    assert_eq!(stopped["repeatEnabled50"], false);
    assert_eq!(stopped["repeatPoll50"]["pause"], "access");
    assert!(f.requests("forwardMessage").is_empty());
    let (cleared, _) = repeat::change(&stopped, "repeatRemove50", None).unwrap();
    assert!(cleared["repeatPoll50"].is_null());
    Ok(())
}

#[tokio::test]
async fn late_queries_cannot_approve_or_replace_the_current_challenge() -> Result<()> {
    let f = Fixture::new()?;
    let request = |date: i64, query: &str| json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42000,"query_id":query,"date":date}});
    f.app
        .store
        .save(-1001, &json!({"approval":"auto","avatar":"ban"}), 100)?;
    f.app.update(&request(92, "last-seconds"), 100).await?;
    assert_eq!(
        f.requests("answerChatJoinRequestQuery"),
        [json!({"chat_join_request_query_id":"last-seconds","result":"queue"})]
    );
    assert!(f.requests("getUserProfilePhotos").is_empty());
    f.app.store.save(
        -1001,
        &json!({"botGuard":true,"guardCaptcha":true,"guardMode":"math"}),
        100,
    )?;
    f.app.update(&request(98, "active"), 100).await?;
    let state = f.app.store.get("captcha:-1001:42", 100)?;
    assert_eq!(state["mode"], "math");
    assert_eq!(state["target"], 42000);
    f.app.update(&request(97, "arrived-later"), 101).await?;
    f.app.update(&request(98, "active"), 102).await?;
    assert_eq!(f.app.store.get("captcha:-1001:42", 102)?, state);
    assert!(f.requests("deleteMessage").is_empty());
    f.app.update(&request(100, "expired"), 115).await?;
    assert!(f.app.store.get("captcha:-1001:42", 116)?.is_null());
    assert_eq!(f.requests("answerChatJoinRequestQuery").len(), 2);
    assert_eq!(f.requests("sendMessage").len(), 1);
    assert_eq!(f.requests("deleteMessage").len(), 1);
    use tgmoderator::storage::AdmissionEvent::*;
    let stats = f.app.store.admission_stats(-1001, 116, 7)?;
    assert_eq!(stats.count(Native), 3);
    assert_eq!(stats.count(Private), 1);
    assert_eq!(stats.count(Late), 1);
    assert_eq!(stats.count(Queued), 2);
    assert!(f.requests("approveChatJoinRequest").is_empty());
    assert!(f.requests("declineChatJoinRequest").is_empty());
    Ok(())
}

#[tokio::test]
async fn a_delayed_classic_request_only_uses_the_remaining_private_chat_lifetime() -> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .save(-1001, &json!({"approval":"captcha","captchaTime":240}), 100)?;
    let request = |id, date| json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":id},"user_chat_id":42000,"date":date}});
    f.app.update(&request(42, 120), 370).await?;
    let state = f.app.store.get("captcha:-1001:42", 370)?;
    assert_eq!(state["expires"], 415);
    f.app.update(&request(43, 70), 370).await?;
    assert!(f.app.store.get("captcha:-1001:43", 0)?.is_null());
    assert_eq!(f.requests("sendMessage").len(), 1);
    assert!(f.requests("approveChatJoinRequest").is_empty());
    assert!(f.requests("declineChatJoinRequest").is_empty());
    Ok(())
}

#[tokio::test]
async fn opt_in_request_welcome_never_approves_a_manual_applicant_or_repeats_at_join() -> Result<()>
{
    for approval in ["manual", "off", "auto", "decline"] {
        let f = Fixture::new()?;
        f.app.store.save(-1001,&json!({"approval":approval,"welcomeOn":true,"welcome":"Привет, {NAME}!","defaultTopic":111,"welcomeTopic":112,"attachments":{"welcome":{"type":"photo","file_id":"id"}}}),100)?;
        f.click(10, 10, "s:-1001:approval_welcome").await?;
        let page = f.requests("editMessageText").pop().unwrap();
        assert!(text(&page["text"]).contains("до проверки"));
        f.click(10, 10, "t:-1001:approvalWelcome.immediate").await?;
        let req = json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42,"first_name":"Иван"},"user_chat_id":42000,"date":98}});
        f.app.update(&req, 100).await?;
        if approval == "decline" {
            assert!(f.requests("sendPhoto").is_empty());
            assert_eq!(f.requests("declineChatJoinRequest").len(), 1);
            continue;
        }
        if approval != "auto" {
            f.app.update(&req, 101).await?;
        }
        assert_eq!(
            f.requests("approveChatJoinRequest").len(),
            usize::from(approval == "auto")
        );
        assert!(f.requests("declineChatJoinRequest").is_empty());
        f.join(-1001, 42, 120).await?;
        let photos = f.requests("sendPhoto");
        assert_eq!(photos.len(), 1);
        assert_eq!(photos[0]["chat_id"], 42000);
        assert_eq!(photos[0]["caption"], "Привет, Иван!");
        assert!(photos[0]["message_thread_id"].is_null());
    }
    Ok(())
}

#[tokio::test]
async fn approval_can_greet_after_the_challenge_and_falls_back_on_private_delivery_failure()
-> Result<()> {
    for fail in [true, false] {
        let mut f = Fixture::new()?;
        let base = f.app.api.mock.take().unwrap();
        f.app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            if fail
                && method == "sendMessage"
                && body["chat_id"] == 42000
                && body["text"] == "Добро пожаловать!"
            {
                return Api::decode(method, json!({"ok":false,"error_code":403}));
            }
            Ok(v)
        }));
        f.app.store.save(-1001,&json!({"approval":"auto","captcha":true,"captchaMode":"button","approvalWelcome":"private","welcomeOn":true,"welcome":"Добро пожаловать!","welcomeTopic":123}),100)?;
        let request = json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42000,"date":100}});
        f.app.update(&request, 100).await?;
        let sent = f.requests("sendMessage");
        assert_eq!(sent.len(), 1);
        let data = callback_for(&sent[0], "Подтвердить вход");
        f.click(42000, 42, &data).await?;
        assert_eq!(f.requests("approveChatJoinRequest").len(), 1);
        f.join(-1001, 42, 2).await?;
        let welcomes = f
            .requests("sendMessage")
            .into_iter()
            .filter(|m| m["text"] == "Добро пожаловать!")
            .collect::<Vec<_>>();
        assert_eq!(welcomes.len(), 1 + usize::from(fail));
        assert_eq!(welcomes[0]["chat_id"], 42000);
        if fail {
            assert_eq!(welcomes[1]["chat_id"], -1001);
            assert_eq!(welcomes[1]["message_thread_id"], 123);
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_welcome_topic_can_override_or_inherit_the_general_message_topic() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"welcomeOn":true,"welcome":"Привет!","defaultTopic":12}),
        100,
    )?;
    let set = |user| json!({"message":{"chat":chat_info(-1001),"from":{"id":user},"message_id":100,"text":"/topic_welcome","is_topic_message":true,"message_thread_id":34}});
    f.app.update(&set(11), 100).await?;
    assert!(f.app.config(-1001)?["welcomeTopic"].is_null());
    f.app.update(&set(10), 100).await?;
    f.join(-1001, 42, 101).await?;
    f.message(-1001, 10, 102, "/topic_welcome general").await?;
    f.join(-1001, 43, 103).await?;
    f.message(-1001, 10, 104, "/topic_welcome reset").await?;
    f.join(-1001, 44, 105).await?;
    let sent = f
        .requests("sendMessage")
        .into_iter()
        .filter(|m| m["text"] == "Привет!")
        .map(|m| m["message_thread_id"].clone())
        .collect::<Vec<_>>();
    assert_eq!(sent, [json!(34), Value::Null, json!(12)]);
    assert_eq!(f.app.config(-1001)?["defaultTopic"], 12);
    Ok(())
}

#[tokio::test]
async fn unlink_is_bound_to_the_actual_group_link_actor_and_live_invitation_rights() -> Result<()> {
    for reply in [false, true] {
        let mut f = Fixture::new()?;
        let admin = f.mock_invites(false);
        let receipt = json!({"actor":25,"url":"https://t.me/+Demo-ABC","phase":"live","name":"Клуб & друзья","nonce":"issued","until":300});
        f.app.store.put("invite:-1001:55", &receipt, 300)?;
        f.message(-1002, 20, 1, "/unlink https://t.me/+Demo-ABC")
            .await?;
        f.message(-1001, 20, 2, "/unlink https://t.me/+Primary")
            .await?;
        assert!(f.requests("revokeChatInviteLink").is_empty());
        assert!(
            !f.requests("sendMessage")
                .iter()
                .any(|b| b.to_string().contains("unlink:"))
        );
        let mut m = json!({"message":{"chat":chat_info(-1001),"from":{"id":20},"message_id":9,
            "text":"/unlink https://t.me/+Demo-ABC"}});
        if reply {
            m["message"]["text"] = json!("/unlink");
            m["message"]["reply_to_message"] = json!({"message_id":55,"from":{"id":999}});
        }
        f.app.update(&m, 100).await?;
        let confirm = f.requests("sendMessage").pop().unwrap();
        assert!(!confirm.to_string().contains("Demo-ABC"));
        assert!(text(&confirm["text"]).contains("&amp;"));
        let yes = callback_for(&confirm, "Отозвать");
        f.click(-1002, 20, &yes).await?;
        f.click(-1001, 10, &yes).await?;
        admin.borrow_mut()["can_invite_users"] = json!(false);
        f.click(-1001, 20, &yes).await?;
        assert!(f.requests("revokeChatInviteLink").is_empty());
        admin.borrow_mut()["can_invite_users"] = json!(true);
        f.click(-1001, 20, &yes).await?;
        f.click(-1001, 20, &yes).await?;
        assert_eq!(
            f.requests("revokeChatInviteLink"),
            [json!({"chat_id":-1001,"invite_link":receipt["url"]})]
        );
        assert!(f.app.store.get("invite:-1001:55", 0)?.is_null());
        assert!(f.requests("exportChatInviteLink").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn an_old_unlink_confirmation_cannot_revoke_a_different_invite_or_outlive_two_minutes()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.mock_invites(false);
    let mut receipt = json!({"actor":20,"url":"https://t.me/+Demo-ABC","phase":"live","nonce":"original","until":0});
    for (action, now) in [("cancel", 101), ("expired", 220), ("replaced", 105)] {
        f.app.store.put("invite:-1001:55", &receipt, 0)?;
        f.message(-1001, 20, 1, "/unlink https://t.me/+Demo-ABC")
            .await?;
        let msg = f.requests("sendMessage").pop().unwrap();
        if action == "cancel" {
            f.click(-1001, 20, &callback_for(&msg, "Отмена")).await?;
        }
        if action == "replaced" {
            receipt["nonce"] = json!("new");
            receipt["url"] = json!("https://t.me/+New");
            f.app.store.put("invite:-1001:55", &receipt, 0)?;
        }
        let q = json!({"message":{"chat":chat_info(-1001),"message_id":88,"from":{"id":999}},"from":{"id":20},"data":callback_for(&msg,"Отозвать")});
        assert!(f.app.unlink_callback(&q, now).await.is_err(), "{action}");
    }
    assert!(f.requests("revokeChatInviteLink").is_empty());
    Ok(())
}

#[tokio::test]
async fn invite_name_input_rejects_long_or_multiline_values_and_preserves_a_compound_duration()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.mock_invites(false);
    f.message(-1001, 20, 1, "/link 5 минут 30 секунд 3 приглашения")
        .await?;
    let card = f.requests("sendMessage").pop().unwrap();
    f.click(-1001, 20, &callback_for(&card, "🏷 Название"))
        .await?;
    let editor = f.requests("editMessageText").pop().unwrap();
    f.click(-1001, 20, &callback_for(&editor, "✏️ Ввести название"))
        .await?;
    let reply = |name: &str| {
        json!({"message":{"chat":chat_info(-1001),"from":{"id":20},"message_id":8,
        "reply_to_message":{"message_id":88,"from":{"id":999}},"text":name}})
    };
    for raw in ["первый\nвторой", &"x".repeat(33)] {
        f.app.update(&reply(raw), 101).await?;
    }
    assert_eq!(f.app.store.get("invite:-1001:88", 101)?["phase"], "name");
    f.app.update(&reply("Встреча №1"), 102).await?;
    let ready = f.requests("editMessageText").pop().unwrap();
    f.click(-1001, 20, &callback_for(&ready, "✅ Создать ссылку"))
        .await?;
    assert_eq!(
        f.requests("createChatInviteLink"),
        [json!({"chat_id":-1001,"name":"Встреча №1",
        "expire_date":430,"member_limit":3,"creates_join_request":false})]
    );
    Ok(())
}

impl Fixture {
    fn views_log(&mut self) -> Result<Rc<Cell<&'static str>>> {
        let mode = self.log_channel();
        let current = mode.clone();
        let base = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let mut out = base(method, body)?;
            match method {
                "getChat" if body["chat_id"] == -1009 => match current.get() {
                    "linked" => out["linked_chat_id"] = json!(-222),
                    "protected" => out["has_protected_content"] = json!(true),
                    _ => {}
                },
                "copyMessage" => out = json!({"message_id":1002}),
                "forwardMessage" if current.get() == "forward_failed" => anyhow::bail!("rejected"),
                "forwardMessage" => {
                    out = json!({"message_id":1003,"forward_origin":{"type":"channel"}})
                }
                _ => {}
            }
            Ok(out)
        }));
        self.app.store.save(
            -1001,
            &json!({"logChat":-1009,"logLinkedBy":10,"logLink":"first"}),
            90,
        )?;
        Ok(mode)
    }
    async fn counter(&self, source: &Value) -> Result<Value> {
        self.app.update(&json!({"message":{"chat":chat_info(-1001),"message_id":21,"text":"/views","from":{"id":10},
            "is_topic_message":true,"message_thread_id":71,"reply_to_message":source}}),100).await?;
        let card = self.requests("sendMessage").pop().unwrap();
        let button = callback_for(&card, "👀 Опубликовать");
        Ok(
            json!({"from":{"id":10},"data":button,"id":"x","message":{"chat":chat_info(-1001),
            "message_id":88,"from":{"id":999},"reply_to_message":source}}),
        )
    }
}

#[tokio::test]
async fn views_counter_uses_a_new_channel_post_only_after_confirmation_and_keeps_the_topic()
-> Result<()> {
    for reply in [
        Value::Null,
        json!({"message_id":20,"chat":chat_info(-1001),"text":"Объявление"}),
    ] {
        let mut f = Fixture::new()?;
        f.views_log()?;
        let mut q = f.counter(&reply).await?;
        assert!(f.requests("forwardMessage").is_empty());
        assert!(f.requests("copyMessage").is_empty());
        assert!(
            !f.requests("sendMessage")
                .iter()
                .any(|m| m["chat_id"] == -1009)
        );
        q["from"]["id"] = json!(11);
        assert!(f.app.counter_button(&q, 101).await.is_err());
        q["from"]["id"] = json!(10);
        f.app.counter_button(&q, 102).await?;
        assert!(f.app.counter_button(&q, 103).await.is_err());
        let message = if reply.is_null() { 88 } else { 1002 };
        assert_eq!(
            f.requests("forwardMessage"),
            [
                json!({"chat_id":-1001,"from_chat_id":-1009,"message_id":message,"message_thread_id":71,"disable_notification":true})
            ]
        );
        if !reply.is_null() {
            assert_eq!(
                f.requests("copyMessage"),
                [
                    json!({"chat_id":-1009,"from_chat_id":-1001,"message_id":20,"disable_notification":true})
                ]
            );
        }
        assert!(f.requests("deleteMessage").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn a_counter_is_cancelled_if_access_protection_or_the_source_changed() -> Result<()> {
    for case in [
        "linked",
        "public",
        "transferred",
        "protected",
        "demoted",
        "edited",
        "different",
        "expired",
        "reconnected",
        "forward_failed",
    ] {
        let mut f = Fixture::new()?;
        let mode = f.views_log()?;
        let msg = json!({"message_id":20,"chat":chat_info(-1001),"text":"Объявление"});
        let mut q = f.counter(&msg).await?;
        match case {
            "demoted" => f.admin.set(false),
            "edited" => q["message"]["reply_to_message"]["edit_date"] = json!(101),
            "different" => q["message"]["reply_to_message"]["chat"] = chat_info(-1002),
            "reconnected" => f.app.store.save(
                -1001,
                &json!({"logChat":-1009,"logLinkedBy":10,"logLink":"changed"}),
                101,
            )?,
            other => mode.set(other),
        }
        assert!(
            f.app
                .counter_button(&q, if case == "expired" { 220 } else { 101 })
                .await
                .is_err(),
            "{case}"
        );
        if case == "forward_failed" {
            assert_eq!(
                f.requests("deleteMessage"),
                [json!({"chat_id":-1009,"message_id":1002})]
            );
        } else {
            assert!(f.requests("forwardMessage").is_empty());
            assert!(f.requests("copyMessage").is_empty());
            assert!(f.requests("deleteMessage").is_empty());
        }
    }
    Ok(())
}

fn channel_message(command: &str) -> Value {
    json!({"chat":chat_info(-1001),"message_id":19,"date":100,
        "from":{"id":136817688,"is_bot":true},
        "sender_chat":{"id":-882,"type":"channel","title":"Новости <три>"},
        "text":command})
}
impl Fixture {
    async fn channel_role_preview(&self, command: &str) -> Result<Value> {
        self.app.update(&json!({"message":{"chat":chat_info(-1001),"from":{"id":10},
             "message_id":20,"date":100,"text":command,"reply_to_message":channel_message("Отчёт")}}),100).await?;
        Ok(self.requests("sendMessage").pop().unwrap())
    }
    async fn grant_channel_role(&self, command: &str) -> Result<()> {
        let prompt = self.channel_role_preview(command).await?;
        self.click(-1001, 10, &callback_for(&prompt, "✔️ Назначить"))
            .await
    }
}

#[tokio::test]
async fn channel_roles_check_the_issuer_group_current_grant_and_revision() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    let prompt = f.channel_role_preview("/mod 2ч дежурство <1>").await?;
    let body = text(&prompt["text"]);
    assert!(body.contains("Новости &lt;три&gt;") && body.contains("дежурство &lt;1&gt;"));
    let ok = callback_for(&prompt, "✔️ Назначить");
    f.click(-1001, 11, &ok).await?;
    f.click(-1002, 10, &ok).await?;
    f.admin.set(false);
    f.click(-1001, 10, &ok).await?;
    assert!(f.app.store.channel_staff(-1001, 100)?.is_empty());
    f.admin.set(true);
    let obsolete = f.channel_role_preview("/mod 1д").await?;
    f.click(-1001, 10, &ok).await?;
    f.click(-1001, 10, &callback_for(&obsolete, "✔️ Назначить"))
        .await?;
    let roles = f.app.store.channel_staff(-1001, 100)?;
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0]["expires"], 7300);
    assert!(f.app.store.channel_staff(-1001, 7300)?.is_empty());
    f.app
        .update(&json!({"message":channel_message("/mute 42 5м")}), 101)
        .await?;
    assert_eq!(live.borrow()["status"], "restricted");
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.app
        .update(&json!({"message":channel_message("/warn 42 спам")}), 102)
        .await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    f.message(-1001, 10, 31, "/unmod -882").await?;
    f.click(-1001, 10, &ok).await?;
    assert!(f.app.store.channel_staff(-1001, 100)?.is_empty());
    f.app
        .update(&json!({"message":channel_message("/ban 42")}), 103)
        .await?;
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn channel_commands_are_direct_group_posts_with_narrow_scopes() -> Result<()> {
    let mut f = Fixture::new()?;
    let _live = f.track_target(42);
    f.grant_channel_role("/helper").await?;
    f.app
        .update(&json!({"message":channel_message("/mute 42 1ч")}), 101)
        .await?;
    f.grant_channel_role("/muter 1м").await?;
    for (field, val) in [
        ("via_bot", json!({"id":8})),
        ("forward_origin", json!({"type":"user"})),
        ("forward_date", json!(10)),
        ("edit_date", json!(102)),
        ("is_automatic_forward", json!(true)),
        (
            "sender_chat",
            json!({"id":-884,"type":"channel","title":"Новости <три>"}),
        ),
        ("chat", chat_info(-1002)),
        ("chat", json!({"id":-1001,"type":"channel"})),
    ] {
        let mut m = channel_message("/mute 42 1ч");
        m[field] = val;
        f.app.update(&json!({"message":m}), 102).await?;
    }
    f.app
        .update(
            &json!({"edited_message":channel_message("/mute 42 1ч")}),
            102,
        )
        .await?;
    for cmd in [
        "/ban 42",
        "/settings",
        "/mod 42",
        "/admin 42",
        "/mute@OtherBot 42 1ч",
        "/warn 42",
    ] {
        f.app
            .update(&json!({"message":channel_message(cmd)}), 102)
            .await?;
    }
    f.app
        .store
        .save(-1001, &json!({"adminOnly":["mute"]}), 102)?;
    f.app
        .update(&json!({"message":channel_message("/mute 42 1ч")}), 103)
        .await?;
    f.app.store.save(-1001, &json!({}), 104)?;
    f.app
        .update(&json!({"message":channel_message("/mute 42 1ч")}), 161)
        .await?;
    assert_eq!(num(&f.app.store.member(-1001, 42)?["warns"]), 0);
    assert!(f.app.store.roles(-1001, 42)?.is_empty());
    for op in ["restrictChatMember", "banChatMember", "promoteChatMember"] {
        assert!(f.requests(op).is_empty(), "{op}");
    }
    f.grant_channel_role("/mod 2ч").await?;
    f.app
        .update(&json!({"message":channel_message("/ban 42")}), 162)
        .await?;
    assert_eq!(f.requests("banChatMember").len(), 1);
    let pending = f.channel_role_preview("/cleaner").await?;
    f.app.update(&json!({"my_chat_member":{"chat":chat_info(-1001),"new_chat_member":{"status":"kicked"}}}),167).await?;
    f.click(-1001, 10, &callback_for(&pending, "✔️ Назначить"))
        .await?;
    assert!(f.app.store.channel_staff(-1001, 168)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn staff_lists_channels_without_linking_or_counting_them_as_people() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        Ok(if method == "getChatAdministrators" {
            json!([{"status":"creator","user":{"id":10,"first_name":"Имя"}}])
        } else {
            v
        })
    }));
    f.grant_channel_role("/helper 1ч").await?;
    f.message(-1001, 10, 40, "/staff").await?;
    let staff = f.requests("sendMessage").pop().unwrap();
    let body = text(&staff["text"]);
    assert!(body.contains("📢 Новости &lt;три&gt;"), "{body}");
    assert!(!body.contains("user?id=-"));
    f.message(-1001, 10, 41, "/listroles").await?;
    assert!(f.requests("sendMessage").iter().any(|m| m["chat_id"] == 10
        && text(&m["text"]).contains("Новости <три> (-882)")
        && text(&m["text"]).contains("UTC")));
    assert!(!f.app.store.list(-1001)?.iter().any(|u| num(&u["id"]) < 0));
    Ok(())
}

#[tokio::test]
async fn replayed_classic_request_preserves_buttons_and_two_steps_count_once() -> Result<()> {
    use tgmoderator::storage::AdmissionEvent::*;
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"botGuard":true,"guardRules":true,"guardCaptcha":true,
        "guardMode":"math","rules":"Без рекламы","approval":"auto"}),
        98,
    )?;
    let req = json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42000,"date":99}});
    f.app.update(&req, 100).await?;
    let first = f.app.store.get("captcha:-1001:42", 100)?;
    let count = f.requests("sendMessage").len();
    f.app.update(&req, 100).await?;
    assert_eq!(f.requests("sendMessage").len(), count);
    assert_eq!(f.app.store.get("captcha:-1001:42", 100)?, first);
    let valid =
        |state: &Value| format!("c:-1001:42:{}:{}", text(&state["nonce"]), state["correct"]);
    assert_eq!(first["mode"], "rules");
    f.click(42000, 42, &valid(&first)).await?;
    let second = f.app.store.get("captcha:-1001:42", 100)?;
    assert_eq!(second["mode"], "math");
    f.app.update(&req, 101).await?;
    assert_eq!(f.app.store.get("captcha:-1001:42", 101)?, second);
    assert_eq!(f.app.store.admission_stats(-1001, 101, 1)?.count(Passed), 0);
    f.click(42000, 42, &valid(&second)).await?;
    f.click(42000, 42, &valid(&second)).await?;
    f.app.update(&req, 102).await?;
    assert_eq!(f.requests("approveChatJoinRequest").len(), 1);
    let totals = f.app.store.admission_stats(-1001, 102, 7)?;
    for item in [Ordinary, Private, Passed, Approved] {
        assert_eq!(totals.count(item), 1, "{item:?}");
    }
    for item in [Native, Wrong, Web, Expired, Declined, Queued, Error] {
        assert_eq!(totals.count(item), 0, "{item:?}");
    }
    Ok(())
}

#[tokio::test]
async fn guard_diagnostics_distinguish_ability_from_delivery_and_require_current_access()
-> Result<()> {
    use tgmoderator::storage::AdmissionEvent::*;
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app.bot["supports_join_request_queries"] = json!(true);
    f.click(10, 10, "s:-1001:guard_diagnostics").await?;
    let empty = f.requests("editMessageText").pop().unwrap();
    let body = text(&empty["text"]);
    assert!(
        body.contains("✅ Бот поддерживает запросы стража") && body.contains("не получал заявок"),
        "{body}"
    );
    let mut req = json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42000,"date":95}});
    f.app.update(&req, 99).await?;
    f.click(10, 10, "s:-1001:guard_diagnostics").await?;
    let ordinary = f.requests("editMessageText").pop().unwrap();
    assert!(text(&ordinary["text"]).contains("Последняя обычная заявка"));
    req["chat_join_request"]["query_id"] = json!("private-identifier");
    req["chat_join_request"]["date"] = json!(100);
    f.app.update(&req, 100).await?;
    f.app.update(&req, 100).await?;
    f.click(10, 10, "s:-1001:guard_diagnostics").await?;
    let native = f.requests("editMessageText").pop().unwrap();
    assert!(text(&native["text"]).contains("Последний запрос стражу получен"));
    f.click(10, 10, &callback_for(&native, "📊 Статистика проверок"))
        .await?;
    let stats = f.requests("editMessageText").pop().unwrap();
    let body = text(&stats["text"]);
    for line in [
        "Запросы стражу — 1",
        "Обычные заявки — 1",
        "Оставлено администраторам — 2",
    ] {
        assert!(body.contains(line), "{body}");
    }
    for secret in ["42000", "private-identifier", "user?id="] {
        assert!(!body.contains(secret));
    }
    assert_eq!(
        f.app.store.admission_stats(-1001, 100, 30)?.count(Native),
        1
    );
    f.click(10, 10, &callback_for(&stats, "30 дней")).await?;
    assert!(text(&f.requests("editMessageText").last().unwrap()["text"]).contains("за 30 дней"));
    let n = f.requests("editMessageText").len();
    f.click(10, 10, "s:-1001:guard_stats.31").await?;
    f.admin.set(false);
    f.click(10, 10, &callback_for(&stats, "Сегодня")).await?;
    assert_eq!(f.requests("editMessageText").len(), n);
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn late_delivery_of_a_join_request_never_displaces_a_group_captcha() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.app.store.save(
        -1001,
        &json!({"captcha":true,"captchaMode":"button","checkJoin":false,"approval":"decline"}),
        100,
    )?;
    f.join(-1001, 42, 19).await?;
    let key = "captcha:-1001:42";
    let active = f.app.store.get(key, 100)?;
    assert_eq!(active["request"], false);
    let mut req = json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"user_chat_id":42000,"date":99}});
    f.app.update(&req, 101).await?;
    req["chat_join_request"]["query_id"] = json!("delayed");
    f.app.update(&req, 101).await?;
    assert_eq!(
        f.requests("answerChatJoinRequestQuery"),
        [json!({"chat_join_request_query_id":"delayed","result":"queue"})]
    );
    assert!(f.requests("declineChatJoinRequest").is_empty());
    assert_eq!(f.app.store.get(key, 101)?, active);
    assert!(f.requests("deleteMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn backup_sections_preserve_local_content_and_invalidate_old_previews() -> Result<()> {
    for (welcome, rules) in [(false, true), (true, false), (false, false)] {
        let mut f = Fixture::new()?;
        f.track_target(20).borrow_mut()["status"] = json!("creator");
        let source = json!({"rules":"Правила источника","accessRules":"private","welcome":"Здравствуй","welcomeOn":true,
            "welcomeClean":true,"welcomeOnce":true,"approvalWelcome":"private","guardWelcome":true,"guardWelcomeLocation":"private",
            "attachments":{"welcome":{"type":"photo","file_id":"newW"},"rules":{"type":"photo","file_id":"newR"},"goodbye":{"file_id":"newG"}},
            "buttons":{"welcome":[[{"text":"новая","url":"https://example.org/"}]],"goodbye":[[{"text":"До встречи"}]]},
            "formatting":{"welcome":{"article":{"blocks":[]}},"rules":[{"type":"italic","offset":0,"length":2}]},
            "goodbye":"До свидания","custom":{"ok":"Принято"}});
        let target = json!({"rules":"Наши правила","accessRules":"off","welcome":"Привет","welcomeOn":false,
            "welcomeClean":false,"welcomeOnce":false,"approvalWelcome":"group","guardWelcome":false,"welcomeTopic":88,
            "attachments":{"rules":{"type":"document","file_id":"oldR"}},
            "buttons":{"rules":[[{"text":"Сайт группы","url":"https://example.com/"}]]},
            "formatting":{"welcome":[{"type":"bold","offset":0,"length":3}],"rules":{"article":{"blocks":[{"text":"Наши правила"}]}}}});
        f.app.store.save(-1001, &source, 95)?;
        f.app.store.save(-2002, &target, 95)?;
        let (mut panel, code) = f.private_backup(20).await?;
        let old = f.preview_restore(20, &code).await?;
        for (on, label) in [(welcome, "✅ Приветствие"), (rules, "✅ Правила")]
        {
            if on {
                continue;
            }
            let toggle = callback_for(&panel, label);
            assert!(toggle.len() <= 64);
            f.click(20, 20, &toggle).await?;
            panel = f.requests("editMessageText").pop().unwrap();
            assert!(
                panel["reply_markup"]
                    .to_string()
                    .contains(&label.replace("✅", "❌"))
            );
            assert!(text(&panel["text"]).contains(&code));
            let before = f.app.store.get(&format!("backup:{code}"), 100)?;
            f.click(20, 20, &toggle).await?;
            assert_eq!(f.app.store.get(&format!("backup:{code}"), 100)?, before);
        }
        f.click(20, 20, &callback_for(&old, "✅ Восстановить"))
            .await?;
        assert_eq!(f.app.store.config(-2002)?, target);
        let fresh = f.preview_restore(20, &code).await?;
        assert!(text(&fresh["text"]).contains("оставить как в группе"));
        f.click(20, 20, &callback_for(&fresh, "✅ Восстановить"))
            .await?;
        let dest = f.app.config(-2002)?;
        for (part, on) in [("welcome", welcome), ("rules", rules), ("goodbye", true)] {
            let expected = if on { &source } else { &target };
            assert_eq!(dest[part], expected[part]);
            for family in ["formatting", "attachments", "buttons"] {
                assert_eq!(
                    dest[family][part], expected[family][part],
                    "{part}/{family}"
                );
            }
        }
        for f in [
            "welcomeOn",
            "welcomeOnce",
            "welcomeClean",
            "approvalWelcome",
            "guardWelcome",
            "guardWelcomeLocation",
        ] {
            assert_eq!(dest[f], if welcome { &source } else { &target }[f], "{f}");
        }
        assert_eq!(dest["accessRules"], if rules { "private" } else { "off" });
        assert_eq!(dest["custom"]["ok"], "Принято");
        assert_eq!(dest["welcomeTopic"], 88);
        let undo = callback_for(
            &f.requests("editMessageText").pop().unwrap(),
            "↩️ Вернуть прежние настройки",
        );
        f.click(20, 20, &undo).await?;
        assert_eq!(f.app.store.config(-2002)?, target);
    }
    Ok(())
}

#[tokio::test]
async fn backup_selection_requires_the_same_private_owner_and_never_extends_expiration()
-> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(20);
    owner.borrow_mut()["status"] = json!("creator");
    let (msg, code) = f.private_backup(20).await?;
    let key = format!("backup:{code}");
    let before = f.app.store.get(&key, 100)?;
    let choice = callback_for(&msg, "✅ Правила");
    f.click(10, 10, &choice).await?;
    f.click(-1001, 20, &choice).await?;
    owner.borrow_mut()["status"] = json!("member");
    f.click(20, 20, &choice).await?;
    assert_eq!(f.app.store.get(&key, 100)?, before);
    owner.borrow_mut()["status"] = json!("creator");
    let q = json!({"callback_query":{"id":"a","from":{"id":20},"data":choice,"message":{"chat":chat_info(20),"from":{"id":999},"message_id":88}}});
    f.app.update(&q, 600000).await?;
    assert_eq!(f.app.store.get(&key, 604899)?["include"]["rules"], false);
    assert!(f.app.store.get(&key, 604900)?.is_null());
    Ok(())
}

#[tokio::test]
async fn importing_just_commands_keeps_publication_deadlines_and_rejects_an_empty_selection()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(20).borrow_mut()["status"] = json!("creator");
    let local = json!({"custom":{"old":"old"},"repeatText":"Local","repeatEnabled1":true,"repeatMinutes":10,
        "guardMode":"math","rules":"Local","welcome":"Local","blockedMedia":{"id":"local"}});
    f.app.store.save(
        -1001,
        &json!({"custom":{"new":"new"},"repeatText":"Other","magic":{"id":"warn"},"captcha":true}),
        90,
    )?;
    f.app.store.save(-2002, &local, 90)?;
    let schedule = json!({"slot":1,"next":656,"count":23,"chat":-2002,"last":99});
    f.app.store.put("repeat:-2002:1", &schedule, 656)?;
    let (mut panel, code) = f.private_backup(20).await?;
    for label in [
        "✅ Настройки",
        "✅ Капча и страж",
        "✅ Правила",
        "✅ Приветствие",
        "✅ Стикеры и GIF",
    ] {
        let data = callback_for(&panel, label);
        assert!(data.len() <= 64);
        f.click(20, 20, &data).await?;
        panel = f.requests("editMessageText").pop().unwrap();
    }
    let one = f.app.store.get(&format!("backup:{code}"), 100)?;
    f.click(20, 20, &callback_for(&panel, "✅ Команды")).await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    assert_eq!(f.app.store.get(&format!("backup:{code}"), 100)?, one);
    let preview = f.preview_restore(20, &code).await?;
    assert!(text(&preview["text"]).contains("расписанию останутся без изменений"));
    f.click(20, 20, &callback_for(&preview, "✅ Восстановить"))
        .await?;
    let result = f.app.config(-2002)?;
    assert_eq!(result["custom"], json!({"new":"new"}));
    assert_eq!(result["blockedMedia"], local["blockedMedia"]);
    assert_eq!(result["repeatText"], "Local");
    assert_eq!(f.app.store.get("repeat:-2002:1", 0)?, schedule);
    let undo = callback_for(
        &f.requests("editMessageText").pop().unwrap(),
        "↩️ Вернуть прежние настройки",
    );
    f.click(20, 20, &undo).await?;
    assert_eq!(f.app.store.config(-2002)?, local);
    assert_eq!(f.app.store.get("repeat:-2002:1", 0)?, schedule);
    Ok(())
}

impl Fixture {
    fn events_in(&self, method: &str, chat: i64) -> Vec<Value> {
        self.requests(method)
            .into_iter()
            .filter(|v| v["chat_id"] == chat)
            .collect()
    }
    fn captcha_journal(&mut self, joins: bool) -> Result<Rc<Cell<&'static str>>> {
        self.track_target(42);
        let mode = self.log_channel();
        self.app.store.save(-1001,&json!({"logChat":-1009,"logLink":"first","logLinkedBy":10,
                "logEvents":{"join":joins,"admission":true},"checkJoin":false,
                "captcha":true,"captchaMode":"rules","rules":"Не публиковать секретный ответ","captchaTime":15,"captchaAction":"ban"}),90)?;
        Ok(mode)
    }
}

#[tokio::test]
async fn successful_refused_and_expired_captchas_update_a_single_journal_entry() -> Result<()> {
    for (answer, expected) in [
        ("Принимаю правила", "✅ Капча пройдена"),
        ("Не принимаю", "неверный ответ или отказ"),
        ("", "время истекло"),
    ] {
        let mut f = Fixture::new()?;
        f.captcha_journal(true)?;
        f.join(-1001, 42, 19).await?;
        let initial = f.events_in("sendMessage", -1009);
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0]["protect_content"], true);
        let prompt = f.events_in("sendMessage", -1001).pop().unwrap();
        if !answer.is_empty() {
            f.click(-1001, 42, &callback_for(&prompt, answer)).await?;
            f.click(-1001, 42, &callback_for(&prompt, answer)).await?;
        }
        f.app.sweep(115).await?;
        f.app.sweep(117).await?;
        let edits = f.events_in("editMessageText", -1009);
        assert_eq!(edits.len(), 1, "{answer}");
        assert_eq!(edits[0]["message_id"], 88);
        let body = text(&edits[0]["text"]);
        assert!(
            body.starts_with(text(&initial[0]["text"])) && body.contains(expected),
            "{body}"
        );
        assert!(!body.contains("секретный ответ"));
        assert!(body.contains("Время проверки"));
        assert_eq!(f.events_in("sendMessage", -1009).len(), 1);
        if answer.is_empty() {
            assert!(body.contains("15 с."));
        }
        if answer != "Принимаю правила" {
            assert!(body.contains("Участник заблокирован."));
        }
    }
    Ok(())
}

#[tokio::test]
async fn captcha_log_never_switches_destination_or_follows_a_new_owner() -> Result<()> {
    for mode in [
        "private",
        "public",
        "transferred",
        "relinked",
        "disabled",
        "expired-post",
        "timeout",
    ] {
        let mut f = Fixture::new()?;
        let current = f.captcha_journal(mode != "private")?;
        let base = f.app.api.mock.take().unwrap();
        f.app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            if method == "editMessageText" && body["chat_id"] == -1009 {
                if mode == "expired-post" {
                    return Api::decode(
                        method,
                        json!({"ok":false,"error_code":400,"description":"message to edit not found"}),
                    );
                }
                if mode == "timeout" {
                    anyhow::bail!("network");
                }
            }
            Ok(v)
        }));
        f.join(-1001, 42, 19).await?;
        let prompt = f.events_in("sendMessage", -1001).pop().unwrap();
        current.set(mode);
        let mut cfg = f.app.config(-1001)?;
        match mode {
            "relinked" => cfg["logLink"] = json!("second"),
            "disabled" => cfg["logEvents"]["admission"] = json!(false),
            _ => {}
        }
        f.app.store.save(-1001, &cfg, 100)?;
        f.click(-1001, 42, &callback_for(&prompt, "Принимаю правила"))
            .await?;
        let posts = f.events_in("sendMessage", -1009);
        assert_eq!(
            posts.len(),
            if mode == "expired-post" { 2 } else { 1 },
            "{mode}"
        );
        let edits = f.events_in("editMessageText", -1009);
        assert_eq!(
            edits.len(),
            usize::from(matches!(mode, "expired-post" | "timeout")),
            "{mode}"
        );
        assert_eq!(
            text(&posts.last().unwrap()["text"]).contains("Капча пройдена"),
            matches!(mode, "private" | "expired-post"),
            "{mode}"
        );
        assert!(f.app.store.get("captcha:-1001:42", 0)?.is_null());
        assert_eq!(f.requests("restrictChatMember").len(), 2);
    }
    Ok(())
}

#[tokio::test]
async fn opening_the_settings_panel_is_an_optional_event_per_actor_and_message() -> Result<()> {
    let mut f = Fixture::new()?;
    f.log_channel();
    f.app
        .store
        .save(-1001, &json!({"logChat":-1009,"logLinkedBy":10}), 90)?;
    f.click(10, 10, "s:-1001:main").await?;
    assert!(f.events_in("sendMessage", -1009).is_empty());
    f.click(10, 10, "audit:-1001:-1009.open.on").await?;
    for op in ["main", "guard", "main", "main"] {
        f.click(10, 10, &format!("s:-1001:{op}")).await?;
    }
    f.click(-1001, 10, "s:-1001:main").await?;
    f.click(-1001, 42, "s:-1001:main").await?;
    let events = f.events_in("sendMessage", -1009);
    assert_eq!(events.len(), 2);
    assert!(text(&events[0]["text"]).contains("открыл настройки в личном чате"));
    assert!(text(&events[1]["text"]).contains("открыл настройки в группе"));
    f.app.private_panel(10, -1001, 1001).await?;
    assert_eq!(f.events_in("sendMessage", -1009).len(), 3);
    Ok(())
}

fn visual_policy(seconds: i64, reactions: i64) -> Value {
    json!({"joinBlock":"mute","joinBlockTime":seconds,"joinAccess":["can_send_photos","can_send_videos"],"checkJoin":false,"reactionDelay":reactions})
}

#[tokio::test]
async fn entry_panels_configure_permissions_and_independent_leave_durations() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "s:-1001:block").await?;
    let block = f.requests("editMessageText").pop().unwrap();
    let access = callback_for(&block, "📥 Вход в группу · ❌");
    f.click(10, 10, &access).await?;
    let join = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&join, "🔇 Мут")).await?;
    let mute = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&mute, "🕹 Разрешения"))
        .await?;
    let menu = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&menu, "📷 Без фото и видео"))
        .await?;
    let photo = f.requests("editMessageText").pop().unwrap();
    assert_eq!(
        callback_for(&photo, "❌ Фото"),
        "t:-1001:joinAccess.1.allow"
    );
    assert_eq!(
        callback_for(&photo, "✅ Текстовые сообщения"),
        "t:-1001:joinAccess.0.deny"
    );
    for op in [
        "t:-1001:leaveBlock.on",
        "t:-1001:leaveBlockTime.900",
        "t:-1001:quickBlock.on",
        "t:-1001:quickBlockTime.3600",
        "e:-1001:quickWindow",
    ] {
        f.click(10, 10, op).await?;
    }
    f.message(10, 10, 44, "4м 30с").await?;
    f.click(10, 10, "e:-1001:joinBlockTime").await?;
    f.message(10, 10, 45, "1д 6ч").await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(entry_policy::join(&cfg), "mute");
    assert_eq!(entry_policy::join_time(&cfg), 108000);
    assert_eq!(entry_policy::window(&cfg), 270);
    assert_eq!(
        entry_policy::denied(&cfg),
        ["can_send_photos", "can_send_videos"]
    );
    assert_eq!(entry_policy::departure(&cfg, false).unwrap().0, 900);
    assert_eq!(entry_policy::departure(&cfg, true).unwrap().0, 3600);
    for cmd in [
        "quickWindow.0",
        "quickWindow.604801",
        "quickBlockTime.-1",
        "joinAccess.99.allow",
        "joinBlock.admin",
    ] {
        f.click(10, 10, &format!("t:-1001:{cmd}")).await?;
        assert_eq!(
            f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
            true
        );
        assert_eq!(f.app.config(-1001)?, cfg);
    }
    f.admin.set(false);
    f.click(10, 10, "t:-1001:joinBlock.ban").await?;
    assert_eq!(f.app.config(-1001)?, cfg);
    Ok(())
}

#[tokio::test]
async fn newcomer_restrictions_expire_by_permission_without_raising_group_defaults() -> Result<()> {
    use crate::moderation::restriction_key;
    for (period, delay) in [(86400, 900), (300, 3600), (0, 600)] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        let base = f.app.api.mock.take().unwrap();
        f.app.api.mock = Some(Box::new(move |method, body| {
            let mut out = base(method, body)?;
            if method == "getChat" {
                out["permissions"]["can_invite_users"] = json!(false);
                out["permissions"]["can_send_polls"] = json!(false);
            }
            Ok(out)
        }));
        f.app.store.save(-1001, &visual_policy(period, delay), 95)?;
        f.join(-1001, 42, 19).await?;
        let key = restriction_key(-1001, 42);
        let first = f.app.store.get(&key, 0)?;
        let issued = num(&first["issued"]);
        assert!(issued > 0);
        let until = if period == 0 {
            0
        } else {
            issued + period.max(delay)
        };
        assert_eq!(first["until"], until);
        let next = if period == 0 {
            issued + delay
        } else {
            issued + period.min(delay)
        };
        assert_eq!(first["next"], next);
        assert_eq!(f.requests("restrictChatMember").len(), 1);
        assert_eq!(live.borrow()["until_date"], until);
        assert_eq!(live.borrow()["can_send_messages"], true);
        for k in [
            "can_send_photos",
            "can_send_videos",
            "can_react_to_messages",
            "can_invite_users",
            "can_send_polls",
        ] {
            assert_eq!(live.borrow()[k], false, "{k}");
        }
        f.app.sweep_sanctions(next - 1).await?;
        assert_eq!(f.requests("restrictChatMember").len(), 1);
        f.app.sweep_sanctions(next).await?;
        f.app.sweep_sanctions(next + 1).await?;
        assert_eq!(f.requests("restrictChatMember").len(), 2);
        let after = f.app.store.get(&key, 0)?;
        assert_eq!(after["next"], until);
        assert_eq!(live.borrow()["until_date"], until);
        assert_eq!(
            live.borrow()["can_react_to_messages"],
            period == 0 || delay < period
        );
        assert_eq!(
            live.borrow()["can_send_photos"],
            period != 0 && period < delay
        );
        assert_eq!(live.borrow()["can_invite_users"], false);
        if until > 0 {
            f.app.sweep_sanctions(until).await?;
            assert!(f.app.store.get(&key, 0)?.is_null());
            assert_eq!(f.requests("restrictChatMember").len(), 2);
        } else {
            f.app.sweep_sanctions(next + 86400).await?;
            assert_eq!(f.app.store.get(&key, 0)?, after);
        }
    }
    Ok(())
}

#[tokio::test]
async fn passing_captcha_applies_the_newcomer_permissions_without_an_unlocked_gap() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    let mut cfg = visual_policy(86400, 900);
    cfg["captcha"] = json!(true);
    cfg["captchaMode"] = json!("button");
    f.app.store.save(-1001, &cfg, 95)?;
    f.join(-1001, 42, 3).await?;
    let question = f.events_in("sendMessage", -1001).pop().unwrap();
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.click(-1001, 42, &callback_for(&question, "Подтвердить вход"))
        .await?;
    let updates = f.requests("restrictChatMember");
    assert_eq!(updates.len(), 2);
    assert_eq!(live.borrow()["can_send_messages"], true);
    assert_eq!(live.borrow()["can_send_photos"], false);
    assert_eq!(live.borrow()["can_react_to_messages"], false);
    assert!(
        updates
            .iter()
            .all(|u| u["permissions"]["can_send_photos"] == false)
    );
    assert!(f.app.store.get("captcha:-1001:42", 0)?.is_null());
    assert!(
        text(&f.requests("answerCallbackQuery").last().unwrap()["text"])
            .contains("для новых участников")
    );
    Ok(())
}

#[tokio::test]
async fn a_full_mute_restores_only_still_active_newcomer_rules() -> Result<()> {
    for manual in [true, false] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        f.app.store.save(-1001, &visual_policy(86400, 600), 95)?;
        f.join(-1001, 42, 23).await?;
        let key = moderation::restriction_key(-1001, 42);
        let prior = f.app.store.get(&key, 0)?;
        f.message(-1001, 10, 51, "/mute 42 1ч проверка").await?;
        let full = f.app.store.get(&key, 0)?;
        assert_eq!(full["previous"]["resume"], prior);
        assert_eq!(full["telegramUntil"], prior["until"]);
        assert_eq!(live.borrow()["can_send_messages"], false);
        if manual {
            f.message(-1001, 10, 52, "/unmute 42").await?;
        } else {
            f.app.sweep_sanctions(num(&full["until"])).await?;
        }
        let restored = f.app.store.get(&key, 0)?;
        assert!(restored["newcomer"].is_object());
        assert_eq!(restored["until"], prior["until"]);
        assert_eq!(live.borrow()["can_send_messages"], true);
        assert_eq!(live.borrow()["can_send_photos"], false);
        assert_eq!(live.borrow()["can_react_to_messages"], !manual);
        assert!(mute::matches_live(&live.borrow(), &restored));
        assert_eq!(f.requests("restrictChatMember").len(), 3);
    }
    Ok(())
}

#[tokio::test]
async fn newcomer_deadlines_and_reaction_commands_preserve_external_edits() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    f.app.store.save(-1001, &visual_policy(3600, 0), 95)?;
    f.join(-1001, 42, 23).await?;
    f.message(-1001, 10, 30, "/rmute 42 15м").await?;
    assert_eq!(live.borrow()["can_react_to_messages"], false);
    f.message(-1001, 10, 31, "/runmute 42").await?;
    assert_eq!(live.borrow()["can_react_to_messages"], true);
    assert_eq!(live.borrow()["can_send_videos"], false);
    f.message(-1001, 10, 32, "/rmute 42 10м").await?;
    let key = moderation::restriction_key(-1001, 42);
    let receipt = f.app.store.get(&key, 0)?;
    live.borrow_mut()["can_send_audios"] = json!(false);
    let external = live.borrow().clone();
    f.app.sweep_sanctions(num(&receipt["next"])).await?;
    assert_eq!(*live.borrow(), external);
    assert_eq!(f.requests("restrictChatMember").len(), 4);
    assert!(f.app.store.get(&key, 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn voluntary_departure_uses_the_stricter_active_rule_and_never_extends_a_kick_or_ban()
-> Result<()> {
    for (actor, when, status, permanent, expected) in [
        (42, 399, "left", false, Some(86400)),
        (42, 400, "left", false, Some(900)),
        (42, 1000, "left", false, Some(900)),
        (42, 120, "left", true, Some(0)),
        (10, 130, "left", false, None),
        (42, 122, "kicked", false, None),
        (42, 147, "member", false, None),
    ] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        let cfg = json!({"checkJoin":false,"lockLeave":true,"lockRejoin":true,"quickWindow":300,
            "quickBlockTime":86400,"leaveBlockTime":if permanent{0}else{900}});
        f.app.store.save(-1001, &cfg, 90)?;
        f.join(-1001, 42, 18).await?;
        live.borrow_mut()["status"] = json!(status);
        let user = json!({"id":42,"first_name":"Тест"});
        let event = json!({"chat_member":{"chat":chat_info(-1001),"date":when,"from":{"id":actor},
                "old_chat_member":{"user":user,"status":"member"},"new_chat_member":{"user":user,"status":"left"}}});
        let before = Utc::now().timestamp();
        f.app.update(&event, when).await?;
        f.app.update(&event, when + 1).await?;
        let bans = f.requests("banChatMember");
        assert_eq!(
            bans.len(),
            usize::from(expected.is_some()),
            "{actor} {when} {status}"
        );
        if let Some(duration) = expected {
            let end = num(&bans[0]["until_date"]);
            if duration == 0 {
                assert_eq!(end, 0);
            } else {
                assert!(
                    (before + duration..=Utc::now().timestamp() + duration).contains(&end),
                    "{end}"
                );
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn entry_ban_is_timed_and_does_not_weaken_blacklists_or_decline_muted_applicants()
-> Result<()> {
    for mode in ["kick", "ban", "mute", "legacy", "list"] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        let mut cfg = json!({"joinBlockTime":600,"approval":"auto","checkJoin":false});
        match mode {
            "legacy" => cfg["lockJoin"] = json!(true),
            "list" => {
                cfg["joinBlock"] = json!("ban");
                cfg["blacklist"] = json!([42]);
            }
            _ => cfg["joinBlock"] = json!(mode),
        }
        f.app.store.save(-1001, &cfg, 90)?;
        f.app.update(&json!({"chat_join_request":{"chat":chat_info(-1001),"from":{"id":42},"date":98,"query_id":"first","user_chat_id":42000}}),99).await?;
        assert_eq!(
            f.requests("answerChatJoinRequestQuery")[0]["result"],
            if mode == "mute" { "approve" } else { "decline" }
        );
        let before = Utc::now().timestamp();
        f.join(-1001, 42, 92).await?;
        match mode {
            "legacy" | "kick" => {
                assert_eq!(f.requests("unbanChatMember")[0]["only_if_banned"], false)
            }
            "ban" => {
                let until = num(&live.borrow()["until_date"]);
                assert!((before + 600..=Utc::now().timestamp() + 600).contains(&until));
                assert_eq!(live.borrow()["status"], "kicked");
            }
            "list" => {
                assert_eq!(live.borrow()["until_date"], 0);
                assert_eq!(live.borrow()["status"], "kicked");
            }
            "mute" => {
                assert_eq!(live.borrow()["can_send_messages"], false);
                assert!(f.requests("banChatMember").is_empty());
            }
            _ => unreachable!(),
        }
    }
    Ok(())
}

#[tokio::test]
async fn join_restrictions_skip_staff_bots_and_preexisting_individual_limits() -> Result<()> {
    for state in ["administrator", "restricted", "helper", "bot"] {
        let mut f = Fixture::new()?;
        let live = f.track_target(42);
        match state {
            "administrator" | "restricted" => live.borrow_mut()["status"] = json!(state),
            "helper" => f.app.store.set_role(-1001, 42, "helper")?,
            _ => {}
        }
        f.app.store.save(-1001, &visual_policy(3600, 0), 95)?;
        let user = json!({"id":42,"is_bot":state=="bot","first_name":"Test"});
        f.app.update(&json!({"message":{"chat":chat_info(-1001),"date":100,"message_id":19,"from":user,"new_chat_members":[user]}}),100).await?;
        assert!(f.requests("restrictChatMember").is_empty(), "{state}");
    }
    Ok(())
}

#[tokio::test]
async fn a_delayed_batch_uses_telegram_event_times_for_the_quick_exit_rule() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    let user = json!({"id":42});
    f.app.store.save(
        -1001,
        &json!({"lockRejoin":true,"quickWindow":60,"checkJoin":false}),
        50,
    )?;
    let event = |at: i64, from: &str, to: &str| {
        json!({"chat_member":{"chat":chat_info(-1001),"date":at,"from":user,
        "old_chat_member":{"user":user,"status":from},"new_chat_member":{"user":user,"status":to}}})
    };
    f.app.update(&event(100, "left", "member"), 500).await?;
    live.borrow_mut()["status"] = json!("left");
    f.app.update(&event(250, "member", "left"), 501).await?;
    assert!(f.requests("banChatMember").is_empty());
    assert_eq!(f.app.store.member(-1001, 42)?["active"], false);
    f.app.update(&event(100, "left", "member"), 502).await?;
    assert_eq!(f.app.store.member(-1001, 42)?["active"], false);
    Ok(())
}

#[tokio::test]
async fn rankings_stay_in_the_requesting_topic_and_fall_back_to_a_readable_list() -> Result<()> {
    for mode in ["normal", "media-denied", "private-denied", "empty"] {
        let mut f = Fixture::new()?;
        let base = f.app.api.mock.take().unwrap();
        f.app.api.mock = Some(Box::new(move |method, body| {
            let answer = base(method, body)?;
            if (mode == "media-denied" && method == "sendPhoto")
                || (mode == "private-denied"
                    && body["chat_id"] == 10
                    && matches!(method, "sendPhoto" | "sendMessage"))
            {
                return Api::decode(method, json!({"ok":false,"error_code":403}));
            }
            Ok(answer)
        }));
        f.app
            .store
            .save(-1001, &json!({"hideUsers":mode=="private-denied"}), 90)?;
        if mode != "empty" {
            for id in 11..=22 {
                f.app.store.observe(
                    -1001,
                    &json!({"id":id,"first_name":format!("Имя <&> {id} {}", "🧪".repeat(60))}),
                    98,
                    "message",
                )?;
            }
        }
        let mut chat = chat_info(-1001);
        chat["title"] = json!("😄".repeat(128));
        f.app
            .update(
                &json!({"message":{"chat":chat,"message_id":201,"from":{"id":10},"text":"/top10 7",
            "date":100,"is_topic_message":true,"message_thread_id":777}}),
                100,
            )
            .await?;
        let sent = f.events_in("sendMessage", -1001);
        let images = f.requests("sendPhoto");
        if mode == "private-denied" {
            assert!(
                images
                    .iter()
                    .all(|v| v["chat_id"] == 10 && v["message_thread_id"].is_null())
            );
            assert!(sent.iter().all(|v| !text(&v["text"]).contains("tg://user")));
            assert!(text(&sent[0]["text"]).contains("Откройте личный чат"));
        } else if mode == "empty" {
            assert!(images.is_empty());
            assert!(text(&sent[0]["text"]).contains("сообщений нет"));
        } else {
            let (msg, body) = if mode == "normal" && !images.is_empty() {
                assert!(sent.is_empty());
                (&images[0], text(&images[0]["caption"]))
            } else {
                assert_eq!(sent.len(), 1);
                (&sent[0], text(&sent[0]["text"]))
            };
            assert_eq!(msg["message_thread_id"], 777);
            assert_eq!(msg["chat_id"], -1001);
            assert_eq!(body.matches("tg://user").count(), 10);
            assert!(body.contains("&lt;&amp;&gt;") && body.contains("за 7 дней"));
            assert!(!body.contains("id=22"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn pin_events_cancel_only_the_original_timer_even_with_service_cleanup_enabled() -> Result<()>
{
    let f = Fixture::new()?;
    let cfg = json!({"deleteAfter":10,"timerProtectStaff":false,"deletePins":true});
    for group in [-1001, -1002] {
        f.app.store.save(group, &cfg, 100)?;
        for mid in 11..=14 {
            f.app
                .store
                .track_retention(group, mid, 100, 110, 0, Some((42, "text")))?;
        }
    }
    for (mid, source) in [(11, -1001), (12, -1001), (13, -1002)] {
        let update = json!({"message":{"chat":chat_info(-1001),"date":101,"message_id":mid+10,
            "from":{"id":10},"pinned_message":{"message_id":mid,"chat":chat_info(source),"date":100}}});
        f.app.update(&update, 101).await?;
    }
    assert_eq!(
        f.requests("deleteMessage")
            .iter()
            .map(|p| num(&p["message_id"]))
            .collect::<Vec<_>>(),
        [21, 22, 23]
    );
    // Late redelivery of the original update must not re-arm the timer.
    f.app
        .store
        .track_retention(-1001, 11, 100, 110, 0, Some((42, "text")))?;
    f.app.sweep_deletions(110).await?;
    let batches = f.requests("deleteMessages");
    assert_eq!(batches.len(), 2);
    assert_eq!(
        batches[0],
        json!({"chat_id":-1002,"message_ids":[11,12,13,14]})
    );
    assert_eq!(batches[1], json!({"chat_id":-1001,"message_ids":[13,14]}));
    assert_eq!(f.app.store.deletion_preview(-1001, 111, None)?["count"], 2);
    Ok(())
}

#[tokio::test]
async fn pin_command_cancels_the_timer_only_when_telegram_confirms_the_pin() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        if method == "pinChatMessage" && body["message_id"] == 12 {
            anyhow::bail!("Недостаточно прав")
        }
        base(method, body)
    }));
    for mid in [11, 12] {
        f.app
            .store
            .track_retention(-1001, mid, 100, 110, 0, Some((42, "text")))?;
        f.app.update(&json!({"message":{"chat":chat_info(-1001),"date":101,"message_id":mid+10,
            "from":{"id":10},"text":"/pin","reply_to_message":{"message_id":mid,"from":{"id":42}}}}),101).await?;
    }
    assert_eq!(f.app.store.due_deletions(110)?, vec![(-1001, 12)]);
    Ok(())
}

#[tokio::test]
async fn unavailable_pin_check_postpones_deletion_and_refresh_protects_the_latest_pin() -> Result<()>
{
    let mut f = Fixture::new()?;
    let cfg = json!({"deleteAfter":10,"timerProtectStaff":false});
    f.app.store.save(-1001, &cfg, 100)?;
    for mid in [11, 12, 13] {
        f.app
            .store
            .track_retention(-1001, mid, 100, 110, 0, Some((42, "text")))?;
    }
    let base = f.app.api.mock.take().unwrap();
    let first = Cell::new(true);
    f.app.api.mock = Some(Box::new(move |method, body| {
        if method == "getChat" {
            if first.replace(false) {
                return api::Api::decode(
                    method,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":100}}),
                );
            }
            return Ok(
                json!({"id":-1001,"pinned_message":{"chat":chat_info(-1001),"message_id":12}}),
            );
        }
        base(method, body)
    }));
    f.app.sweep_deletions(110).await?;
    f.app.sweep_deletions(209).await?;
    assert!(f.requests("deleteMessages").is_empty());
    f.app.sweep_deletions(210).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":-1001,"message_ids":[11,13]})]
    );
    assert!(f.app.store.due_deletions(300)?.is_empty());
    Ok(())
}

fn arrival_updates() -> (Value, Value) {
    let user = json!({"id":42,"first_name":"Тест"});
    let actor = json!({"id":53,"first_name":"Модератор"});
    let service = json!({"message":{"chat":chat_info(-1001),"date":100,"message_id":19,"from":actor,"new_chat_members":[user]}});
    let membership = json!({"chat_member":{"chat":chat_info(-1001),"from":actor,"date":100,
        "old_chat_member":{"status":"left","user":user},"new_chat_member":{"status":"member","user":user},
        "invite_link":{"name":"Конференция","invite_link":"https://t.me/+PrivateInvite","creates_join_request":true,"creator":{"id":75}}}});
    (service, membership)
}

#[tokio::test]
async fn invite_context_and_captcha_outcome_share_one_log_post_in_all_update_orders() -> Result<()>
{
    for order in ["rich-first", "rich-next", "rich-last"] {
        let mut f = Fixture::new()?;
        f.captcha_journal(true)?;
        let (service, rich) = arrival_updates();
        if order == "rich-first" {
            f.app.update(&rich, 100).await?;
        }
        f.app.update(&service, 100).await?;
        if order == "rich-next" {
            f.app.update(&rich, 100).await?;
        }
        let prompt = f.events_in("sendMessage", -1001).pop().unwrap();
        f.click(-1001, 42, &callback_for(&prompt, "Принимаю правила"))
            .await?;
        if order == "rich-last" {
            f.app.update(&rich, 101).await?;
        }
        f.app.update(&rich, 102).await?;
        assert_eq!(f.events_in("sendMessage", -1009).len(), 1);
        let edits = f.events_in("editMessageText", -1009);
        assert_eq!(
            edits.len(),
            if order == "rich-first" { 1 } else { 2 },
            "{order}"
        );
        let last = edits.last().unwrap();
        assert_eq!(last["message_id"], 88);
        for expected in [
            "По ссылке «Конференция»",
            "Заявку одобрил администратор [53]",
            "Капча пройдена",
            "Время проверки",
        ] {
            assert!(text(&last["text"]).contains(expected), "{order} {last}");
        }
        assert!(!last.to_string().contains("[75]"));
        assert!(
            !f.calls
                .borrow()
                .iter()
                .any(|(_, v)| v.to_string().contains("PrivateInvite"))
        );
        assert!(
            !f.app
                .store
                .get("join-log:-1001:42", 102)?
                .to_string()
                .contains("PrivateInvite")
        );
        assert_eq!(num(&f.app.store.member(-1001, 53)?["invited"]), 0);
        assert_eq!(f.app.store.recent_joins(-1001, 102)?, 1);
    }
    Ok(())
}

#[tokio::test]
async fn invite_credits_exclude_links_folders_and_approvals_even_without_a_log_channel()
-> Result<()> {
    for mode in ["direct", "folder", "request", "link", "replaced", "old"] {
        let f = Fixture::new()?;
        f.app.store.save(-1001, &json!({"checkJoin":false}), 90)?;
        let (service, mut rich) = arrival_updates();
        rich["chat_member"]["invite_link"] = Value::Null;
        match mode {
            "folder" => rich["chat_member"]["via_chat_folder_invite_link"] = json!(true),
            "request" => rich["chat_member"]["via_join_request"] = json!(true),
            "link" => rich["chat_member"]["invite_link"] = json!({"name":"Без подтверждения"}),
            "replaced" => rich["chat_member"]["from"]["id"] = json!(54),
            "old" => {
                rich["chat_member"]["via_join_request"] = json!(true);
                rich["chat_member"]["date"] = json!(84);
            }
            _ => {}
        }
        f.app.update(&service, 100).await?;
        assert_eq!(f.app.store.member(-1001, 53)?["invited"], 1);
        f.app.update(&rich, 101).await?;
        f.app.update(&rich, 102).await?;
        f.app.update(&service, 103).await?;
        assert_eq!(
            num(&f.app.store.member(-1001, 53)?["invited"]),
            i64::from(matches!(mode, "direct" | "old")),
            "{mode}"
        );
        assert_eq!(
            num(&f.app.store.member(-1001, 54)?["invited"]),
            i64::from(mode == "replaced")
        );
        assert_eq!(f.app.store.recent_joins(-1001, 103)?, 1);
    }
    Ok(())
}

#[tokio::test]
async fn public_or_relinked_join_logs_do_not_receive_private_invite_details() -> Result<()> {
    for mode in [
        "public",
        "changed",
        "relinked",
        "untrusted",
        "folder",
        "request",
    ] {
        let mut f = Fixture::new()?;
        let channel = f.log_channel();
        let mut cfg = json!({"logChat":-1009,"logLink":"first","logLinkedBy":10,
            "logEvents":{"join":true},"checkJoin":false,"logPublic":mode=="public"});
        if mode == "public" {
            channel.set("public");
        }
        f.app.store.save(-1001, &cfg, 90)?;
        let (service, mut rich) = arrival_updates();
        f.app.update(&service, 100).await?;
        match mode {
            "changed" => {
                cfg["logPublic"] = json!(true);
                channel.set("public");
            }
            "relinked" => cfg["logLink"] = json!("second"),
            "untrusted" => {
                rich["chat_member"]["invite_link"]["name"] = json!("https://t.me/+PrivateInvite")
            }
            "folder" => rich["chat_member"]["via_chat_folder_invite_link"] = json!(true),
            "request" => {
                rich["chat_member"]["invite_link"] = Value::Null;
                rich["chat_member"]["via_join_request"] = json!(true);
                rich["chat_member"]["from"]["id"] = json!(42);
            }
            _ => {}
        }
        f.app.store.save(-1001, &cfg, 101)?;
        f.app.update(&rich, 101).await?;
        let edits = f.events_in("editMessageText", -1009);
        if matches!(mode, "changed" | "relinked") {
            assert!(edits.is_empty());
            continue;
        }
        assert_eq!(edits.len(), 1, "{mode}");
        let body = text(&edits[0]["text"]);
        assert!(
            !body.contains("Конференция") && !body.contains("PrivateInvite"),
            "{body}"
        );
        if mode != "untrusted" {
            assert!(!body.contains("[53]"));
        }
        assert!(body.contains(match mode {
            "folder" => "Через папку чатов",
            "request" => "Вступление по заявке",
            _ => "По пригласительной ссылке",
        }));
    }
    Ok(())
}

#[path = "sender_tests.rs"]
mod sender_tests;

fn signed_command(command: &str) -> Value {
    json!({"chat":chat_info(-1001),"message_id":19,"sender_chat":chat_info(-1001),
        "from":{"id":1087968824,"is_bot":true},"date":100,"author_signature":"Дежурный","text":command})
}
fn anonymous_record() -> Value {
    json!({"status":"administrator","user":{"id":87654321,"first_name":"Не показывать"},"is_anonymous":true,
        "custom_title":"Дежурный","can_restrict_members":true,"can_delete_messages":false,
        "can_promote_members":false,"can_pin_messages":true})
}

#[tokio::test]
async fn unique_titles_use_real_rights_without_recording_the_person_behind_the_title() -> Result<()>
{
    let mut f = Fixture::new()?;
    f.log_channel();
    let live = f.track_target(87654321);
    *live.borrow_mut() = anonymous_record();
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method == "getChatAdministrators" && body["chat_id"] == -1001 {
            assert_eq!(body["return_bots"], true);
            return Ok(json!([anonymous_record()]));
        }
        Ok(v)
    }));
    f.app.store.save(-1001,&json!({"anonDelete":true,"anonPromote":true,"logChat":-1009,"logLinkedBy":10,"logLink":"first"}),99)?;
    f.app
        .update(&json!({"message":signed_command("/warn 42 порядок")}), 100)
        .await?;
    let records = f.app.store.warning_list(-1001, 42)?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["moderator"], -1001);
    assert!(f.app.store.member(-1001, 87654321)?.is_null());
    let mut msg = signed_command("/delban");
    msg["reply_to_message"] = json!({"message_id":16,"from":{"id":42}});
    f.app.update(&json!({"message":msg}), 102).await?;
    msg["text"] = json!("/del");
    f.app.update(&json!({"message":msg}), 103).await?;
    assert!(f.requests("deleteMessage").is_empty() && f.requests("banChatMember").is_empty());
    msg["text"] = json!("/pin");
    f.app.update(&json!({"message":msg}), 104).await?;
    assert_eq!(f.requests("pinChatMessage").len(), 1);
    f.app
        .update(&json!({"message":signed_command("/mod 42")}), 105)
        .await?;
    assert_ne!(f.app.store.member(-1001, 42)?["role"], "moderator");
    live.borrow_mut()["can_restrict_members"] = json!(false);
    f.app
        .update(&json!({"message":signed_command("/ban 42")}), 106)
        .await?;
    assert!(f.requests("banChatMember").is_empty());
    live.borrow_mut()["custom_title"] = json!("Другая подпись");
    f.app.update(&json!({"message":msg}), 107).await?;
    assert_eq!(f.requests("pinChatMessage").len(), 1);
    let logged = f.events_in("sendMessage", -1009);
    assert_eq!(logged.len(), 1);
    for (_, v) in f
        .calls
        .borrow()
        .iter()
        .filter(|(k, _)| k.starts_with("send") || k.starts_with("edit"))
    {
        let shown = v.to_string();
        assert!(
            !shown.contains("87654321")
                && !shown.contains("Не показывать")
                && !shown.contains("Дежурный")
        );
    }
    Ok(())
}

#[tokio::test]
async fn duplicate_anonymous_titles_use_only_founder_defaults_and_forwards_get_no_rights()
-> Result<()> {
    let mut f = Fixture::new()?;
    let root = f.track_target(22);
    root.borrow_mut()["status"] = json!("creator");
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        if method == "getChatAdministrators" {
            let mut other = anonymous_record();
            other["user"]["id"] = json!(23);
            return Ok(json!([anonymous_record(), other]));
        }
        base(method, body)
    }));
    let update = json!({"message":signed_command("/warn 42")});
    f.click(10, 10, "t:-1001:anonBan").await?;
    assert_ne!(f.app.config(-1001)?["anonBan"], true);
    f.app.update(&update, 100).await?;
    assert!(f.app.store.warning_list(-1001, 42)?.is_empty());
    f.click(22, 22, "t:-1001:anonBan").await?;
    assert_eq!(f.app.config(-1001)?["anonBan"], true);
    f.app.update(&update, 101).await?;
    for (field, val) in [
        ("forward_origin", json!({})),
        ("forward_date", json!(99)),
        ("via_bot", json!({"id":33})),
        ("edit_date", json!(101)),
        ("sender_business_bot", json!({"id":21})),
        ("sender_chat", json!({"id":-1001,"type":"channel"})),
    ] {
        let mut bad = update.clone();
        bad["message"][field] = val;
        f.app.update(&bad, 103).await?;
    }
    assert_eq!(f.app.store.warning_list(-1001, 42)?.len(), 1);
    assert!(
        !f.requests("getChatMember")
            .iter()
            .any(|b| b["user_id"] == 87654321 || b["user_id"] == 23)
    );
    Ok(())
}

#[path = "instant_tests.rs"]
mod instant_tests;

#[tokio::test]
async fn the_guard_clock_drains_independent_requests_before_shutdown_and_keeps_retries()
-> Result<()> {
    let mut f = Fixture::new()?;
    let now = Utc::now().timestamp();
    let (signal, stop) = Stop::channel();
    let key = |id: i64| format!("captcha:-1001:{id}");
    let cfg = json!({"botGuard":true,"guardRules":true,"guardPenalty":"decline"});
    f.app.store.save(-1001, &cfg, now - 30)?;
    for id in 50..=68 {
        let at = if id == 68 { now + 120 } else { now };
        f.app.store.put(&key(id),&json!({"chat":chat_info(-1001),"user":{"id":id},
            "nonce":format!("ticket{id}"),"request":true,"guard":true,"expires":at,"query":format!("q{id}")}),at)?;
    }
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method == "answerChatJoinRequestQuery" {
            let _ = signal.send(true);
            if body["chat_join_request_query_id"] == "q53" {
                return Api::decode(
                    method,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":45}}),
                );
            }
        }
        Ok(v)
    }));
    time::timeout(Duration::from_secs(2), f.app.challenge_timers(&stop)).await??;
    assert_eq!(f.requests("answerChatJoinRequestQuery").len(), 18);
    assert!(f.app.store.due("captcha:", now + 44)?.is_empty());
    assert_eq!(f.app.store.due("captcha:", now + 49)?[0].0, key(53));
    assert!(f.app.store.get(&key(68), now)?.is_object());
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn advanced_word_commands_match_once_and_can_remove_legacy_entries() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"words":"warn","words2":"warn","flood":"off","bannedWords":["цена &&"]}),
        90,
    )?;
    f.message(-1001, 10, 1, "/bdel цена &&").await?;
    assert_eq!(f.app.config(-1001)?["bannedWords"], json!([]));
    f.message(-1001, 10, 2, "/badd \"Привет, бот\", приз && бонус")
        .await?;
    f.message(-1001, 10, 3, "/b2add вы(*)рыш").await?;
    f.message(-1001, 42, 4, "Ну привет, бот").await?;
    f.message(-1001, 42, 5, "приз").await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 0);
    f.message(-1001, 42, 6, "бонус за выигрыш и приз").await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 1);
    f.message(-1001, 42, 7, "Привет, БОТ").await?;
    assert_eq!(f.app.store.member(-1001, 42)?["warns"], 2);
    f.message(-1001, 10, 8, "/bdel \"привет, бот\", приз && бонус")
        .await?;
    f.message(-1001, 10, 9, "/b2del Вы(*)рыш").await?;
    for field in ["bannedWords", "bannedWords2"] {
        assert_eq!(f.app.config(-1001)?[field], json!([]));
    }
    Ok(())
}

#[path = "catalog_tests.rs"]
mod catalog_tests;
#[path = "notice_tests.rs"]
mod notice_tests;
#[path = "protection_tests.rs"]
mod protection_tests;
#[path = "warning_list_tests.rs"]
mod warning_list_tests;

#[tokio::test]
async fn night_menu_saves_both_hours_and_notifies_the_default_topic_once() -> Result<()> {
    let f = Fixture::new()?;
    let group = -1001;
    let key = "night:-1001";
    f.app
        .store
        .save(group, &json!({"timezone":0, "defaultTopic":22}), 10)?;
    f.click(10, 10, "t:-1001:night.media").await?;
    assert_eq!(f.app.config(group)?["nightEnd"], "09:00");
    let initial = f.app.store.get(key, 0)?;
    // The test starts just after midnight. The previous night ends at 09:00.
    assert_eq!(initial["at"], 9 * 3600);
    f.click(10, 10, "s:-1001:night_end_1").await?;
    assert_eq!(initial, f.app.store.get(key, 0)?);
    f.click(10, 10, "t:-1001:nightPair.1_2").await?;
    f.click(10, 10, "t:-1001:nightSet.31").await?;
    let plan = f.app.store.get(key, 0)?;
    assert_eq!(plan["at"], 3600);
    let cfg = f.app.config(group)?;
    assert_eq!(cfg["nightDays"], 31);
    assert_eq!(cfg["nightStart"], "01:00");
    assert_eq!(cfg["nightEnd"], "02:00");
    f.app.store.cleanup(3604)?;
    f.app.schedule_repeats(group, &cfg, 3604)?;
    assert_eq!(f.app.store.get(key, 0)?, plan);
    for t in [3604, 3605, 7199, 7200, 7201] {
        f.app.sweep_night(t).await?;
    }
    let posts = f.events_in("sendMessage", group);
    assert_eq!(posts.len(), 2);
    assert!(text(&posts[0]["text"]).contains("До 02:00"));
    assert!(text(&posts[0]["text"]).contains("текстом"));
    assert!(text(&posts[1]["text"]).contains("закончился"));
    for p in posts {
        assert_eq!(p["message_thread_id"], 22);
        assert_eq!(p["disable_notification"], true);
    }
    assert_eq!(f.app.store.get(key, 0)?["at"], 86400 + 3600);
    f.app.stop_repeats(group, 7210)?;
    assert!(f.app.store.get(key, 0)?.is_null());
    assert_eq!(f.app.config(group)?["nightNotices"], false);
    Ok(())
}

#[tokio::test]
async fn night_schedule_preserves_old_groups_and_skips_outdated_posts() -> Result<()> {
    let f = Fixture::new()?;
    let g = -1001;
    let key = "night:-1001";
    f.app
        .store
        .save(g, &json!({"night":"delete","timezone":0}), 1)?;
    let mut cfg = f.app.config(g)?;
    assert_eq!(cfg["nightNotices"], false);
    assert_eq!(cfg["nightEnd"], "07:00");
    f.app.schedule_repeats(g, &cfg, 10)?;
    assert!(f.app.store.get(key, 0)?.is_null());
    cfg["nightNotices"] = json!(true);
    f.app.store.save(g, &cfg, 10)?;
    f.app.schedule_repeats(g, &cfg, 10)?;
    f.app.sweep_night(7 * 3600 + 301).await?;
    assert!(f.events_in("sendMessage", g).is_empty());
    assert_eq!(f.app.store.get(key, 0)?["at"], 23 * 3600);
    cfg["nightStart"] = json!("23:45");
    f.app.store.save(g, &cfg, 65000)?;
    f.app.sweep_night(23 * 3600).await?;
    assert!(f.events_in("sendMessage", g).is_empty());
    assert_eq!(f.app.store.get(key, 0)?["at"], 23 * 3600 + 45 * 60);
    cfg["night"] = json!("off");
    f.app.store.save(g, &cfg, 83000)?;
    f.app.sweep_night(23 * 3600 + 45 * 60).await?;
    assert!(f.events_in("sendMessage", g).is_empty());
    assert!(f.app.store.get(key, 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn night_notices_retry_rate_limits_but_never_repeat_an_uncertain_send() -> Result<()> {
    for code in [429, 500] {
        let mut f = Fixture::new()?;
        let base = f.app.api.mock.take().unwrap();
        let first = Cell::new(true);
        f.app.api.mock = Some(Box::new(move |method, b| {
            let value = base(method, b)?;
            if method == "sendMessage" && first.replace(false) {
                return Api::decode(
                    method,
                    json!({"ok":false,"error_code":code,"parameters":{"retry_after":40}}),
                );
            }
            Ok(value)
        }));
        let cfg = json!({"night":"delete","nightNotices":true,"timezone":0,"nightStart":"01:00","nightEnd":"02:00"});
        f.app.store.save(-1001, &cfg, 1)?;
        f.app.schedule_repeats(-1001, &cfg, 10)?;
        f.app.sweep_night(3600).await?;
        f.app.schedule_repeats(-1001, &cfg, 3610)?;
        f.app.sweep_night(3639).await?;
        assert_eq!(f.requests("sendMessage").len(), 1);
        f.app.sweep_night(3640).await?;
        assert_eq!(
            f.requests("sendMessage").len(),
            if code == 429 { 2 } else { 1 }
        );
        assert_eq!(f.app.store.get("night:-1001", 0)?["at"], 7200);
    }
    Ok(())
}

#[tokio::test]
async fn timezone_editor_uses_a_private_pin_without_storing_coordinates() -> Result<()> {
    let f = Fixture::new()?;
    let group = -1001;
    let key = panel::pending(10, 10);
    f.click(10, 10, "e:-1001:timezone").await?;
    let prompt = f.requests("sendMessage").pop().unwrap();
    assert_eq!(
        prompt["reply_markup"]["keyboard"][0][0]["request_location"],
        true
    );
    let mark = json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":21,"date":100,
        "location":{"latitude":27.71723,"longitude":85.32417}}});
    f.app.update(&mark, 100).await?;
    let cfg = f.app.store.config(group)?;
    assert_eq!(cfg["timezoneName"], "Asia/Kathmandu");
    assert!(f.app.store.get(&key, 101)?.is_null());
    let sent = f.requests("sendMessage");
    assert_eq!(sent[1]["reply_markup"]["remove_keyboard"], true);
    assert!(text(&sent[2]["text"]).contains("Asia/Kathmandu"));
    for v in ["27.71723", "85.32417", "latitude", "longitude"] {
        assert!(!cfg.to_string().contains(v));
        assert!(!json!(sent).to_string().contains(v));
    }
    f.click(10, 10, "e:-1001:timezone").await?;
    f.message(10, 10, 22, "/cancel").await?;
    assert_eq!(
        f.requests("sendMessage").last().unwrap()["reply_markup"]["remove_keyboard"],
        true
    );
    assert!(f.app.store.get(&key, 0)?.is_null());
    f.click(10, 10, "e:-1001:timezone").await?;
    f.click(10, 10, "s:-1001:main").await?;
    assert_eq!(
        f.requests("sendMessage").last().unwrap()["reply_markup"]["remove_keyboard"],
        true
    );
    assert!(f.app.store.get(&key, 0)?.is_null());
    f.click(-1001, 10, "e:-1001:timezone").await?;
    let prompt = f.requests("sendMessage").pop().unwrap();
    assert_eq!(prompt["reply_markup"]["force_reply"], true);
    assert!(!prompt.to_string().contains("request_location"));
    let mut group_pin = mark["message"].clone();
    group_pin["chat"] = chat_info(group);
    group_pin["reply_to_message"] = json!({"message_id":88});
    group_pin["location"] = json!({"latitude":51.5,"longitude":-0.1});
    assert!(!f.app.editing(&group_pin, 100).await?);
    assert_eq!(f.app.store.config(group)?, cfg);
    Ok(())
}

#[tokio::test]
async fn city_suggestions_require_the_same_message_and_current_rights() -> Result<()> {
    let f = Fixture::new()?;
    let key = panel::pending(10, 10);
    f.click(10, 10, "e:-1001:timezone").await?;
    f.message(10, 10, 33, "Москва").await?;
    let state = f.app.store.get(&key, 100)?;
    assert_eq!(state["selection"], 88);
    assert!(!state.to_string().contains("Москва"));
    let i = state["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .position(|v| v == "Europe/Moscow")
        .unwrap();
    let data = format!("zone:-1001:{i}");
    let q = json!({"from":{"id":10},"data":data,"message":{"chat":chat_info(10),"from":{"id":999},"message_id":89}});
    assert!(f.app.callback(&q, 100).await.is_err());
    f.admin.set(false);
    f.click(10, 10, &data).await?;
    assert!(f.app.store.config(-1001)?["timezoneName"].is_null());
    f.admin.set(true);
    f.click(10, 10, &data).await?;
    assert_eq!(f.app.config(-1001)?["timezoneName"], "Europe/Moscow");
    assert!(f.app.store.get(&key, 0)?.is_null());
    f.click(10, 10, "e:-1001:timezone").await?;
    f.message(10, 10, 34, "UTC+5:30").await?;
    f.click(10, 10, &data).await?;
    let cfg = f.app.config(-1001)?;
    assert!(cfg["timezoneName"].is_null());
    assert_eq!(cfg["timezoneMinutes"], 330);
    assert!(moderation::timestamp(0, &cfg).contains("05:30"));
    Ok(())
}

#[tokio::test]
async fn new_zone_rebuilds_both_night_and_publication_schedules() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(-1001,&json!({"nightStart":"12:30","nightEnd":"18:00","night":"media","nightNotices":true,"timezone":0,
        "repeatMinutes":1,"repeatText":"Hi","repeatEnabled1":true,"repeatWindow1":"12:30–18:00"}),1)?;
    f.app.schedule_repeats(-1001, &f.app.config(-1001)?, 100)?;
    let first = 12 * 3600 + 1800;
    assert_eq!(f.app.store.get("night:-1001", 0)?["at"], first);
    assert_eq!(f.app.store.due("repeat:", first)?[0].1["next"], first);
    f.click(10, 10, "e:-1001:timezone").await?;
    f.message(10, 10, 91, "+05:30").await?;
    assert_eq!(f.app.store.get("night:-1001", 0)?["at"], 7 * 3600);
    assert_eq!(f.app.store.due("repeat:", first)?[0].1["next"], 7 * 3600);
    Ok(())
}

#[tokio::test]
async fn a_channel_exception_requires_a_real_forward_and_private_confirmation() -> Result<()> {
    let f = Fixture::new()?;
    let group = -1001;
    f.app.store.save(group, &json!({"forward":"delete"}), 1)?;
    let channel = json!({"type":"channel","id":-100700,"title":"СМИ <&>","username":"news"});
    let post = json!({"message":{"from":{"id":10},"chat":chat_info(10),"message_id":4,"date":100,
        "forward_origin":{"type":"channel","chat":channel},"caption":"Не сохранять текст","photo":[{"file_id":"data"}]}});
    let key = panel::pending(10, 10);
    let page = panel::view(&chat_info(group), &f.app.config(group)?, "action_forward");
    let open = callback_for(&page, "🔖 Исключения · 0");
    f.click(group, 10, &open).await?;
    let menu = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(menu["protect_content"], true);
    assert!(f.events_in("sendMessage", group).is_empty());
    let add = callback_for(&menu, "＋ Добавить источник");
    f.click(10, 10, &add).await?;
    f.message(10, 10, 3, "@news").await?;
    assert!(f.app.store.get(&key, 100)?["entries"].is_null());
    f.app.update(&post, 100).await?;
    let review = f.requests("sendMessage").pop().unwrap();
    assert!(text(&review["text"]).contains("СМИ &lt;&amp;&gt;"));
    assert!(!review.to_string().contains("Не сохранять"));
    assert!(
        !f.app
            .store
            .get(&key, 100)?
            .to_string()
            .contains("Не сохранять")
    );
    let allow = callback_for(&review, "Разрешить");
    f.click(42, 42, &allow).await?;
    f.admin.set(false);
    f.click(10, 10, &allow).await?;
    assert!(f.app.store.config(group)?["trustedForwards"].is_null());
    f.admin.set(true);
    f.click(10, 10, &allow).await?;
    assert!(f.app.store.get(&key, 0)?.is_null());
    let cfg = f.app.store.config(group)?;
    assert_eq!(cfg["trustedForwards"]["-100700"]["title"], "СМИ <&>");
    assert!(!cfg.to_string().contains("Не сохранять"));
    let menu = f.requests("editMessageText").pop().unwrap();
    let remove = callback_for(&menu, "✕ СМИ <&>");
    assert!(remove.len() <= 64);
    f.click(10, 10, &remove).await?;
    assert!(f.app.store.config(group)?["trustedForwards"]["-100700"].is_null());
    f.click(10, 10, &allow).await?;
    assert!(f.app.store.config(group)?["trustedForwards"]["-100700"].is_null());
    f.click(10, 10, &add).await?;
    f.app.update(&post, 103).await?;
    let allow2 = callback_for(f.requests("sendMessage").last().unwrap(), "Разрешить");
    assert_ne!(allow, allow2);
    f.click(10, 10, &allow2).await?;
    f.click(10, 10, &remove).await?;
    assert!(f.app.store.config(group)?["trustedForwards"]["-100700"].is_object());
    Ok(())
}

#[tokio::test]
async fn forwarded_commands_are_data_in_the_channel_editor_even_in_an_album() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "trust:-1001:add").await?;
    let post = json!({"message":{"from":{"id":10},"chat":chat_info(10),"message_id":4,"date":100,"media_group_id":"photos",
        "forward_origin":{"type":"channel","chat":{"type":"channel","id":-100700,"title":"Канал"}},"text":"/blacklist"}});
    f.app.update(&post, 101).await?;
    f.app.update(&post, 102).await?;
    assert_eq!(f.requests("sendMessage").len(), 2);
    let preview = f.requests("sendMessage").pop().unwrap();
    let allow = callback_for(&preview, "Разрешить");
    let q = json!({"id":"q","from":{"id":10},"data":allow,
        "message":{"from":{"id":999},"chat":chat_info(10),"message_id":89}});
    assert!(f.app.callback(&q, 102).await.is_err());
    let mut q = q;
    q["message"]["message_id"] = json!(88);
    assert!(f.app.callback(&q, 300).await.is_err());
    assert!(f.app.store.config(-1001)?["trustedForwards"].is_null());
    Ok(())
}

#[test]
fn only_the_forward_filter_honours_a_trusted_numeric_channel_id() {
    let cfg = json!({"forward":"ban","trustedForwards":{"-100500":{"title":"Новости","revision":"v1"}},
        "links":"warn","words":"delete","bannedWords":["spam"],"channel":"ban"});
    let channel = json!({"type":"channel","id":-100500,"title":"Новое имя","username":"new_name"});
    let hit = |m: Value| tgmoderator::engine::evaluate(&json!({"message":m,"config":cfg}));
    for mut m in [
        json!({"forward_origin":{"type":"channel","chat":channel}}),
        json!({"forward_origin":{"type":"chat","sender_chat":channel}}),
        json!({"forward_from_chat":channel}),
    ] {
        assert!(hit(m.clone()).is_null(), "{m}");
        m["caption"] = json!("spam");
        assert_eq!(hit(m.clone())["rule"], "words");
        m["caption"] = json!("https://example.com");
        assert_eq!(hit(m)["rule"], "links");
    }
    for m in [
        json!({"forward_origin":{"type":"channel","chat":{"id":-100501,"type":"channel","title":"Новости","username":"new_name"}}}),
        json!({"forward_origin":{"type":"hidden_user","sender_user_name":"Новости"},"forward_from_chat":channel}),
        json!({"forward_origin":{"type":"chat","sender_chat":{"id":-100500,"type":"supergroup"}}}),
        json!({"forward_origin":{"type":"user","sender_user":{"id":100500}}}),
        json!({"forward_origin":{"type":"channel"},"reply_to_message":{"forward_origin":{"type":"channel","chat":channel}}}),
    ] {
        assert_eq!(hit(m)["rule"], "forward");
    }
    assert_eq!(hit(json!({"sender_chat":channel}))["rule"], "channel");
}

#[tokio::test]
async fn forwarded_moderation_commands_cannot_use_the_senders_permissions() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"magicOn":true,"magic":{"sticker":"/ban 42"},"forward":"delete",
        "trustedForwards":{"-100500":{"title":"Канал","revision":"rev"}}}),
        1,
    )?;
    for (pos,mut m) in [
        json!({"forward_origin":{"type":"channel","chat":{"id":-100500,"type":"channel"}},"text":"/ban 42"}),
        json!({"forward_origin":{"type":"hidden_user","sender_user_name":"Owner"},"text":"/silence"}),
        json!({"forward_from_chat":{"id":-100500,"type":"channel"},"sticker":{"file_unique_id":"sticker"}}),
        json!({"forward_date":1,"text":"/mute 42"}),
        json!({"forward_from":{"id":22},"text":"/warn 42"}),
    ].into_iter().enumerate() {
        m["chat"]=chat_info(-1001);
        m["from"]=json!({"id":10,"first_name":"Администратор"});
        m["message_id"]=json!(pos+10);
        m["date"]=json!(100+pos);
        f.app.update(&json!({"message":m}),100+pos as i64).await?;
    }
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(f.requests("deleteMessage").is_empty());
    assert!(!crate::group_modes::quiet(&f.app.config(-1001)?, 110));
    f.message(-1001, 10, 35, "/ban 42").await?;
    assert_eq!(f.requests("banChatMember").len(), 1);
    Ok(())
}

#[tokio::test]
async fn spam_checks_only_confirmed_public_handles_and_reuses_telegram_answers() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, b| {
        let result = base(method, b)?;
        if method == "getChat" {
            return match text(&b["chat_id"]) {
                "@news" => Ok(json!({"type":"channel","id":-100611,"username":"News"})),
                "@alias" => Ok(
                    json!({"type":"supergroup","id":-1001,"username":"Example","active_usernames":["alias"]}),
                ),
                "@friend" => Api::decode(method, json!({"ok":false,"error_code":400})),
                "@private" => Ok(json!({"type":"private","id":66,"username":"private"})),
                "@renamed" => Ok(json!({"type":"channel","id":-100700,"username":"Other"})),
                "@telegram" => {
                    Ok(json!({"type":"channel","id":-1001005640892_i64,"username":"Telegram"}))
                }
                "@botnews" => {
                    Ok(json!({"type":"channel","id":-1009999999_i64,"username":"BotNews"}))
                }
                _ => Ok(result),
            };
        }
        Ok(result)
    }));
    let config = json!({"telegram":"off","telegramDelete":true,"telegramNames":true,"sharedTelegram":true,"allowedLinks":["t.me/SafeChannel"],"flood":"off"});
    f.app.store.save(-1001, &config, 90)?;
    for (i, t) in [
        "@Friend",
        "@alias",
        "@Private",
        "@Renamed",
        "@SafeChannel",
        "@NEWS",
        "@news",
        "t.me/telegram/28",
        "@Telegram",
        "t.me/BotNews/1",
    ]
    .into_iter()
    .enumerate()
    {
        f.message(-1001, 42, 10 + i as i64, t).await?;
    }
    let ids = f
        .requests("deleteMessage")
        .iter()
        .map(|m| num(&m["message_id"]))
        .collect::<Vec<_>>();
    assert_eq!(ids, [15, 16, 19]);
    let lookups = f.requests("getChat");
    assert_eq!(
        lookups.iter().filter(|e| e["chat_id"] == "@news").count(),
        1
    );
    assert_eq!(
        lookups
            .iter()
            .filter(|e| e["chat_id"] == "@telegram")
            .count(),
        1
    );
    assert!(!lookups.iter().any(|e| e["chat_id"] == "@safechannel"));
    Ok(())
}

#[tokio::test]
async fn own_invitations_are_group_local_and_expired_links_are_rechecked() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, b| {
        let mut result = base(method, b)?;
        if method == "getChat" && b["chat_id"] == -1001 {
            result["invite_link"] = json!("https://t.me/+PrimaryKey");
        }
        Ok(result)
    }));
    for group in [-1001, -1002] {
        f.app
            .store
            .save(group, &json!({"telegram":"delete","flood":"off"}), 50)?;
    }
    let invite = json!({"phase":"live","url":"https://t.me/+GroupSecret"});
    f.app.store.put("invite:-1001:49", &invite, 101)?;
    for (i, t) in [
        "t.me/+GroupSecret",
        "t.me/joinchat/GroupSecret",
        "tg://join?invite=PrimaryKey",
        "t.me/+PrimaryKey",
        "t.me/+primarykey",
        "t.me/+OtherInvite",
    ]
    .into_iter()
    .enumerate()
    {
        f.message(-1001, 42, i as i64 + 10, t).await?;
    }
    f.message(-1002, 42, 21, "t.me/+GroupSecret").await?;
    assert_eq!(f.events_in("getChat", -1001).len(), 1);
    assert!(
        !f.app
            .store
            .get("primary-invite:-1001", 100)?
            .to_string()
            .contains("PrimaryKey")
    );
    assert_eq!(f.events_in("deleteMessage", -1002).len(), 1);
    f.app.update(&json!({"edited_message":{"chat":chat_info(-1001),"from":{"id":42},"message_id":60,"date":100,"text":"t.me/+GroupSecret"}}),102).await?;
    assert_eq!(
        f.events_in("deleteMessage", -1001)
            .iter()
            .map(|b| num(&b["message_id"]))
            .collect::<Vec<_>>(),
        [14, 15, 60]
    );
    Ok(())
}

#[tokio::test]
async fn the_link_editor_keeps_private_exceptions_out_of_the_group_and_rechecks_access()
-> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(-1001,&json!({"allowedLinks":["t.me/+KeepPrivate"],"links":"warn","telegram":"mute","keepMessages":false}),90)?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["linksDelete"], true);
    assert_eq!(cfg["telegramDelete"], true);
    assert_eq!(cfg["telegramBots"], true);
    f.click(-1001, 10, "s:-1001:allow_telegram").await?;
    let list = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(list["protect_content"], true);
    assert!(text(&list["text"]).contains("KeepPrivate"));
    assert!(f.events_in("sendMessage", -1001).is_empty());
    let add = callback_for(&list, "＋ Добавить");
    f.click(10, 10, &add).await?;
    f.admin.set(false);
    let m = json!({"chat":chat_info(10),"from":{"id":10},"text":"@Foreign","message_id":3});
    assert!(f.app.editing(&m, 101).await.is_err());
    assert_eq!(
        f.app.config(-1001)?["allowedLinks"],
        json!(["t.me/+KeepPrivate"])
    );
    f.admin.set(true);
    f.message(10, 10, 4, "@Foreign").await?;
    assert_eq!(
        f.app.config(-1001)?["allowedLinks"],
        json!(["t.me/+KeepPrivate", "t.me/foreign"])
    );
    f.click(10, 10, "t:-1001:sharedTelegram.on").await?;
    assert_eq!(f.app.config(-1001)?["sharedTelegram"], true);
    f.click(10, 10, "t:-1001:telegramDelete").await?;
    assert_eq!(f.app.config(-1001)?["telegramDelete"], false);
    assert_eq!(f.app.config(-1001)?["telegram"], "mute");
    Ok(())
}

impl Fixture {
    // Public addresses can be transferred without changing the new chat's
    // display name. Model both a username change and duplicate addresses.
    fn source_directory(&mut self) -> Rc<Cell<i64>> {
        let id = Rc::new(Cell::new(-100900));
        let current = id.clone();
        let base = self.app.api.mock.take().unwrap();
        self.app.api.mock = Some(Box::new(move |method, body| {
            let fallback = base(method, body)?;
            if method == "getChat" {
                match text(&body["chat_id"]) {
                    "@channel_one" => {
                        return Ok(
                            json!({"type":"channel","id":current.get(),"title":"Канал <1>","username":"Channel_one"}),
                        );
                    }
                    "@group_two" => {
                        return Ok(
                            json!({"type":"supergroup","id":-100800,"title":"Группа & обсуждение","username":"new_group","active_usernames":["new_group","Group_two"]}),
                        );
                    }
                    "@pretend" => {
                        return Ok(
                            json!({"type":"private","id":41,"username":"pretend","first_name":"Не добавлять"}),
                        );
                    }
                    _ => {}
                }
            }
            Ok(fallback)
        }));
        id
    }
}

#[tokio::test]
async fn source_list_checks_public_address_and_requires_an_atomic_confirmation() -> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.source_directory();
    let group = -1001;
    let key = panel::pending(10, 10);
    f.click(10, 10, "trust:-1001:q.add").await?;
    for (i, s) in [
        "@channel_one\n@pretend",
        "@channel_one https://example.org",
        "https://t.me/+PrivateInvite",
        "@one @two @three @four @five @six @seven @eight @nine",
    ]
    .into_iter()
    .enumerate()
    {
        f.message(10, 10, 101 + i as i64, s).await?;
        assert!(f.app.store.get(&key, 100)?["entries"].is_null());
        assert!(f.app.store.config(group)?["trustedQuotes"].is_null());
    }
    f.message(
        10,
        10,
        110,
        "@Channel_One, t.me/s/Group_Two/79\nhttps://t.me/Channel_One/3",
    )
    .await?;
    assert_eq!(
        f.app.store.get(&key, 100)?["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let menu = f.requests("sendMessage").pop().unwrap();
    assert!(text(&menu["text"]).contains("Канал &lt;1&gt;"));
    assert!(text(&menu["text"]).contains("Группа &amp; обсуждение"));
    assert!(text(&menu["text"]).contains("t.me/group_two"));
    assert_eq!(menu["protect_content"], true);
    let accept = callback_for(&menu, "Разрешить ссылки, пересылки и цитаты");
    owner.set(-100901);
    f.click(10, 10, &accept).await?;
    for k in ["trustedQuotes", "trustedForwards", "allowedLinks"] {
        assert!(f.app.store.config(group)?[k].is_null(), "{k}");
    }
    assert!(f.app.store.get(&key, 100)?["entries"].is_array());
    owner.set(-100900);
    f.click(10, 10, &accept.replace(":q.", ":")).await?;
    assert!(f.app.store.config(group)?["trustedForwards"].is_null());
    f.click(10, 10, &accept).await?;
    assert!(f.app.store.get(&key, 100)?.is_null());
    let saved = f.app.store.config(group)?;
    for k in ["trustedQuotes", "trustedForwards"] {
        assert_eq!(saved[k]["-100900"]["kind"], "channel");
        assert_eq!(saved[k]["-100800"]["kind"], "group");
        assert_eq!(saved[k].as_object().unwrap().len(), 2);
    }
    assert_eq!(
        saved["allowedLinks"],
        json!(["t.me/channel_one", "t.me/group_two"])
    );
    assert!(f.app.store.config(-1002)?["trustedQuotes"].is_null());
    let menu = f.requests("editMessageText").pop().unwrap();
    let remove = callback_for(&menu, "✕ Канал <1>");
    f.click(10, 10, &remove).await?;
    let saved = f.app.store.config(group)?;
    assert!(saved["trustedQuotes"]["-100900"].is_null());
    assert!(saved["trustedForwards"]["-100900"].is_object());
    assert_eq!(saved["allowedLinks"].as_array().unwrap().len(), 2);
    f.click(10, 10, &accept).await?;
    assert!(f.app.store.config(group)?["trustedQuotes"]["-100900"].is_null());
    Ok(())
}

#[tokio::test]
async fn a_forward_in_the_link_editor_proposes_only_the_origin_and_can_be_cancelled() -> Result<()>
{
    let mut f = Fixture::new()?;
    let _ = f.source_directory();
    let group = -1001;
    let enter = "e:-1001:allow_telegram_add";
    let key = panel::pending(10, 10);
    let post = json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":112,"date":100,
        "forward_origin":{"type":"channel","chat":{"id":-100900,"type":"channel","username":"channel_one","title":"Новости"}},"text":"/ban 42 https://t.me/some_ad"}});
    f.click(10, 10, enter).await?;
    f.app.update(&post, 100).await?;
    let proposal = f.requests("sendMessage").pop().unwrap();
    assert!(text(&proposal["text"]).contains("t.me/channel_one"));
    assert!(!proposal.to_string().contains("some_ad"));
    let cancel = callback_for(&proposal, "Отмена");
    let accept = callback_for(&proposal, "Разрешить");
    f.click(10, 10, &cancel).await?;
    f.click(10, 10, &accept).await?;
    assert!(f.app.store.get(&key, 100)?.is_null());
    assert!(f.app.store.config(group)?["allowedLinks"].is_null());
    f.click(10, 10, enter).await?;
    f.app.update(&post, 100).await?;
    let allow = callback_for(&f.requests("sendMessage").pop().unwrap(), "Разрешить");
    f.click(10, 10, &allow).await?;
    let saved = f.app.store.config(group)?;
    assert_eq!(saved["allowedLinks"], json!(["t.me/channel_one"]));
    assert!(saved["trustedForwards"].is_null());
    assert!(saved["trustedQuotes"].is_null());
    assert!(f.requests("banChatMember").is_empty());
    assert!(!saved.to_string().contains("some_ad"));
    Ok(())
}

#[tokio::test]
async fn quote_screen_checks_authority_and_keeps_other_checks_enabled_for_an_exception()
-> Result<()> {
    let f = Fixture::new()?;
    let group = -1001;
    let cfg = json!({"quote":"off","links":"delete","quoteRules":{"group":{"action":"ban"}}});
    f.app.store.save(group, &cfg, 1)?;
    let menu = panel::view(&chat_info(group), &f.app.config(group)?, "quote:group");
    let open = callback_for(&menu, "🔖 Исключения · 0");
    f.click(group, 42, &open).await?;
    assert!(f.events_in("sendMessage", 42).is_empty());
    f.click(group, 10, &open).await?;
    let list = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(list["protect_content"], true);
    f.click(10, 10, &callback_for(&list, "＋ Добавить источник"))
        .await?;
    let other = json!({"id":-100500,"type":"supergroup","title":"Соседи"});
    f.app
        .update(
            &json!({"message":{"message_id":122,"from":{"id":10},"chat":chat_info(10),"date":100,
        "forward_origin":{"type":"chat","sender_chat":other},"text":"пост"}}),
            100,
        )
        .await?;
    let button = callback_for(
        &f.requests("sendMessage").pop().unwrap(),
        "Разрешить и пересылки, и цитаты",
    );
    f.click(10, 10, &button).await?;
    let cfg = f.app.store.config(group)?;
    assert_eq!(cfg["trustedQuotes"]["-100500"]["kind"], "group");
    assert_eq!(cfg["trustedForwards"]["-100500"]["kind"], "group");
    for (id, body) in [
        (125, "Мы встречаемся завтра"),
        (126, "Читайте https://example.org"),
    ] {
        f.app.update(&json!({"message":{"chat":chat_info(group),"from":{"id":42},"message_id":id,"date":100,
            "external_reply":{"chat":other,"origin":{"type":"user","sender_user":{"id":78}}},"text":body}}),100).await?;
    }
    assert!(f.requests("banChatMember").is_empty());
    assert_eq!(f.requests("deleteMessage").len(), 1);
    assert_eq!(f.requests("deleteMessage")[0]["message_id"], 126);
    Ok(())
}

#[tokio::test]
async fn flood_picker_applies_presets_retains_manual_input_and_limits_non_admins() -> Result<()> {
    let f = Fixture::new()?;
    f.message(-1001, 10, 1, "/antiflood").await?;
    let screen = f.requests("sendMessage").pop().unwrap();
    let number = callback_for(&screen, "Сообщения · 5");
    let time = callback_for(&screen, "Время · 3 сек.");
    for (open, key, n) in [(number, "floodLimit", 12), (time, "floodWindow", 15)] {
        f.click(-1001, 10, &open).await?;
        let menu = f.requests("editMessageText").pop().unwrap();
        let choice = callback_for(&menu, &n.to_string());
        f.click(-1001, 42, &choice).await?;
        assert_ne!(f.app.config(-1001)?[key], n);
        f.click(-1001, 10, &choice).await?;
        assert_eq!(f.app.config(-1001)?[key], n);
        assert!(settings::change(&f.app.config(-1001)?, &format!("{key}.300"), None).is_err());
        let manual = callback_for(&menu, "✏️ Ввести число");
        f.click(10, 10, &manual).await?;
        f.message(10, 10, n, "28").await?;
        assert_eq!(f.app.config(-1001)?[key], 28);
    }
    Ok(())
}

#[tokio::test]
async fn albums_count_once_without_bypassing_other_media_checks() -> Result<()> {
    let f = Fixture::new()?;
    for (group, merge) in [(-1001, true), (-1002, false)] {
        f.app.store.save(
            group,
            &json!({"floodLimit":3,"floodAlbums":merge,"words":"delete","bannedWords":["слово"]}),
            1,
        )?;
        for mid in 1..=5 {
            let album = if mid < 5 { "album-one" } else { "album-two" };
            let caption = if mid == 2 { "слово" } else { "" };
            f.app.update(&json!({"message":{"chat":chat_info(group),"from":{"id":42},"message_id":mid,"date":100,
                "photo":[{"file_unique_id":format!("pic{mid}")}],"caption":caption,"media_group_id":album}}),100).await?;
        }
        f.message(group, 42, 6, "Третье сообщение").await?;
    }
    let ids = |group| {
        f.events_in("deleteMessage", group)
            .iter()
            .map(|m| num(&m["message_id"]))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(-1001), [2, 6]);
    assert_eq!(ids(-1002), [2, 3, 4, 5, 6]);
    Ok(())
}

#[tokio::test]
async fn one_flood_penalty_per_window_still_removes_new_messages_and_checks_words() -> Result<()> {
    let f = Fixture::new()?;
    let group = -1001;
    f.app.store.save(
        group,
        &json!({"flood":"warn","floodDelete":true,"floodLimit":2,"floodWindow":3,
        "warnLimit":10,"words":"warn","bannedWords":["запрет"]}),
        1,
    )?;
    for mid in 1..=5 {
        f.message(group, 42, mid, "один").await?;
    }
    assert_eq!(f.app.store.member(group, 42)?["warns"], 1);
    assert_eq!(f.requests("deleteMessage").len(), 4);
    f.message(group, 42, 6, "запрет").await?;
    assert_eq!(f.app.store.member(group, 42)?["warns"], 2);
    for mid in 7..=9 {
        f.app.update(&json!({"message":{"chat":chat_info(group),"from":{"id":42},"message_id":mid,"date":103,"text":"новая серия"}}),103).await?;
    }
    assert_eq!(f.app.store.member(group, 42)?["warns"], 3);
    f.click(10, 10, "t:-1001:floodOnce").await?;
    for mid in 10..=11 {
        f.app.update(&json!({"message":{"chat":chat_info(group),"from":{"id":42},"message_id":mid,"date":103,"text":"ещё"}}),103).await?;
    }
    assert_eq!(f.app.store.member(group, 42)?["warns"], 5);
    Ok(())
}

#[test]
fn the_general_link_rule_keeps_legacy_scope_and_does_not_count_bare_mentions() -> Result<()> {
    let f = Fixture::new()?;
    for old in [
        json!({"links":"warn"}),
        json!({"linksDelete":true,"links":"off"}),
    ] {
        f.app.store.save(-1001, &old, 100)?;
        assert_eq!(f.app.config(-1001)?["linksAll"], false);
    }
    let fresh = f.app.config(-1002)?;
    assert_eq!(fresh["linksAll"], true);
    let mut cfg = settings::change(&fresh, "links.warn", None).unwrap().0;
    cfg["allowedLinks"] = json!(["t.me/allowed", "example.com"]);
    let hit = |cfg: &Value, body: &str| {
        tgmoderator::engine::evaluate(&json!({"config":cfg,
        "message":{"chat":{"id":-1002,"username":"home"},"text":body},"username":"SelfBot"}))
    };
    for allowed in [
        "@DifferentBot",
        "@news",
        "/start@otherBot",
        "t.me/home/100",
        "tg://resolve?domain=SelfBot",
        "example.com/news",
        "t.me/allowed/55",
    ] {
        assert!(hit(&cfg, allowed).is_null(), "{allowed}");
    }
    for blocked in [
        "t.me/ForeignBot",
        "tg://resolve?domain=ForeignBot",
        "t.me/other_channel",
        "t.me/+PrivateInvite",
        "other.org",
    ] {
        assert_eq!(hit(&cfg, blocked)["rule"], "links", "{blocked}");
    }
    cfg["telegram"] = json!("mute");
    assert_eq!(hit(&cfg, "t.me/foreign_chat")["rule"], "telegram");
    assert_eq!(hit(&cfg, "t.me/ForeignBot")["rule"], "links");
    let (cfg, page) = settings::change(&cfg, "linksAll", None).unwrap();
    assert_eq!(page, "action_links");
    assert!(hit(&cfg, "t.me/ForeignBot").is_null());
    assert_eq!(hit(&cfg, "other.org")["action"], "warn");
    Ok(())
}

#[tokio::test]
async fn profile_hint_reaches_only_the_member_and_never_acts_as_a_warning() -> Result<()> {
    let f = Fixture::new()?;
    let group = -1001;
    f.click(10, 10, "t:-1001:surname.hint").await?;
    assert_eq!(f.app.config(group)?["surname"], "hint");
    for id in 1..=2 {
        f.message(group, 42, id, "Здравствуйте").await?;
    }
    let hints = f.requests("sendMessage");
    assert_eq!(hints.len(), 1);
    assert_eq!(
        hints[0]["ephemeral_message_parameters"]["receiver_user_id"],
        42
    );
    assert!(text(&hints[0]["text"]).contains("Фамилия"));
    assert!(f.requests("deleteMessage").is_empty());
    assert_eq!(f.app.store.member(group, 42)?["warns"], 0);
    f.click(10, 10, "t:-1001:checkDelete").await?;
    f.message(group, 42, 3, "вторая попытка").await?;
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":group,"message_id":3})]
    );
    f.app.update(&json!({"message":{"chat":chat_info(group),"message_id":4,"from":{"id":42,"last_name":"А"},"date":110,"text":"готово"}}),110).await?;
    assert_eq!(f.requests("deleteMessage").len(), 1);
    assert_eq!(f.requests("sendMessage").len(), 1);
    f.app.update(&json!({"message":{"chat":chat_info(group),"message_id":5,"from":{"id":42},"date":400,"text":"ещё"}}),400).await?;
    assert_eq!(f.requests("sendMessage").len(), 2);
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn soft_profile_requirements_never_decline_an_applicant_or_replace_their_challenge()
-> Result<()> {
    let mut f = Fixture::new()?;
    let group = -1001;
    f.track_target(42);
    f.app.store.save(
        group,
        &json!({"surname":"hint","avatar":"hint","approval":"auto"}),
        10,
    )?;
    f.app.update(&json!({"chat_join_request":{"chat":chat_info(group),"from":{"id":42},"user_chat_id":42000,"date":95}}),100).await?;
    assert_eq!(f.requests("approveChatJoinRequest").len(), 1);
    assert!(f.requests("declineChatJoinRequest").is_empty());
    assert!(f.requests("sendMessage").is_empty());
    f.app.store.save(
        group,
        &json!({"surname":"hint","captcha":true,"captchaMode":"button"}),
        100,
    )?;
    f.join(group, 42, 12).await?;
    let sent = f.events_in("sendMessage", group);
    assert_eq!(
        sent.iter()
            .filter(|m| m["ephemeral_message_parameters"]["receiver_user_id"] == 42)
            .count(),
        1
    );
    assert!(
        sent.iter()
            .any(|m| m["reply_markup"].to_string().contains("Подтвердить вход"))
    );
    assert!(f.app.store.get("captcha:-1001:42", 100)?.is_object());
    assert_eq!(f.app.store.member(group, 42)?["warns"], 0);
    Ok(())
}

#[tokio::test]
async fn name_scripts_have_independent_duration_and_do_not_inspect_the_message_body() -> Result<()>
{
    let f = Fixture::new()?;
    let g = -1001;
    f.click(10, 10, "t:-1001:nameFilter:latin.hint").await?;
    f.click(42, 42, "t:-1001:nameFilter:latin.ban").await?;
    f.click(10, 10, "t:-1001:nameFilter:cyrillic.warn").await?;
    let cfg = f.app.config(g)?;
    assert_eq!(cfg["nameRules"]["latin"], "hint");
    let (cfg, _) = settings::change(&cfg, "period:nameFilter:cyrillic:warn", Some("10м")).unwrap();
    let (cfg, _) = settings::change(
        &cfg,
        "period:nameFilter:cyrillic:reason",
        Some("Требования к имени"),
    )
    .unwrap();
    let hit = |cfg: &Value, first: &str, last: &str| {
        tgmoderator::engine::evaluate(&json!({"config":cfg,
        "message":{"from":{"id":42,"first_name":first,"last_name":last},"text":"Текст по-русски and English"}}))
    };
    assert!(hit(&cfg, "😊", "").is_null());
    assert_eq!(hit(&cfg, "D", "")["action"], "hint");
    let h = hit(&cfg, "D", "Иванов");
    assert_eq!(h["action"], "warn");
    assert_eq!(h["reason"], "Требования к имени");
    assert_eq!(h["seconds"], 600);
    assert_eq!(h["delete"], false);
    let (mut cfg, _) = settings::change(&cfg, "nameFilter:cyrillic.reset", None).unwrap();
    assert!(hit(&cfg, "А", "").is_null());
    cfg["nameFilter"] = json!("kick");
    cfg["nameAlphabets"] = json!(["latin", "cyrillic"]);
    assert_eq!(hit(&cfg, "D", "")["action"], "hint");
    assert_eq!(hit(&cfg, "А", "")["action"], "kick");
    assert!(settings::change(&cfg, "nameFilter:other.ban", None).is_err());
    assert!(settings::change(&cfg, "nameFilter:latin.grant", None).is_err());
    assert!(settings::change(&cfg, "links.hint", None).is_err());
    Ok(())
}

#[test]
fn old_profile_delete_preference_is_not_lost_on_upgrade() -> Result<()> {
    let f = Fixture::new()?;
    for keep in [false, true] {
        f.app
            .store
            .save(-1001, &json!({"surname":"warn","keepMessages":keep}), 3)?;
        let cfg = f.app.config(-1001)?;
        assert_eq!(cfg["checkDelete"], !keep);
        let hit =
            tgmoderator::engine::evaluate(&json!({"message":{"from":{"id":42}},"config":cfg}));
        assert_eq!(hit["delete"], !keep);
    }
    Ok(())
}

#[tokio::test]
async fn promotion_starts_daily_counts_once_and_removal_cancels_the_schedule() -> Result<()> {
    let mut f = Fixture::new()?;
    let group = -1001;
    let event = |old: &str, new: &str| {
        json!({"my_chat_member":{"from":{"id":10},"chat":chat_info(group),
        "old_chat_member":{"status":old,"user":{"id":999,"is_bot":true}},
        "new_chat_member":{"status":new,"can_restrict_members":true,"user":{"id":999,"is_bot":true}}}})
    };
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |name, body| {
        let fallback = base(name, body)?;
        if name == "getChatMemberCount" {
            return Ok(json!(37));
        }
        Ok(fallback)
    }));
    f.app.update(&event("left", "member"), 100).await?;
    assert!(f.app.store.due("population:", 100)?.is_empty());
    f.app.update(&event("member", "administrator"), 101).await?;
    f.app.sample_groups(101).await?;
    assert_eq!(f.app.store.population(group, 102)?, [(0, 37)]);
    f.app
        .update(&event("administrator", "administrator"), 103)
        .await?;
    f.app.sample_groups(104).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 1);
    f.app.update(&event("administrator", "left"), 105).await?;
    f.app.sample_groups(90000).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 1);
    assert!(f.app.store.get("population:-1001", 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn trend_counts_real_totals_and_background_sampling_honours_a_retry_delay() -> Result<()> {
    let mut f = Fixture::new()?;
    let group = -1001;
    let now = 10 * 86400 + 130;
    let base = f.app.api.mock.take().unwrap();
    let failures = Cell::new(0);
    f.app.api.mock = Some(Box::new(move |name, body| {
        let fallback = base(name, body)?;
        if name == "getChatMemberCount" {
            let phase = failures.get();
            failures.set(phase + 1);
            return match phase {
                0 => Api::decode(
                    name,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":180}}),
                ),
                3 => Api::decode(name, json!({"ok":false,"error_code":403})),
                _ => Ok(json!(110)),
            };
        }
        Ok(fallback)
    }));
    f.app.store.record_population(group, 90, 100)?;
    f.app.store.record_population(-1002, 90, 300)?;
    f.app.track_population(group, now)?;
    f.app.sample_groups(now).await?;
    f.app.sample_groups(now + 179).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 1);
    f.app.sample_groups(now + 180).await?;
    assert_eq!(f.requests("getChatMemberCount").len(), 2);
    f.app.update(&json!({"message":{"from":{"id":10},"chat":chat_info(group),"text":"/trend","message_id":12,"date":now+190}}),now+190).await?;
    let answer = f.requests("sendMessage").pop().unwrap();
    assert!(text(&answer["text"]).contains("За 10 дней · +10 (10,0%)"));
    assert!(text(&answer["text"]).contains("вошли 0, вышли 0"));
    f.app.sample_groups(now + 88000).await?;
    assert!(f.app.store.get("population:-1001", 0)?.is_null());
    Ok(())
}

fn member_arrival(group: i64, user: i64, from: i64, date: i64, source: &str) -> Value {
    let member = json!({"id":user,"first_name":"Тест","is_bot":source=="bot"});
    let mut event = json!({"chat":chat_info(group),"date":date,"from":{"id":from,"is_bot":false},
        "old_chat_member":{"status":"left","user":member},"new_chat_member":{"status":"member","user":member}});
    match source {
        "link" => event["invite_link"] = json!({"invite_link":"https://t.me/+example"}),
        "request" => event["via_join_request"] = json!(true),
        "folder" => event["via_chat_folder_invite_link"] = json!(true),
        "leave" => {
            event["old_chat_member"]["status"] = json!("member");
            event["new_chat_member"]["status"] = json!("left");
        }
        "bot" | "direct" => (),
        _ => panic!("Unknown source"),
    }
    json!({"chat_member":event})
}

#[tokio::test]
async fn invite_gate_counts_each_human_once_and_only_after_a_link_join() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    let group = -1001;
    f.app.store.save(group, &json!({"inviteCount":2}), 70)?;
    f.click(10, 10, "t:-1001:checkInvite.gate").await?;
    assert_eq!(f.app.config(group)?["checkInvite"], "gate");
    let page = f.requests("editMessageText").pop().unwrap();
    assert_eq!(
        callback_for(&page, "Сначала пригласить"),
        "t:-1001:checkInvite.gate"
    );
    let arrival = member_arrival(group, 42, 42, 90, "link");
    f.app.update(&arrival, 90).await?;
    f.message(group, 43, 9, "Обычный участник").await?;
    f.message(-1002, 42, 10, "Другая группа").await?;
    f.message(group, 42, 11, "Первое сообщение").await?;
    f.message(group, 42, 12, "Второе сообщение").await?;
    let sent = f.events_in("sendMessage", group);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["ephemeral_message_parameters"]["receiver_user_id"],
        42
    );
    assert!(text(&sent[0]["text"]).contains("0/2"));
    assert_eq!(f.requests("deleteMessage").len(), 2);
    for (id, source, date) in [
        (45, "direct", 85),
        (46, "bot", 91),
        (47, "link", 92),
        (48, "request", 93),
        (49, "folder", 94),
        (50, "direct", 95),
        (50, "leave", 96),
        (50, "direct", 97),
    ] {
        f.app
            .update(&member_arrival(group, id, 42, date, source), 100)
            .await?;
    }
    f.app.update(&arrival, 100).await?;
    assert_eq!(
        f.app.store.get("invite-gate:-1001:42", 100)?["entrants"],
        json!([50])
    );
    let sent = f.events_in("sendMessage", group);
    assert_eq!(sent.len(), 2);
    assert!(text(&sent[1]["text"]).contains("1/2"));
    assert_eq!(
        sent[1]["ephemeral_message_parameters"]["receiver_user_id"],
        42
    );
    f.message(group, 42, 13, "Ещё рано").await?;
    f.app
        .update(&member_arrival(group, 51, 42, 98, "direct"), 100)
        .await?;
    f.app.update(&arrival, 100).await?;
    f.message(group, 42, 14, "Готово").await?;
    assert_eq!(
        f.requests("deleteMessage")
            .iter()
            .map(|m| num(&m["message_id"]))
            .collect::<Vec<_>>(),
        [11, 12, 13]
    );
    let sent = f.events_in("sendMessage", group);
    assert_eq!(sent.len(), 3);
    assert!(text(&sent[2]["text"]).contains("выполнено"));
    assert!(f.app.store.get("invite-gate:-1001:42", 100)?["entrants"].is_null());
    assert!(f.requests("restrictChatMember").is_empty());
    assert_eq!(f.app.store.member(group, 42)?["warns"], 0);
    Ok(())
}

#[tokio::test]
async fn invite_gate_preserves_preapproval_and_the_presentation_captcha() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.bot_admin();
    let group = -1001;
    f.app
        .store
        .save(group, &json!({"checkInvite":"gate","approval":"auto"}), 75)?;
    f.app.update(&json!({"chat_join_request":{"chat":chat_info(group),"from":{"id":43},"user_chat_id":43000,"date":84}}),90).await?;
    assert_eq!(f.requests("approveChatJoinRequest").len(), 1);
    f.app.store.save(
        group,
        &json!({"checkInvite":"gate","captcha":true,"captchaMode":"presentation","inviteCount":1}),
        95,
    )?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(group),"message_id":19,"date":100,
        "from":{"id":42},"new_chat_members":[{"id":42,"first_name":"Тест"}]}}),
            100,
        )
        .await?;
    f.app
        .update(&member_arrival(group, 42, 42, 100, "folder"), 100)
        .await?;
    assert!(f.app.store.get("captcha:-1001:42", 100)?.is_object());
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    f.message(group, 42, 20, "Всем привет, я новый участник")
        .await?;
    assert!(f.app.store.get("captcha:-1001:42", 100)?.is_null());
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    f.message(group, 42, 21, "Теперь можно?").await?;
    assert!(
        f.requests("deleteMessage")
            .iter()
            .any(|m| m["message_id"] == 21)
    );
    f.app
        .update(&member_arrival(group, 44, 42, 100, "direct"), 100)
        .await?;
    f.message(group, 42, 22, "Условие выполнил").await?;
    assert!(
        !f.requests("deleteMessage")
            .iter()
            .any(|m| m["message_id"] == 22)
    );
    assert_eq!(f.requests("restrictChatMember").len(), 3); // The next member receives their own captcha.
    Ok(())
}

#[tokio::test]
async fn invite_gate_checks_rights_and_discards_progress_when_disabled_or_on_exit() -> Result<()> {
    let mut f = Fixture::new()?;
    let group = -1001;
    let bot = f.bot_admin();
    let member = f.track_target(42);
    bot.borrow_mut()["can_delete_messages"] = json!(false);
    f.click(10, 10, "t:-1001:checkInvite.gate").await?;
    assert_eq!(f.app.config(group)?["checkInvite"], "off");
    bot.borrow_mut()["can_delete_messages"] = json!(true);
    let invites = Rc::new(Cell::new(false));
    let state = invites.clone();
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let mut v = base(method, body)?;
        if method == "getChat" {
            v["permissions"]["can_invite_users"] = json!(state.get());
        }
        Ok(v)
    }));
    f.click(10, 10, "t:-1001:checkInvite.gate").await?;
    assert_eq!(f.app.config(group)?["checkInvite"], "off");
    invites.set(true);
    f.click(10, 10, "t:-1001:checkInvite.gate").await?;
    f.app
        .update(&member_arrival(group, 42, 42, 90, "link"), 90)
        .await?;
    invites.set(false);
    f.message(group, 42, 20, "Группа запретила приглашать")
        .await?;
    invites.set(true);
    member.borrow_mut()["status"] = json!("restricted");
    member.borrow_mut()["is_member"] = json!(true);
    member.borrow_mut()["can_invite_users"] = json!(false);
    f.message(group, 42, 21, "Администратор запретил приглашать")
        .await?;
    member.borrow_mut()["status"] = json!("member");
    assert!(f.requests("deleteMessage").is_empty());
    f.message(group, 42, 22, "Теперь право есть").await?;
    assert_eq!(f.requests("deleteMessage").len(), 1);
    f.click(10, 10, "t:-1001:checkInvite.off").await?;
    assert!(f.app.store.get("invite-gate:-1001:42", 100)?.is_null());
    assert!(
        f.app
            .store
            .get("reminder:-1001:42:entryInvites", 100)?
            .is_null()
    );
    f.click(10, 10, "t:-1001:checkInvite.gate").await?;
    f.message(group, 42, 23, "Не вступал повторно").await?;
    assert_eq!(f.requests("deleteMessage").len(), 1);
    f.app
        .update(&member_arrival(group, 42, 42, 95, "leave"), 100)
        .await?;
    f.app
        .update(&member_arrival(group, 42, 42, 96, "link"), 100)
        .await?;
    assert!(f.app.store.get("invite-gate:-1001:42", 100)?.is_object());
    f.app
        .update(&member_arrival(group, 42, 42, 97, "leave"), 100)
        .await?;
    f.app
        .update(&member_arrival(group, 42, 42, 96, "link"), 100)
        .await?;
    assert!(f.app.store.get("invite-gate:-1001:42", 100)?.is_null());
    Ok(())
}

#[path = "quick_exit_tests.rs"]
mod quick_exit_tests;

#[path = "entry_limits_tests.rs"]
mod entry_limits_tests;

#[path = "group_action_tests.rs"]
mod group_action_tests;

#[path = "command_cleanup_tests.rs"]
mod command_cleanup_tests;

#[path = "edit_policy_tests.rs"]
mod edit_policy_tests;

#[path = "service_cleanup_tests.rs"]
mod service_cleanup_tests;

#[tokio::test]
async fn group_status_is_private_and_rechecks_permissions_on_every_refresh() -> Result<()> {
    let mut f = Fixture::new()?;
    let bot = f.bot_admin();
    f.app.store.save(
        -1001,
        &json!({"captcha":true, "botGuard":true, "flood":"off"}),
        100,
    )?;
    bot.borrow_mut()["can_invite_users"] = json!(false);
    f.message(-1001, 10, 201, "/статус").await?;
    let private = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(private["protect_content"], true);
    assert!(text(&private["text"]).contains("принимать или отклонять заявки"));
    assert!(!text(&private["text"]).contains("до прохождения капчи"));
    assert!(!text(&private["text"]).contains("Управлять темами"));
    assert_eq!(
        callback_for(&private, "🛡 Проверить стража"),
        "s:-1001:guard_diagnostics"
    );
    let refresh = callback_for(&private, "🔄 Проверить ещё раз");
    assert_eq!(refresh, "s:-1001:diagnostics");
    assert!(
        !f.events_in("sendMessage", -1001)
            .iter()
            .any(|m| text(&m["text"]).contains("Cloudflare"))
    );
    bot.borrow_mut()["can_invite_users"] = json!(true);
    bot.borrow_mut()["can_restrict_members"] = json!(false);
    f.click(10, 10, &refresh).await?;
    let again = f.requests("editMessageText").pop().unwrap();
    assert!(!text(&again["text"]).contains("принимать или отклонять заявки"));
    assert!(text(&again["text"]).contains("до прохождения капчи"));
    f.click(-1001, 10, &refresh).await?;
    f.admin.set(false);
    f.click(10, 10, &refresh).await?;
    f.message(-1001, 10, 202, "/status").await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    assert_eq!(f.events_in("sendMessage", 10).len(), 1);
    Ok(())
}

#[tokio::test]
async fn group_status_never_trusts_a_different_member_and_escapes_the_group_name() -> Result<()> {
    let mut f = Fixture::new()?;
    let bot = f.bot_admin();
    bot.borrow_mut()["user"]["id"] = json!(55);
    let chat = json!({"title":"<Test & friends>","type":"group","id":-1001});
    let card = f
        .app
        .group_status(&chat, &json!({"captcha":true}), 10, 100)
        .await?;
    let body = text(&card["text"]);
    assert!(body.contains("&lt;Test &amp; friends&gt;"));
    assert!(body.contains("не подтвердил мои права"));
    assert!(body.contains("только в супергруппе"));
    assert!(!body.contains("✅"));
    f.app.store.put("language:10", &json!("en"), 0)?;
    f.app.store.remember_group(-1001, 10)?;
    f.message(10, 10, 44, "/status").await?;
    let directory = f.events_in("sendMessage", 10).pop().unwrap();
    f.click(10, 10, &callback_for(&directory, "🩺 Check"))
        .await?;
    let card = f.requests("editMessageText").pop().unwrap();
    assert!(text(&card["text"]).contains("Bot permissions"));
    Ok(())
}

#[tokio::test]
async fn only_current_owners_see_groups_in_the_owner_filter_and_pro_never_changes_settings()
-> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.track_target(20);
    owner.borrow_mut()["status"] = json!("creator");
    for id in -1008..=-1001 {
        f.app.store.remember_group(id, 20)?;
    }
    f.message(20, 20, 1, "/groupspro").await?;
    let first = f.requests("sendMessage").pop().unwrap();
    assert_eq!(callback_for(&first, "›"), "h:owned.1");
    assert!(first.to_string().contains("s:-1008:main"));
    f.click(20, 20, "h:owned.1").await?;
    let last = f.requests("editMessageText").pop().unwrap();
    assert!(last.to_string().contains("s:-1001:main"));
    owner.borrow_mut()["status"] = json!("administrator");
    owner.borrow_mut()["can_change_info"] = json!(true);
    f.click(20, 20, "h:owned.1").await?;
    let hidden = f.requests("editMessageText").pop().unwrap();
    assert!(!hidden.to_string().contains("-1001"));
    assert_eq!(callback_for(&hidden, "Все мои группы"), "h:groups.0");
    let before = f.app.config(-1001)?;
    for (i, name) in ["/umh", "/pro", "/unpro"].iter().enumerate() {
        f.message(-1001, 20, 10 + i as i64, name).await?;
        let msg = f.events_in("sendMessage", 20).pop().unwrap();
        assert!(text(&msg["text"]).contains("нет платных тарифов"));
        assert!(text(&msg["text"]).contains("Права бота"));
    }
    assert_eq!(before, f.app.config(-1001)?);
    Ok(())
}

#[tokio::test]
async fn discussion_albums_get_one_comment_per_group_and_all_parts_are_reply_targets() -> Result<()>
{
    let f = Fixture::new()?;
    let post = |g: i64, mid: i64| {
        json!({"message":{"chat":chat_info(g), "message_id":mid,
        "is_automatic_forward":true, "media_group_id":"shared", "sender_chat":{"id":-1111,"type":"channel"},
        "photo":[{"file_unique_id":format!("pic{mid}")}]}})
    };
    let config = json!({"discussionOnly":true,"commentOn":true,"commentText":"Читайте правила",
        "buttons":{"commentText":[[{"text":"Правила","url":"https://example.org"}]]},
        "attachments":{"commentText":{"type":"photo","file_id":"test_pic"}},"discussionAction":"unpin"});
    for group in [-1001, -1002] {
        f.app.store.save(group, &config, 99)?;
        for mid in [21, 22, 23, 21] {
            f.app.update(&post(group, mid), 100).await?;
        }
        let replies = f.events_in("sendPhoto", group);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["reply_parameters"]["message_id"], 21);
        assert_eq!(replies[0]["caption"], "Читайте правила");
        assert_eq!(
            replies[0]["reply_markup"]["inline_keyboard"][0][0]["text"],
            "Правила"
        );
        assert_eq!(f.events_in("unpinChatMessage", group).len(), 1);
        f.app
            .update(
                &json!({"message":{"chat":chat_info(group),"message_id":29,"from":{"id":42},
            "message_thread_id":23,"text":"вопрос","date":101}}),
                101,
            )
            .await?;
        assert!(f.events_in("deleteMessage", group).is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn deleting_discussion_albums_removes_every_part_exactly_once_and_suppresses_comments()
-> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"commentOn":true, "commentText":"Ответ", "discussionAction":"delete"}),
        99,
    )?;
    for mid in [40, 41, 40, 42] {
        f.app.update(&json!({"message":{"chat":chat_info(-1001),"message_id":mid,"is_automatic_forward":true,
            "media_group_id":"album","sender_chat":{"id":-1111,"type":"channel"}}}),100).await?;
    }
    assert_eq!(
        f.requests("deleteMessage")
            .iter()
            .map(|m| app::num(&m["message_id"]))
            .collect::<Vec<_>>(),
        [40, 41, 42]
    );
    assert!(f.requests("sendMessage").is_empty());
    f.click(10, 10, "s:-1001:comment").await?;
    let page = f.requests("editMessageText").pop().unwrap();
    assert!(text(&page["text"]).contains("на паузе"));
    Ok(())
}

#[tokio::test]
async fn sender_exceptions_verify_public_handles_and_only_skip_the_sender_rule() -> Result<()> {
    let mut f = Fixture::new()?;
    let owner = f.source_directory();
    f.app.store.save(
        -1001,
        &json!({"channel":"ban","channelDelete":true,"bannedWords":["казино"],"words":"delete"}),
        90,
    )?;
    f.message(-1001, 10, 1, "/free @Channel_One").await?;
    let preview = f.events_in("sendMessage", 10).pop().unwrap();
    assert!(text(&preview["text"]).contains("Канал &lt;1&gt;"));
    assert_eq!(preview["protect_content"], true);
    let ok = callback_for(&preview, "Разрешить");
    assert!(ok.starts_with("trust:-1001:s.ok."));
    assert!(!preview.to_string().contains(".all."));
    owner.set(-100901);
    f.click(10, 10, &ok).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([]));
    owner.set(-100900);
    f.click(10, 10, &ok.replace(".ok.", ".all.")).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([]));
    f.admin.set(false);
    f.click(10, 10, &ok).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([]));
    f.admin.set(true);
    f.click(10, 10, &ok).await?;
    let saved = f.app.config(-1001)?;
    assert_eq!(saved["exceptChannels"], json!([-100900]));
    assert!(saved["trustedForwards"].is_null());
    assert!(saved["trustedQuotes"].is_null());
    assert!(f.app.store.roles(-1001, -100900)?.is_empty());
    assert_eq!(f.app.config(-1002)?["exceptChannels"], json!([]));
    let post = |mid, body: &str| {
        json!({"message":{"chat":chat_info(-1001),"message_id":mid,
        "sender_chat":{"type":"channel","id":-100900,"title":"Новое название"},"text":body,"date":100}})
    };
    f.app.update(&post(8, "обсуждаем новости"), 100).await?;
    assert!(f.requests("deleteMessage").is_empty());
    f.app.update(&post(9, "казино"), 100).await?;
    assert_eq!(f.requests("deleteMessage").last().unwrap()["message_id"], 9);
    assert!(f.requests("banChatSenderChat").is_empty());
    f.message(-1001, 10, 10, "/unfree @channel_one").await?;
    let remove = callback_for(
        &f.events_in("sendMessage", 10).pop().unwrap(),
        "Убрать исключение",
    );
    f.click(10, 10, &remove).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([]));
    f.click(10, 10, &ok).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([]));
    Ok(())
}

#[tokio::test]
async fn sender_exceptions_support_replies_private_channels_and_legacy_ids() -> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .save(-1001, &json!({"exceptChannels":[-100888]}), 99)?;
    let incoming = json!({"message":{"chat":chat_info(-1001),"from":{"id":10},"message_id":5,
        "text":"/free","date":100,"reply_to_message":{"chat":chat_info(-1001),"message_id":4,
        "sender_chat":{"id":-100900,"type":"channel","title":"Частный"}}}});
    f.app.update(&incoming, 100).await?;
    let ok = callback_for(&f.events_in("sendMessage", 10).pop().unwrap(), "Разрешить");
    f.click(10, 10, &ok).await?;
    let menu = f.requests("editMessageText").pop().unwrap();
    let remove = callback_for(&menu, "✕ Частный");
    let legacy = callback_for(&menu, "✕ Канал -100888");
    f.click(10, 10, &legacy).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([-100900]));
    f.click(10, 10, &remove).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([]));
    let page = panel::view(&chat_info(-1001), &f.app.config(-1001)?, "hidden");
    let open = callback_for(&page, "☀️ Исключения");
    f.click(-1001, 10, &open).await?;
    let list = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(list["protect_content"], true);
    f.click(10, 10, &callback_for(&list, "＋ Добавить источник"))
        .await?;
    let post = |kind: &str| {
        json!({"message":{"from":{"id":10},"chat":chat_info(10),"message_id":100,"date":100,
        "forward_origin":{"type":"channel","chat":{"id":-100900,"type":kind,"title":"Частный"}},"text":"/ban 42"}})
    };
    f.app.update(&post("supergroup"), 100).await?;
    assert!(f.app.store.get(&panel::pending(10, 10), 100)?["entries"].is_null());
    f.app.update(&post("channel"), 100).await?;
    let confirm = callback_for(&f.events_in("sendMessage", 10).pop().unwrap(), "Разрешить");
    f.click(10, 10, &confirm).await?;
    f.click(10, 10, &remove).await?;
    assert_eq!(f.app.config(-1001)?["exceptChannels"], json!([-100900]));
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn guard_timer_is_independent_and_manual_trial_results_do_not_promise_a_ban() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"botGuard":true,"guardCaptcha":true,"guardMode":"math",
        "captchaTime":1200,"approval":"manual","guardPenalty":"ban"}),
        90,
    )?;
    f.click(10, 10, "s:-1001:guard").await?;
    let card = f.requests("editMessageText").pop().unwrap();
    let time = callback_for(&card, "⏱ Время на проверку");
    f.click(10, 10, &time).await?;
    let menu = f.requests("editMessageText").pop().unwrap();
    for invalid in [
        "guardTime.14",
        "guardTime.241",
        "guardTime.1800",
        "guardTime.xxx",
    ] {
        f.click(10, 10, &format!("t:-1001:{invalid}")).await?;
        assert!(f.app.config(-1001)?["guardTime"].is_null());
    }
    f.click(10, 10, &callback_for(&menu, "45 с")).await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["guardTime"], 45);
    assert_eq!(cfg["captchaTime"], 1200);
    f.click(10, 10, "try:-1001:guard").await?;
    let trial = f.app.store.get("trial:10", 100)?;
    assert_eq!(trial["expires"], 145);
    if trial["web"].is_null() {
        let wrong = (app::num(&trial["correct"]) + 1) % app::num(&trial["count"]);
        f.click(10, 10, &format!("trial:{}:{wrong}", text(&trial["nonce"])))
            .await?;
        let feedback = f.events_in("sendMessage", 10).pop().unwrap();
        assert!(text(&feedback["text"]).contains("останется у администраторов"));
        assert!(!text(&feedback["text"]).contains("заблокирует"));
    }
    f.click(10, 10, "t:-1001:guardTime.default").await?;
    let reverted = f.app.config(-1001)?;
    assert!(reverted["guardTime"].is_null());
    assert_eq!(crate::challenges::guard_timeout(&reverted), 240);
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("declineChatJoinRequest").is_empty());
    Ok(())
}

#[tokio::test]
async fn word_examples_keep_the_prompt_and_old_buttons_cannot_cancel_other_edits() -> Result<()> {
    let f = Fixture::new()?;
    let key = panel::pending(10, 10);
    f.click(10, 10, "a:-1001:bannedWords2").await?;
    let prompt = f.requests("sendMessage").pop().unwrap();
    let open = callback_for(&prompt, "🔎 Как работают шаблоны");
    assert_eq!(open, "wordhelp:-1001:examples");
    let state = f.app.store.get(&key, 101)?;
    f.click(10, 10, &open).await?;
    let expanded = f.requests("editMessageText").pop().unwrap();
    for token in ["(*)", "(+)", "&amp;&amp;", "\"добрый день\""] {
        assert!(text(&expanded["text"]).contains(token));
    }
    assert_eq!(f.app.store.get(&key, 101)?, state);
    f.click(10, 10, &callback_for(&expanded, "Скрыть примеры"))
        .await?;
    let short = f.requests("editMessageText").pop().unwrap();
    assert_eq!(short["text"], prompt["text"]);
    f.message(10, 10, 89, "он(*)лайн\nрек(+)ма").await?;
    assert_eq!(
        f.app.config(-1001)?["bannedWords2"],
        json!(["он(*)лайн", "рек(+)ма"])
    );
    assert!(f.app.store.get(&key, 101)?.is_null());
    let cancel = callback_for(&prompt, "✖️ Отмена");
    f.click(10, 10, "d:-1001:bannedWords").await?;
    let mut newer = f.app.store.get(&key, 101)?;
    newer["prompt"] = json!(95);
    f.app.store.put(&key, &newer, 700)?;
    f.click(10, 10, &cancel).await?;
    assert_eq!(f.app.store.get(&key, 101)?, newer);
    f.click(10, 10, "d:-1001:bannedWords2").await?;
    f.click(10, 10, &cancel).await?;
    assert!(f.app.store.get(&key, 101)?.is_null());
    assert_eq!(
        f.app.config(-1001)?["bannedWords2"],
        json!(["он(*)лайн", "рек(+)ма"])
    );
    assert!(
        f.requests("editMessageText").last().unwrap()["reply_markup"]
            .to_string()
            .contains("a:-1001:bannedWords2")
    );
    f.click(-1001, 10, "a:-1001:bannedWords").await?;
    let group = f.requests("sendMessage").pop().unwrap();
    assert_eq!(group["reply_markup"]["force_reply"], true);
    assert!(text(&group["text"]).contains("рек(+)ма"));
    Ok(())
}

#[tokio::test]
async fn recurring_posts_can_be_pinned_silently_and_have_their_own_persistent_timer() -> Result<()>
{
    let mut f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"repeatText":"Анонс","repeatMode1":"minutes","repeatInterval1":1,
        "repeatEnabled1":false,"timerProtectStaff":true,"deleteAfter":0,"repeatSilent1":true}),
        90,
    )?;
    f.click(10, 10, "t:-1001:repeatPin1").await?;
    assert_ne!(f.app.config(-1001)?["repeatPin1"], true);
    f.bot_admin();
    f.click(10, 10, "t:-1001:repeatPin1").await?;
    let cfg = f.app.config(-1001)?;
    assert_eq!(cfg["repeatPin1"], true);
    assert_eq!(cfg["repeatPinBy1"], 10);
    f.click(10, 10, "e:-1001:repeatDeleteAfter1").await?;
    f.message(10, 10, 90, "30с").await?;
    f.click(10, 10, "t:-1001:repeatEnabled1").await?;
    assert_eq!(f.app.config(-1001)?["repeatDeleteAfter1"], 30);
    f.app.sweep_repeats(160).await?;
    let pins = f.requests("pinChatMessage");
    assert_eq!(
        pins,
        [json!({"chat_id":-1001,"message_id":88,"disable_notification":true})]
    );
    f.click(10, 10, "s:-1001:repeat_1").await?;
    assert!(
        text(&f.requests("editMessageText").last().unwrap()["text"]).contains("Ближайшая отправка")
    );
    f.app.keep_pin(-1001, &json!({"message_id":88}))?;
    assert!(f.app.store.due_deletions(189)?.is_empty());
    assert_eq!(f.app.store.due_deletions(190)?, [(-1001, 88)]);
    f.app.sweep_deletions(190).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":-1001,"message_ids":[88]})]
    );
    assert!(f.app.store.due_deletions(191)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn losing_pin_rights_does_not_duplicate_a_delivered_recurring_post() -> Result<()> {
    let f = Fixture::new()?;
    let cfg = json!({"repeatText":"Новости","repeatInterval1":1,"repeatEnabled1":true,"repeatPin1":true,"repeatPinBy1":10});
    f.app.store.save(-1001, &cfg, 90)?;
    f.app.schedule_repeats(-1001, &f.app.config(-1001)?, 100)?;
    f.admin.set(false);
    f.app.sweep_repeats(160).await?;
    f.app.sweep_repeats(161).await?;
    assert_eq!(f.requests("sendMessage").len(), 1);
    assert!(f.requests("pinChatMessage").is_empty());
    f.admin.set(true);
    f.click(10, 10, "s:-1001:repeat_1").await?;
    assert!(
        text(&f.requests("editMessageText").last().unwrap()["text"]).contains("без закрепления")
    );
    f.app.sweep_repeats(220).await?;
    assert_eq!(f.requests("sendMessage").len(), 2);
    assert_eq!(f.requests("pinChatMessage").len(), 1);
    assert_eq!(f.app.store.get("repeat:-1001:1", 0)?["pinFailed"], false);
    Ok(())
}

#[test]
fn post_timers_survive_settings_updates_but_cancel_per_slot_and_respect_manual_pins() -> Result<()>
{
    let f = Fixture::new()?;
    let mut cfg = json!({"repeatText":"Раз","repeatEnabled2":false,"repeatDeleteAfter1":60,"repeatDeleteAfter2":60});
    f.app.store.save(-1001, &cfg, 100)?;
    f.app.store.track_post(-1001, &[101, 102], 1, 100, 60, 10)?;
    f.app.store.track_post(-1001, &[103], 2, 100, 60, 11)?;
    f.app.store.track_post(-1001, &[104], 2, 100, 60, 11)?;
    f.app.keep_pin(-1001, &json!({"message_id":104}))?;
    f.app.store.save(-1001, &cfg, 101)?;
    assert_eq!(f.app.store.due_deletions(160)?.len(), 3);
    cfg["repeatDeleteAfter1"] = json!(0);
    f.app.store.save(-1001, &cfg, 102)?;
    // A reply to an old request arrives after the cancellation.
    f.app.store.track_post(-1001, &[105], 1, 100, 60, 10)?;
    assert_eq!(f.app.store.due_deletions(160)?, [(-1001, 103)]);
    let (cfg, _) = repeat::change(&cfg, "repeatRemove2", None).unwrap();
    f.app.store.save(-1001, &cfg, 103)?;
    assert!(f.app.store.due_deletions(161)?.is_empty());
    let (cfg, _) = repeat::change(&cfg, "repeatDeleteAfter1", Some("47ч 59м")).unwrap();
    assert_eq!(cfg["repeatDeleteAfter1"], 172740);
    assert!(repeat::change(&cfg, "repeatDeleteAfter1", Some("48ч")).is_err());
    assert!(repeat::change(&cfg, "repeatDeleteAfter1", Some("-1")).is_err());
    assert!(repeat::change(&cfg, "repeatDeleteAfter1", Some("1с")).is_ok());
    Ok(())
}

#[tokio::test]
async fn partially_delivered_post_never_replays_pins_or_replaces_the_last_complete_post()
-> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let original = base(method, body)?;
        match method {
            "sendPhoto" => Ok(json!({"message_id":317})),
            "sendMessage" if body["chat_id"] == -1001 => anyhow::bail!("second part rejected"),
            _ => Ok(original),
        }
    }));
    f.app.store.save(-1001,&json!({
        "repeatText":"а".repeat(1450),"attachments":{"repeatText":{"type":"photo","file_id":"internal"}},
        "repeatEnabled1":true,"repeatPin1":true,"repeatPinBy1":10,"repeatReplace1":true,
        "repeatDeleteAfter1":9,"repeatInterval1":20
    }),90)?;
    f.app.schedule_repeats(-1001, &f.app.config(-1001)?, 100)?;
    let key = "repeat:-1001:1";
    let mut job = f.app.store.get(key, 0)?;
    job["last"] = json!([201, 202]);
    f.app.store.put(key, &job, 1300)?;
    f.app.sweep_repeats(1300).await?;
    f.app.sweep_repeats(1380).await?;
    let state = f.app.store.get(key, 0)?;
    assert_eq!(state["next"], 2500);
    assert_eq!(state["last"], json!([201, 202]));
    assert_eq!(state["partial"], true);
    assert_eq!(f.requests("sendPhoto").len(), 1);
    assert!(f.requests("pinChatMessage").is_empty());
    assert!(f.requests("deleteMessages").is_empty());
    assert_eq!(f.app.store.due_deletions(1309)?, [(-1001, 317)]);
    f.click(10, 10, "s:-1001:repeat_1").await?;
    assert!(text(&f.requests("editMessageText").pop().unwrap()["text"]).contains("только часть"));
    Ok(())
}

#[tokio::test]
async fn clock_schedules_recover_on_time_without_sending_a_backlog() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        -1001,
        &json!({"timezone":0,"repeatText":"Анонс","repeatEnabled1":false}),
        50,
    )?;
    f.click(10, 10, "s:-1001:repeat_clock_1").await?;
    let card = f.requests("editMessageText").pop().unwrap();
    let hour = callback_for(&card, "09");
    f.click(10, 10, &hour).await?;
    let card = f.requests("editMessageText").pop().unwrap();
    let minute = callback_for(&card, "09:30");
    f.click(10, 10, &minute).await?;
    assert_eq!(f.app.config(-1001)?["repeatTimes1"], json!([34200]));
    f.click(10, 10, "e:-1001:repeatTimes1").await?;
    f.message(10, 10, 101, "09:30, 12:00, 18:00").await?;
    f.click(10, 10, "t:-1001:repeatEnabled1").await?;
    let count = f.requests("sendMessage").len();
    let key = "repeat:-1001:1";
    assert_eq!(f.app.store.get(key, 0)?["next"], 34200);
    f.app.sweep_repeats(11 * 3600).await?;
    assert_eq!(f.requests("sendMessage").len(), count);
    assert_eq!(f.app.store.get(key, 0)?["next"], 12 * 3600);
    f.app.sweep_repeats(12 * 3600 + 2).await?;
    f.app.sweep_repeats(12 * 3600 + 10).await?;
    assert_eq!(f.requests("sendMessage").len(), count + 1);
    assert_eq!(f.app.store.get(key, 0)?["next"], 18 * 3600);
    f.app.sweep_repeats(86400 + 12 * 3600 + 10).await?;
    assert_eq!(f.requests("sendMessage").len(), count + 2);
    assert_eq!(f.app.store.get(key, 0)?["next"], 86400 + 18 * 3600);
    let mut cfg = f.app.config(-1001)?;
    cfg["timezone"] = json!(3);
    f.app
        .schedule_repeats(-1001, &cfg, 86400 + 12 * 3600 + 10)?;
    assert_eq!(f.app.store.get(key, 0)?["next"], 86400 + 15 * 3600);
    Ok(())
}

#[tokio::test]
async fn trial_picker_compares_modes_without_switching_active_captcha_or_guard() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(-1001,&json!({"captcha":false,"guardMode":"images","guardRules":true,"botGuard":true,
        "captchaMode":"button","captchaQuestion":"Есть ли в слове чай буква а?","captchaAnswers":["Да","Нет"],
        "guardQuestion":"Сколько будет 2 + 3?","guardAnswers":["5","6"]}),90)?;
    let cfg = f.app.config(-1001)?;
    let live = json!({"trial":false,"nonce":"actual-check","expires":400});
    f.app.store.put("captcha:-1001:10", &live, 400)?;
    for (page, mode, answer, guard) in [
        ("cap_try", "try_cap.quiz", "Да", false),
        ("guard_try", "try_guard.quiz", "5", true),
    ] {
        f.click(10, 10, &format!("s:-1001:{page}")).await?;
        let card = f.requests("editMessageText").pop().unwrap();
        let chosen = callback_for(&card, "Викторина");
        assert_eq!(chosen, format!("try:-1001:{mode}"));
        f.click(10, 10, &chosen).await?;
        let trial = f.app.store.get("trial:10", 100)?;
        assert_eq!(trial["mode"], "quiz");
        assert_eq!(trial["guard"], guard);
        assert_eq!(trial["sample"], mode);
        assert_eq!(trial["next"], false);
        let sample = f.requests("sendMessage").pop().unwrap();
        assert_eq!(sample["chat_id"], 10);
        let cb = callback_for(&sample, answer);
        f.click(10, 10, &cb).await?;
        let result = f.requests("sendMessage").pop().unwrap();
        assert!(text(&result["text"]).contains("Проверка пройдена"));
        assert_eq!(
            callback_for(&result, "🔙 К настройкам"),
            format!("s:-1001:{page}")
        );
        assert_eq!(f.app.config(-1001)?, cfg);
        assert_eq!(f.app.store.get("captcha:-1001:10", 100)?, live);
        assert!(f.app.store.get("trial:10", 100)?.is_null());
    }
    for invalid in [
        "try_guard.presentation",
        "try_guard.recaptcha",
        "try_cap.images",
        "try_cap.quiz.extra",
        "try_guard.none",
    ] {
        f.click(10, 10, &format!("try:-1001:{invalid}")).await?;
        assert!(f.app.store.get("trial:10", 100)?.is_null());
    }
    for method in [
        "banChatMember",
        "restrictChatMember",
        "approveChatJoinRequest",
        "declineChatJoinRequest",
        "answerChatJoinRequestQuery",
    ] {
        assert!(f.requests(method).is_empty(), "{method}");
    }
    Ok(())
}

#[tokio::test]
async fn sample_receipts_use_live_filter_settings_but_never_create_authorized_controls()
-> Result<()> {
    let f = Fixture::new()?;
    let group = -1001;
    f.app.store.save(
        group,
        &json!({"manualSilent":true,"warnLimit":3,"warnAction":"ban","warnDuration":7200,
        "penalties":{"media":{"reason":"Скрытая <ссылка> & фото","mute":720,"silent":false},
            "media:photo":{"mute":900}},"silent":true,"autoNoticeAfter":60}),
        90,
    )?;
    let cfg = f.app.config(group)?;
    f.click(10, 10, "s:-1001:penalty:media:photo").await?;
    let origin = f.requests("editMessageText").pop().unwrap();
    let open = callback_for(&origin, "🧪 Посмотреть пример ответа");
    assert_eq!(open, "s:-1001:ex:mute:media:photo");
    f.click(10, 10, &open).await?;
    let sample = f.requests("editMessageText").pop().unwrap();
    let body = text(&sample["text"]);
    for part in [
        "<b>🔇 Мут</b>",
        "Скрытая &lt;ссылка&gt; &amp; фото",
        "unix=\"1000\"",
        "уберёт ответ через 1 мин",
    ] {
        assert!(body.contains(part), "{body}");
    }
    assert!(!body.contains("tg://user"));
    assert!(!sample.to_string().contains("member:"));
    assert!(!sample.to_string().contains("perms_"));
    for name in ["🕹 Разрешения", "🔊 Снять мут"] {
        let data = callback_for(&sample, name);
        assert_eq!(data, "demo:-1001:notice");
        f.click(10, 10, &data).await?;
    }
    for (action, label) in [
        ("Бан", "⛔️ Бан"),
        ("Исключение", "🚪 Исключение из группы"),
        ("Предупреждение", "Предупреждение 1/3"),
        ("Лимит достигнут", "Предупреждение 3/3"),
    ] {
        f.click(10, 10, &callback_for(&sample, action)).await?;
        let card = f.requests("editMessageText").pop().unwrap();
        let body = text(&card["text"]);
        assert!(body.contains(label), "{body}");
        if action == "Лимит достигнут" {
            assert!(body.contains("Лимит достигнут. <b>⛔️ Бан</b>"));
            assert!(body.contains("unix=\"7300\""));
            assert_eq!(callback_for(&card, "🔓 Снять бан"), "demo:-1001:notice");
        }
        assert_eq!(
            callback_for(&card, "🔙 Назад"),
            "s:-1001:penalty:media:photo"
        );
    }
    f.click(-1001, 10, "s:-1001:ex:mute:manual").await?;
    let dm = f.requests("sendMessage").pop().unwrap();
    assert_eq!(dm["chat_id"], 10);
    assert!(text(&dm["text"]).contains("Ответы в группе отключены"));
    assert_eq!(callback_for(&dm, "🔙 Назад"), "s:-1001:delete_manual");
    assert_eq!(f.app.config(group)?, cfg);
    for method in [
        "banChatMember",
        "restrictChatMember",
        "unbanChatMember",
        "deleteMessage",
        "approveChatJoinRequest",
    ] {
        assert!(f.requests(method).is_empty(), "{method}");
    }
    assert_eq!(f.app.store.warning_snapshot(group, None)?, 0);
    Ok(())
}

#[tokio::test]
async fn a_sample_requires_current_panel_access_and_recognized_filter_names() -> Result<()> {
    let f = Fixture::new()?;
    for code in [
        "ex:mute:unknown",
        "ex:reset:manual",
        "ex:ban:media:unknown",
        "ex:warn:channel",
        "ex:unban:automatic",
    ] {
        f.click(10, 10, &format!("s:-1001:{code}")).await?;
    }
    f.admin.set(false);
    f.click(10, 10, "s:-1001:ex:ban:manual").await?;
    assert!(f.requests("editMessageText").is_empty());
    assert!(f.requests("sendMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn clock_queue_keeps_all_fifty_posts_and_does_not_repeat_them() -> Result<()> {
    let f = Fixture::new()?;
    let mut cfg = json!({"timezone":0});
    for n in 1..=50 {
        let field = if n == 1 {
            "repeatText".to_owned()
        } else {
            format!("repeatText{n}")
        };
        cfg[field] = json!(format!("Публикация №{n}"));
        cfg[format!("repeatEnabled{n}")] = json!(true);
        cfg[format!("repeatMode{n}")] = json!("clock");
        cfg[format!("repeatTimes{n}")] = json!([600]);
    }
    f.app.store.save(-1001, &cfg, 100)?;
    f.app.schedule_repeats(-1001, &f.app.config(-1001)?, 100)?;
    for tick in 0..=50 {
        f.app.sweep_repeats(600 + tick * 4).await?;
        assert_eq!(
            f.requests("sendMessage").len(),
            ((tick as usize) + 1).min(50)
        );
    }
    let sent = f.requests("sendMessage");
    for n in 1..=50 {
        assert_eq!(
            sent.iter()
                .filter(|v| v["text"] == format!("Публикация №{n}"))
                .count(),
            1
        );
        let job = f.app.store.get(&format!("repeat:-1001:{n}"), 0)?;
        assert_eq!(job["next"], 86400 + 600);
        assert!(job["queuedFor"].is_null());
    }
    Ok(())
}

#[tokio::test]
async fn clock_queue_expires_and_honours_the_end_of_the_window() -> Result<()> {
    for (window, at, expected) in [
        ("00:00–00:11", 660, 0),
        ("00:00–00:20", 901, 0),
        ("00:00–00:20", 899, 1),
    ] {
        let f = Fixture::new()?;
        let cfg = json!({"timezone":0,"repeatText":"Анонс","repeatMode1":"clock",
            "repeatEnabled1":true,"repeatTimes1":[600],"repeatWindow1":window});
        f.app.store.save(-1001, &cfg, 100)?;
        f.app.schedule_repeats(-1001, &f.app.config(-1001)?, 100)?;
        f.app.store.put("post-delay:-1001", &json!(true), 660)?;
        f.app.sweep_repeats(659).await?;
        assert_eq!(f.app.store.get("repeat:-1001:1", 0)?["queuedFor"], 600);
        f.app.sweep_repeats(at).await?;
        assert_eq!(f.requests("sendMessage").len(), expected);
        let job = f.app.store.get("repeat:-1001:1", 0)?;
        assert_eq!(job["next"], 86400 + 600);
        assert!(job["queuedFor"].is_null());
    }
    Ok(())
}

#[tokio::test]
async fn clock_queue_retries_explicit_rate_limits_without_extending_the_slot() -> Result<()> {
    for (wait, attempts, sent) in [(90, 1, 2), (301, 1, 1), (200, 2, 2)] {
        let mut f = Fixture::new()?;
        let base = f.app.api.mock.take().unwrap();
        let remaining = Cell::new(attempts);
        f.app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            if method == "sendMessage" && remaining.get() > 0 {
                remaining.set(remaining.get() - 1);
                Api::decode(
                    method,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":wait}}),
                )
            } else {
                Ok(v)
            }
        }));
        let cfg = json!({"timezone":0,"repeatText":"Анонс","repeatMode1":"clock",
            "repeatEnabled1":true,"repeatTimes1":[600]});
        f.app.store.save(-1001, &cfg, 100)?;
        f.app.schedule_repeats(-1001, &f.app.config(-1001)?, 100)?;
        f.app.sweep_repeats(600).await?;
        f.app.sweep_repeats(600 + wait - 1).await?;
        assert_eq!(f.requests("sendMessage").len(), 1);
        f.app.sweep_repeats(600 + wait).await?;
        f.app.sweep_repeats(600 + 2 * wait).await?;
        assert_eq!(f.requests("sendMessage").len(), sent);
        let job = f.app.store.get("repeat:-1001:1", 0)?;
        assert_eq!(job["next"], 86400 + 600);
        assert!(job["queuedFor"].is_null());
    }
    Ok(())
}

#[tokio::test]
async fn group_provider_links_only_open_for_the_newcomer_and_expire_with_the_task() -> Result<()> {
    // Configure the three providers only in this test. Mutating the parent
    // environment could change what other concurrently running menus show.
    if std::env::var_os("TGMODER_TEST_GROUP_PROVIDERS").is_none() {
        let mut command = std::process::Command::new(std::env::current_exe()?);
        command
            .args([
                "--exact",
                "tests::group_provider_links_only_open_for_the_newcomer_and_expire_with_the_task",
                "--nocapture",
            ])
            .env("TGMODER_TEST_GROUP_PROVIDERS", "1")
            .env("TG_WEB_URL", "https://example.org/admit/");
        for name in ["TURNSTILE", "RECAPTCHA", "HCAPTCHA"] {
            command
                .env(format!("{name}_SITE_KEY"), "example-public")
                .env(format!("{name}_SECRET"), "example-private");
        }
        let output = command.output()?;
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    }

    for (mode, label) in [
        ("turnstile", "Cloudflare Turnstile"),
        ("hcaptcha", "hCaptcha"),
        ("recaptcha", "reCAPTCHA"),
    ] {
        let mut f = Fixture::new()?;
        f.track_target(42);
        f.app.store.save(
            -1001,
            &json!({"checkJoin":false,"captchaTime":60,
            "captchaWebText":"{MENTION}, пора пройти проверку.","captchaWebButton":"Проверить вход",
            "guardMode":"quiz","guardCaptcha":false}),
            90,
        )?;
        f.click(10, 10, "s:-1001:cap_modes").await?;
        let menu = f.requests("editMessageText").pop().unwrap();
        let data = callback_for(&menu, label);
        assert_eq!(data, format!("t:-1001:captchaMode.{mode}"));
        f.click(10, 10, &data).await?;
        f.click(10, 10, "t:-1001:captcha.on").await?;
        let cfg = f.app.config(-1001)?;
        assert_eq!(cfg["captchaMode"], mode);
        assert_eq!(cfg["guardMode"], "quiz");
        assert_eq!(cfg["guardCaptcha"], false);
        f.click(10, 10, "s:-1001:cap_edit").await?;
        let editor = f.requests("editMessageText").pop().unwrap();
        assert_eq!(
            callback_for(&editor, "✏️ Изменить текст"),
            "e:-1001:captchaWebText"
        );
        assert_eq!(
            callback_for(&editor, "Изменить подпись кнопки"),
            "e:-1001:captchaWebButton"
        );
        f.click(10, 10, "s:-1001:cap_preview").await?;
        let preview = f.requests("editMessageText").pop().unwrap();
        assert_eq!(callback_for(&preview, "Проверить вход"), "demo:-1001:noop");
        f.click(10, 10, "try:-1001:captcha").await?;
        let trial = f.app.store.get("trial:10", 100)?;
        assert_eq!(trial["mode"], mode);
        assert_eq!(trial["guard"], false);
        assert_eq!(trial["expires"], 160);
        assert!(f.requests("restrictChatMember").is_empty());
        f.join(-1001, 42, 33).await?;
        let state = f.app.store.get("captcha:-1001:42", 100)?;
        assert_eq!(state["mode"], mode);
        assert_ne!(trial["web"]["id"], state["web"]["id"]);
        let token = text(&state["web"]["id"]);
        assert_eq!(token.len(), 32);
        let post = f.requests("sendMessage").pop().unwrap();
        assert_eq!(post["chat_id"], -1001);
        assert!(text(&post["text"]).contains("пора пройти проверку."));
        assert_eq!(
            post["reply_markup"]["inline_keyboard"][0][0],
            json!({"text":"Проверить вход","url":format!("https://t.me/ExampleBot?start=verify_{token}")})
        );
        let start = format!("/start verify_{token}");
        assert!(f.message(43, 43, 34, &start).await.is_err());
        let denied = f.events_in("sendMessage", 43).pop().unwrap();
        assert_eq!(
            denied["text"],
            "Эта проверка завершилась или предназначена другому участнику."
        );
        assert!(denied["reply_markup"].is_null());
        assert!(!denied.to_string().contains(token));
        f.message(42, 42, 35, &start).await?;
        let dm = f.events_in("sendMessage", 42).pop().unwrap();
        assert_eq!(
            dm["reply_markup"]["inline_keyboard"][0][0]["web_app"]["url"],
            format!("https://example.org/admit/?s={token}")
        );
        assert!(
            f.app
                .open_verification(&json!({"id":42}), token, 160)
                .await
                .is_err()
        );
        assert_eq!(f.requests("restrictChatMember").len(), 1);
        crate::web::tests::complete_group_provider(&f.app, mode, token).await?;
        let restrictions = f.requests("restrictChatMember");
        assert_eq!(restrictions.len(), 2);
        assert_eq!(restrictions[1]["user_id"], 42);
        assert_eq!(restrictions[1]["permissions"]["can_send_messages"], true);
        assert!(f.app.store.get("captcha:-1001:42", 0)?.is_null());
        assert_eq!(f.app.store.get("trial:10", 100)?, trial);
        assert!(!format!("{:?}", f.calls.borrow()).contains("example-private"));
    }
    Ok(())
}

#[tokio::test]
async fn mirror_start_names_the_original_only_in_private_and_keeps_its_own_links() -> Result<()> {
    let mut mirror = Fixture::new()?;
    let primary = Fixture::new()?;
    for bad in [
        "",
        "@@SourceBot",
        "Source Bot",
        "ExampleBot",
        "@examplebot",
        "bot<code>",
        "https://t.me/SourceBot",
    ] {
        assert!(app::configure_mirror(&mut mirror.app.bot, bad).is_err());
    }
    app::configure_mirror(&mut mirror.app.bot, " @SourceBot ")?;
    assert_eq!(mirror.app.bot["username"], "ExampleBot");
    let banner = "Официальное зеркало @SourceBot";
    for cmd in ["/start", "/start@ExampleBot"] {
        mirror.message(10, 10, 1, cmd).await?;
        let menu = mirror.requests("sendMessage").pop().unwrap();
        assert_eq!(text(&menu["text"]).matches(banner).count(), 1);
        assert!(text(&menu["text"]).contains("Test &amp; demo"));
        assert!(
            menu["reply_markup"]
                .to_string()
                .contains("https://t.me/ExampleBot?startgroup")
        );
        assert!(!menu["reply_markup"].to_string().contains("SourceBot"));
    }
    let count = mirror.requests("sendMessage").len();
    for cmd in ["/starte", "/start@OtherBot"] {
        mirror.message(10, 10, 2, cmd).await?;
    }
    assert_eq!(mirror.requests("sendMessage").len(), count);
    mirror.message(-1001, 10, 3, "/start").await?;
    mirror.message(10, 10, 4, "/start help").await?;
    mirror.message(10, 10, 5, "/start settings_-1001").await?;
    assert_eq!(mirror.requests("sendMessage").len(), count + 3);
    for msg in &mirror.requests("sendMessage")[count..] {
        assert!(!msg.to_string().contains("SourceBot"));
    }
    mirror.click(10, 10, "h:home_en").await?;
    mirror.message(10, 10, 6, "/start").await?;
    let latest = mirror.requests("sendMessage").pop().unwrap();
    assert!(text(&latest["text"]).contains("Official mirror of @SourceBot"));
    primary.message(10, 10, 1, "/start").await?;
    let original = primary.requests("sendMessage").pop().unwrap();
    assert!(!text(&original["text"]).contains("зеркало"));
    assert!(!text(&original["text"]).contains("SourceBot"));
    Ok(())
}
