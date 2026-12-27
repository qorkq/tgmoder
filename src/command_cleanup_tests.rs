use super::*;
const G: i64 = -1001;

fn removed(f: &Fixture) -> Vec<i64> {
    f.requests("deleteMessage")
        .iter()
        .map(|m| num(&m["message_id"]))
        .collect()
}

#[tokio::test]
async fn cleanup_preserves_original_command_prefixes_roles_and_addresses() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app.store.save(
        G,
        &json!({"accessRules":"all","rules":"Текст","aliases":{"faq":"rules"},
       "deleteAfter":120,"timerProtectStaff":false,"flood":"off","floodDelete":false}),
        95,
    )?;
    f.click(10, 10, "s:-1001:delete_commands").await?;
    let screen = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&screen, "👮 /")).await?;
    f.click(10, 10, &callback_for(&screen, "👥 ! ; . #"))
        .await?;
    let cfg = f.app.config(G)?;
    assert_eq!(cfg["deleteAdminCommands"], "slash");
    assert_eq!(cfg["deleteUserCommands"], "other");
    for (n, raw) in [
        "/faq",
        "!правила",
        ".rules",
        ";faq@ExampleBot",
        ";faq@OtherBot",
        "!unrecognized",
        "обычный текст",
    ]
    .iter()
    .enumerate()
    {
        f.message(G, 10, 10 + n as i64, raw).await?;
        f.message(G, 42, 20 + n as i64, raw).await?;
    }
    assert_eq!(removed(&f), [10, 21, 22, 23]);
    let due = f.app.store.due_deletions(300)?;
    assert!(due.contains(&(G, 20)) && due.contains(&(G, 24)));
    for m in removed(&f) {
        assert!(!due.contains(&(G, m)));
    }
    let rules = f
        .events_in("sendMessage", G)
        .into_iter()
        .filter(|v| v["text"] == "Текст")
        .count();
    assert_eq!(rules, 8);
    Ok(())
}

#[tokio::test]
async fn enabling_command_removal_requires_delete_rights_and_old_configs_keep_their_scope()
-> Result<()> {
    let mut f = Fixture::new()?;
    let bot = f.bot_admin();
    bot.borrow_mut()["can_delete_messages"] = json!(false);
    f.click(10, 10, "t:-1001:deleteAdminCommands.all").await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    f.message(G, 10, 1, "/rules").await?;
    assert!(removed(&f).is_empty());
    let cfg = json!({"deleteCommands":true,"accessRules":"all"});
    f.app.store.save(G, &cfg, 90)?;
    bot.borrow_mut()["can_delete_messages"] = json!(true);
    f.message(G, 10, 2, ".rules").await?;
    f.message(G, 42, 3, "/rules").await?;
    f.click(10, 10, "t:-1001:deleteUserCommands.off").await?;
    f.message(G, 42, 4, "/rules").await?;
    f.message(G, 10, 5, "!rules").await?;
    assert_eq!(removed(&f), [2, 3, 5]);
    assert_eq!(f.app.config(G)?["deleteAdminCommands"], "all");
    assert_eq!(f.app.config(G)?["deleteUserCommands"], "off");
    assert_eq!(f.app.config(G)?["deleteCommands"], false);
    Ok(())
}

#[tokio::test]
async fn command_cleanup_does_not_touch_forwarded_text_magic_stickers_or_unrelated_messages()
-> Result<()> {
    let f = Fixture::new()?;
    let cfg = json!({"deleteUserCommands":"all","deleteAdminCommands":"all","magic":{"trigger":"rules"},
        "accessRules":"all","rules":"Текст","anonBan":true});
    f.app.store.save(G, &cfg, 90)?;
    for (i, payload) in [
        json!({"text":";warn 42","forward_origin":{"type":"user","sender_user":{"id":100}}}),
        json!({"sticker":{"file_unique_id":"trigger"}}),
        json!({"text":";rules@some_other_bot"}),
        json!({"text":";rules","edit_date":100}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut m = payload;
        m["message_id"] = json!(20 + i);
        m["chat"] = chat_info(G);
        m["from"] = json!({"id":10});
        m["date"] = json!(100);
        f.app
            .update(&json!({if i==3 {"edited_message"}else{"message"}:m}), 100)
            .await?;
    }
    assert!(removed(&f).is_empty());
    assert_eq!(
        f.events_in("sendMessage", G)
            .iter()
            .filter(|v| v["text"] == "Текст")
            .count(),
        1
    );
    f.app
        .update(
            &json!({"message":{"chat":chat_info(G),"sender_chat":chat_info(G),"message_id":50,
        "date":100,"text":";warn 42 причина"}}),
            100,
        )
        .await?;
    assert_eq!(removed(&f), [50]);
    assert_eq!(f.app.store.member(G, 42)?["warns"], 1);
    Ok(())
}
