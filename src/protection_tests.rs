use super::*;

const G: i64 = -1001;

#[tokio::test]
async fn protect_welcome_photo_and_keep_entity_offsets_after_removing_a_directive() -> Result<()> {
    let f = Fixture::new()?;
    let cfg = json!({"welcomeOn":true,"welcome":"<PrOtEcTeD>\n🦊 {NAME}",
        "formatting":{"welcome":[{"type":"bold","offset":15,"length":6}]},
        "attachments":{"welcome":{"type":"photo","file_id":"photo"}},
        "buttons":{"welcome":[[{"text":"Чат","url":"https://example.org"}]]}});
    f.app.store.save(G, &cfg, 100)?;
    f.join(G, 42, 15).await?;
    let photos = f.events_in("sendPhoto", G);
    assert_eq!(photos.len(), 1);
    assert_eq!(photos[0]["protect_content"], true);
    assert_eq!(photos[0]["caption"], "🦊 Тест");
    assert_eq!(
        photos[0]["caption_entities"],
        json!([{"type":"bold","offset":3,"length":4}])
    );
    assert_eq!(
        photos[0]["reply_markup"]["inline_keyboard"][0][0]["text"],
        "Чат"
    );
    Ok(())
}

#[tokio::test]
async fn protect_each_part_of_a_long_post_and_only_the_last_one_has_the_keyboard() -> Result<()> {
    let f = Fixture::new()?;
    let cfg = json!({"rules":format!("<protected>\r\n{}", "у".repeat(7100)),
        "attachments":{"rules":{"type":"document","file_id":"doc"}},
        "buttons":{"rules":[[{"text":"Чат","url":"https://example.org"}]]}});
    let rich = rich_text::configured(&cfg, "rules", &json!({"id":42}), &chat_info(G));
    templates::send(&f.app.api, G, &cfg, "rules", rich, "all", Some(24)).await?;
    let messages = f.events_in("sendMessage", G);
    let media = f.events_in("sendDocument", G);
    assert_eq!((messages.len(), media.len()), (2, 1));
    for payload in media.iter().chain(messages.iter()) {
        assert_eq!(payload["protect_content"], true);
        assert_eq!(payload["message_thread_id"], 24);
        assert!(!payload.to_string().contains("protected>"));
    }
    assert_eq!(
        messages
            .iter()
            .map(|m| text(&m["text"]).len())
            .sum::<usize>(),
        14200
    );
    assert!(media[0]["reply_markup"].is_null());
    assert!(messages[0]["reply_markup"].is_null());
    assert!(messages[1]["reply_markup"].is_object());
    Ok(())
}

#[tokio::test]
async fn article_marker_only_paragraph_is_not_sent_or_lost_on_plain_text_retry() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method == "sendRichMessage" {
            return Api::decode(method, json!({"ok":false,"error_code":400}));
        }
        Ok(v)
    }));
    let blocks = json!([{"type":"paragraph","text":"<protected>"},{"type":"paragraph","text":["Привет, ",{"type":"bold","text":"{NAME}"}]}]);
    f.click(10, 10, "e:-1001:rules").await?;
    f.app.update(&json!({"message":{"chat":chat_info(10),"from":{"id":10},"message_id":11,"rich_message":{"blocks":blocks}}}),100).await?;
    f.click(10, 10, "t:-1001:accessRules.all").await?;
    f.message(G, 42, 14, "/rules").await?;
    let rich = f.events_in("sendRichMessage", G);
    assert_eq!(rich.len(), 1);
    assert_eq!(rich[0]["protect_content"], true);
    assert_eq!(
        rich[0]["rich_message"]["blocks"],
        json!([{"type":"paragraph","text":["Привет, ",{"type":"bold","text":"Test"}]}])
    );
    let plain = f.events_in("sendMessage", G);
    assert_eq!(plain.len(), 1);
    assert_eq!(plain[0]["protect_content"], true);
    assert_eq!(plain[0]["text"], "Привет, Test");
    Ok(())
}

#[tokio::test]
async fn a_member_name_cannot_toggle_protection_or_interpolate_again() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        G,
        &json!({"rules":"Участник {NAME}","accessRules":"all"}),
        100,
    )?;
    f.app.update(&json!({"message":{"chat":chat_info(G),"from":{"id":42,"first_name":"<protected>{GROUP}"},
        "message_id":98,"text":"/rules"}}),100).await?;
    let m = f.events_in("sendMessage", G).pop().unwrap();
    assert_eq!(m["text"], "Участник <protected>{GROUP}");
    assert!(m["protect_content"].is_null());
    f.message(G, 10, 81, "/personal hello = <protected>Привет, {NAME}!")
        .await?;
    f.message(G, 42, 82, "/hello").await?;
    let m = f.events_in("sendMessage", G).pop().unwrap();
    assert_eq!(m["text"], "Привет, Test!");
    assert_eq!(m["protect_content"], true);
    Ok(())
}

#[tokio::test]
async fn captcha_cannot_disclose_protected_rules_in_the_combined_message() -> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(42);
    f.app.store.save(G,&json!({"rules":"<protected>\nТекст правил","captcha":true,"captchaMode":"rules","checkJoin":false}),100)?;
    f.join(G, 42, 18).await?;
    let m = f
        .events_in("sendMessage", G)
        .into_iter()
        .find(|m| text(&m["text"]).contains("Текст правил"))
        .unwrap();
    assert!(m["reply_markup"].is_object());
    assert_eq!(m["protect_content"], true);
    assert!(!text(&m["text"]).contains("protected"));
    let q = challenges::question(
        "presentation",
        &json!({"captchaPresentationText":"<PROTECTED>"}),
        &json!({"id":42,"first_name":"Тест"}),
        &chat_info(G),
        60,
        false,
    );
    assert!(q.protected && q.body.contains("напишите пару слов о себе"));
    Ok(())
}

#[tokio::test]
async fn a_new_bot_post_or_pin_can_be_protected_but_existing_messages_are_not_changed() -> Result<()>
{
    let mut f = Fixture::new()?;
    f.publication_groups(&[G])?;
    f.message(G, 10, 2, "/send <protected>Привет, {NAME}")
        .await?;
    let post = f.events_in("sendMessage", G).pop().unwrap();
    assert_eq!(post["text"], "Привет, {NAME}");
    assert_eq!(post["protect_content"], true);
    for (id, cmd) in [(3, "send"), (4, "pin"), (5, "spin")] {
        f.app.update(&json!({"message":{"chat":chat_info(G),"from":{"id":10},"message_id":id,
            "text":format!("/{cmd} <protected>"),"reply_to_message":{"message_id":1,"text":"пост"}}}),100).await?;
    }
    let copies = f.requests("copyMessage");
    assert_eq!(copies.len(), 2);
    assert!(
        copies
            .iter()
            .all(|m| m["protect_content"] == true && m["message_id"] == 1)
    );
    assert_eq!(copies[1]["disable_notification"], true);
    let pins = f.requests("pinChatMessage");
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0]["message_id"], 77);
    Ok(())
}

#[tokio::test]
async fn multisend_protects_only_confirmed_group_copies() -> Result<()> {
    for with_marker in [true, false] {
        let mut f = Fixture::new()?;
        f.publication_groups(&[G])?;
        f.message(
            10,
            10,
            1,
            if with_marker {
                "/multisend <protected>Встреча"
            } else {
                "/multisend Встреча"
            },
        )
        .await?;
        let preview = &f.events_in("sendMessage", 10)[0];
        assert_eq!(preview["text"], "Встреча");
        assert!(preview["protect_content"].is_null());
        f.publish_button("▫️ Чат -1001").await?;
        if !with_marker {
            f.publish_button("🔓 Запретить пересылку").await?;
        }
        let review = f.publish_button("Далее →").await?;
        assert!(text(&review["text"]).contains("пересылк"));
        assert!(f.requests("copyMessage").is_empty());
        f.publish_button("✅ Опубликовать").await?;
        f.app.post_step(101).await?;
        let copies = f.events_in("copyMessage", G);
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0]["protect_content"], true);
    }
    Ok(())
}
