use super::*;

const G: i64 = -1001;

#[tokio::test]
async fn command_index_includes_both_types_and_aliases_without_exposing_their_responses()
-> Result<()> {
    let f = Fixture::new()?;
    let cfg = json!({"custom":{"a":"важная информация","b":"Только персоналу"},"replies":{"где <адрес>?":"Секретный адрес"},"aliases":{"test":"a"},
        "responseOptions":{"custom":{"a":{"then":"b"},"b":{"staff":true,"private":true}},"replies":{"где <адрес>?":{"private":true}}}});
    f.app.store.save(G, &cfg, 100)?;
    f.app.update(&json!({"message":{"chat":chat_info(G),"from":{"id":10},"message_id":1,"text":"/commands",
        "is_topic_message":true,"message_thread_id":17}}),100).await?;
    let private = f.events_in("sendMessage", 10).pop().unwrap();
    let body = text(&private["text"]);
    assert!(
        body.contains("🛡 👥 → 👤 <code>/a</code>") && body.contains("🛡 👤 <code>/b</code>"),
        "{body}"
    );
    assert!(body.contains("🌐 👤 <code>где &lt;адрес&gt;?</code>"));
    assert!(body.contains("↪️ <code>/test</code> → <code>/a</code>"));
    assert!(!body.contains("Секретный") && !body.contains("информация"));
    assert_eq!(private["protect_content"], true);
    assert!(private["message_thread_id"].is_null());
    let public = f.events_in("sendMessage", G);
    assert_eq!(public.len(), 1);
    assert_eq!(
        public[0]["text"],
        "<i>Команды и автоответы отправил вам в личный чат.</i>"
    );
    assert_eq!(public[0]["message_thread_id"], 17);
    let edit = callback_for(&private, "⚙️ /a");
    f.click(10, 10, &edit).await?;
    assert!(text(&f.events_in("editMessageText", 10)[0]["text"]).contains("/a"));
    f.message(G, 10, 2, "/unpersonal a").await?;
    f.click(10, 10, &edit).await?;
    assert_eq!(f.events_in("editMessageText", 10).len(), 1);
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["show_alert"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn command_index_paginates_in_private_and_stops_when_the_administrator_loses_access()
-> Result<()> {
    let f = Fixture::new()?;
    let mut cfg = json!({"custom":{},"adminOnly":["cmd0"]});
    for n in 0..9 {
        cfg["custom"][format!("cmd{n}")] = json!("body");
    }
    f.app.store.save(G, &cfg, 100)?;
    f.message(G, 10, 1, "/commands").await?;
    let private = f.events_in("sendMessage", 10).pop().unwrap();
    assert!(text(&private["text"]).contains("🔑 👥 <code>/cmd0</code>"));
    let next = callback_for(&private, "➡️");
    f.click(G, 10, &next).await?;
    f.click(11, 11, &next).await?;
    assert!(f.requests("editMessageText").is_empty());
    f.click(10, 10, &next).await?;
    let second = f.events_in("editMessageText", 10).pop().unwrap();
    assert!(text(&second["text"]).contains("/cmd8"));
    f.admin.set(false);
    f.click(10, 10, &callback_for(&second, "⬅️")).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    Ok(())
}

#[tokio::test]
async fn empty_index_has_no_paid_restrictions_and_blocked_private_delivery_posts_only_a_start_link()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.message(G, 10, 1, "/commands").await?;
    let dm = f.events_in("sendMessage", 10).pop().unwrap();
    let body = text(&dm["text"]);
    assert!(
        body.starts_with("<b>Команды группы</b>") && body.contains("<b>Автоответы на фразы</b>")
    );
    assert!(!body.contains("PRO") && dm["reply_markup"].is_null());
    f.app
        .store
        .save(G, &json!({"custom":{"internal":"текст"}}), 100)?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        if method == "sendMessage" && body["chat_id"] == 10 {
            return Api::decode(method, json!({"ok":false,"error_code":403}));
        }
        base(method, body)
    }));
    f.message(G, 10, 2, "/commands").await?;
    let notice = f.events_in("sendMessage", G).pop().unwrap();
    assert!(!notice.to_string().contains("internal"));
    assert_eq!(
        notice["reply_markup"]["inline_keyboard"][0][0]["url"],
        "https://t.me/ExampleBot?start=private"
    );
    Ok(())
}
#[tokio::test]
async fn special_roles_explain_empty_state_without_disclosing_admin_names() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.refresh_admins(
        G,
        &[json!({"status":"creator","user":{"id":10,"first_name":"Админ"}})],
        100,
    )?;
    f.message(G, 10, 1, "/listroles").await?;
    let card = f.events_in("sendMessage", 10).pop().unwrap();
    let body = text(&card["text"]);
    assert!(body.starts_with("Назначенные роли\n\n"));
    assert!(body.contains("/staff") && !body.contains("Админ"));
    assert_eq!(card["entities"][0]["type"], "bold");
    assert_eq!(card["entities"][1]["type"], "underline");
    assert!(card["reply_markup"].is_null());
    assert_eq!(
        f.events_in("sendMessage", G)[0]["text"],
        "<i>Отправил вам список ролей в личный чат.</i>"
    );
    Ok(())
}

#[tokio::test]
async fn special_roles_include_multiple_assignments_and_expiry_and_recheck_access_when_paging()
-> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        G,
        &json!({"namedRoles":{"009ccdaf881d":{"name":"Редактор","rights":{"mute":true}}}}),
        90,
    )?;
    for id in 21..=30 {
        f.app.store.observe(
            G,
            &json!({"id":id,"first_name":format!("🦊 Гость {id}")}),
            90,
            "seen",
        )?;
        f.app.store.set_role(G, id, "helper")?;
    }
    f.app.store.edit_roles(
        G,
        21,
        &["muter".into(), "helper".into()],
        Some(("muter", 300)),
    )?;
    f.app
        .store
        .set_named_grant(G, 21, "009ccdaf881d", Some(500))?;
    f.message(G, 10, 1, "/list roles").await?;
    let card = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(card["protect_content"], true);
    let body = text(&card["text"]);
    for label in ["Назначенные роли", "Редактор до ", "Помощник", "UTC"]
    {
        assert!(body.contains(label), "{body}");
    }
    assert_eq!(body.matches("🦊 Гость 21").count(), 3);
    let position = &card["entities"][2];
    let begin = position["offset"].as_u64().unwrap() as usize;
    let end = begin + position["length"].as_u64().unwrap() as usize;
    assert_eq!(
        String::from_utf16(&body.encode_utf16().collect::<Vec<_>>()[begin..end])?,
        "🦊 Гость 21"
    );
    let next = callback_for(&card, "➡️");
    f.click(10, 10, &next).await?;
    let second = f.events_in("editMessageText", 10).pop().unwrap();
    assert!(text(&second["text"]).contains("🦊 Гость 30"));
    f.admin.set(false);
    f.click(10, 10, &callback_for(&second, "⬅️")).await?;
    assert_eq!(f.requests("editMessageText").len(), 1);
    let db = &f.app.store;
    assert_eq!(db.assigned_roles(G, 501, 0, 20)?.len(), 10);
    assert!(db.assigned_roles(-2002, 100, 0, 20)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn hashtags_only_resolve_to_personal_responses_in_the_addressed_group() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.message(G, 10, 1, "/personal адрес = Группа {GROUPNAME}")
        .await?;
    f.message(G, 10, 2, "/personal место $/адрес").await?;
    f.message(G, 10, 3, "/personal тише $/mute").await?;
    f.message(G, 10, 4, "/personal пример = $/mute").await?;
    f.message(G, 11, 5, "/personal тайно $/ban").await?;
    let cfg = f.app.config(G)?;
    assert_eq!(cfg["aliases"], json!({"место":"адрес","тише":"mute"}));
    assert_eq!(cfg["custom"]["пример"], "$/mute");
    f.click(10, 10, "t:-1001:deleteUserCommands.other").await?;
    let before = f.requests("sendMessage").len();
    for (mid, input) in [
        (6, "#место@OtherBot"),
        (7, "#неизвестно"),
        (8, "привет #место"),
        (9, "#ban 42"),
        (10, "#тише 42 1ч"),
        (11, "#мут 42 1ч"),
    ] {
        f.message(G, 10, mid, input).await?;
    }
    f.message(-1002, 11, 12, "#адрес").await?;
    assert_eq!(f.requests("sendMessage").len(), before);
    assert!(f.requests("deleteMessage").is_empty());
    for (mid, input) in [(13, "#АДРЕС"), (14, " #Место@ExampleBot ещё")] {
        f.message(G, 11, mid, input).await?;
        assert_eq!(
            f.requests("sendMessage").last().unwrap()["text"],
            "Группа Test"
        );
        assert_eq!(
            f.requests("deleteMessage").last().unwrap()["message_id"],
            mid
        );
    }
    assert_eq!(f.requests("sendMessage").len(), before + 2);
    f.message(G, 11, 15, "/тише 42 1ч").await?;
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("restrictChatMember").is_empty());
    f.message(G, 10, 16, "/тише 42 1ч").await?;
    assert_eq!(f.requests("restrictChatMember")[0]["user_id"], 42);
    Ok(())
}

#[tokio::test]
async fn saving_html_uses_telegram_entities_in_rules_and_personal_replies() -> Result<()> {
    let f = Fixture::new()?;
    f.click(10, 10, "e:-1001:rules").await?;
    f.message(10, 10, 1, "<b>Привет</b>, {MENTION}!").await?;
    let cfg = f.app.config(G)?;
    assert_eq!(cfg["rules"], "Привет, {MENTION}!");
    assert_eq!(
        cfg["formatting"]["rules"],
        json!([{"type":"bold","offset":0,"length":6}])
    );
    f.message(
        G,
        10,
        2,
        "/personal погода = 🌞 <i>{NAME}</i>, <a href='https://example.org'>прогноз</a>",
    )
    .await?;
    f.message(G, 42, 3, "#погода").await?;
    let sent = f.events_in("sendMessage", G).pop().unwrap();
    assert_eq!(sent["text"], "🌞 Test, прогноз");
    assert_eq!(
        sent["entities"],
        json!([{"type":"italic","offset":3,"length":4},{"type":"text_link","url":"https://example.org","offset":9,"length":7}])
    );
    assert!(sent["parse_mode"].is_null());
    Ok(())
}
