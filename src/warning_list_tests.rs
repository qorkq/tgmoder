use super::*;

const G: i64 = -1001;

#[tokio::test]
async fn warnlist_and_warns_require_a_target_including_for_the_moderators_own_reply() -> Result<()>
{
    for command in ["warns", "warnlist"] {
        let f = Fixture::new()?;
        let typed = format!("/{command}@ExampleBot");
        f.message(G, 10, 1, &typed).await?;
        f.app
            .update(
                &json!({"message":{"chat":chat_info(G),"from":{"id":10},"message_id":2,"text":typed,
            "reply_to_message":{"message_id":1,"from":{"id":10}}}}),
                100,
            )
            .await?;
        let replies = f.events_in("sendMessage", G);
        assert_eq!(replies.len(), 2);
        for msg in replies {
            assert!(
                text(&msg["text"]).contains(&format!("командой <code>{typed}</code> на сообщение"))
            );
            assert_eq!(msg["ephemeral_message_parameters"]["receiver_user_id"], 10);
        }
        f.message(G, 10, 3, &format!("/{command} 42")).await?;
        let card = f.events_in("sendMessage", G).pop().unwrap();
        assert!(text(&card["text"]).contains("tg://user?id=42"));
        assert!(!callback_for(&card, "+1").is_empty());
        assert_eq!(f.app.store.warning_snapshot(G, None)?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn ammoniti_matches_the_empty_group_card_and_never_resets_without_a_warning() -> Result<()> {
    let f = Fixture::new()?;
    f.app
        .update(
            &json!({"message":{"chat":chat_info(G),"from":{"id":10},"message_id":1,
        "message_thread_id":22,"is_topic_message":true,"text":"/ammoniti@ExampleBot"}}),
            100,
        )
        .await?;
    let report = f.events_in("sendMessage", G).pop().unwrap();
    assert_eq!(report["message_thread_id"], 22);
    assert_eq!(
        report["text"],
        "<b>Предупреждения в группе</b>\nЛимит на участника — 3.\n\nАктивных предупреждений нет."
    );
    assert_eq!(
        report["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.click(G, 10, &callback_for(&report, "Снять все предупреждения"))
        .await?;
    assert_eq!(
        f.requests("answerCallbackQuery").last().unwrap()["text"],
        "Список предупреждений пуст."
    );
    assert!(f.requests("editMessageText").is_empty());
    assert!(f.events_in("sendMessage", 10).is_empty());
    Ok(())
}

#[tokio::test]
async fn warning_counts_page_in_the_group_but_reasons_only_go_to_an_authorized_private_chat()
-> Result<()> {
    let f = Fixture::new()?;
    for id in 20..30 {
        f.app.store.observe(
            G,
            &json!({"id":id,"first_name":format!("Имя {id}")}),
            90,
            "seen",
        )?;
        f.app
            .store
            .add_warning(G, id, 10, 91, 0, "скрытая причина")?;
    }
    f.app.store.add_warning(G, 29, 10, 93, 0, "новая причина")?;
    f.message(G, 10, 1, "/ammoniti").await?;
    let first = f.events_in("sendMessage", G).pop().unwrap();
    let user = callback_for(&first, "Имя 29 · 2/3");
    let next = callback_for(&first, "➡️");
    f.click(G, 12, &user).await?;
    assert!(f.events_in("sendMessage", 12).is_empty());
    f.click(G, 10, &user).await?;
    let detail = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(detail["protect_content"], true);
    assert!(text(&detail["text"]).contains("новая причина"));
    f.click(G, 10, &next).await?;
    let second = f.events_in("editMessageText", G).pop().unwrap();
    assert!(!callback_for(&second, "Имя 28 · 1/3").is_empty());
    assert!(!callback_for(&second, "⬅️").is_empty());
    f.click(G, 10, "s:-1001:warning_user.29").await?;
    for m in f
        .events_in("sendMessage", G)
        .iter()
        .chain(f.events_in("editMessageText", G).iter())
    {
        assert!(!m.to_string().contains("причина"));
    }
    f.app.store.save(G, &json!({"hideUsers":true}), 100)?;
    f.click(G, 10, &next).await?;
    f.click(G, 10, &user).await?;
    assert_eq!(f.events_in("editMessageText", G).len(), 1);
    f.message(G, 10, 2, "/ammoniti").await?;
    let private = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(private["protect_content"], true);
    assert!(private.to_string().contains("Имя 29"));
    assert!(
        !f.events_in("sendMessage", G)
            .last()
            .unwrap()
            .to_string()
            .contains("Имя 29")
    );
    Ok(())
}

#[tokio::test]
async fn group_reset_is_revocable_and_bound_to_the_moderator_and_visible_warning_snapshot()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.track_target(11).borrow_mut()["status"] = json!("creator");
    f.app.store.add_warning(G, 42, 10, 94, 0, "первая")?;
    f.message(G, 10, 2, "/ammoniti").await?;
    let ask = callback_for(
        &f.events_in("sendMessage", G)[0],
        "Снять все предупреждения",
    );
    f.click(G, 10, &ask).await?;
    let confirm = f.requests("editMessageText").pop().unwrap();
    let commit = callback_for(&confirm, "Да, снять предупреждения");
    f.click(G, 11, &commit).await?;
    f.click(G, 10, &callback_for(&confirm, "🔙 Назад")).await?;
    f.click(G, 10, &commit).await?;
    assert_eq!(f.app.store.warning_list(G, 42)?.len(), 1);
    f.click(G, 10, &ask).await?;
    let commit = callback_for(
        &f.requests("editMessageText").pop().unwrap(),
        "Да, снять предупреждения",
    );
    f.app.store.add_warning(G, 42, 10, 100, 0, "вторая")?;
    f.admin.set(false);
    f.click(G, 10, &commit).await?;
    assert_eq!(f.app.store.warning_list(G, 42)?.len(), 2);
    f.admin.set(true);
    f.click(G, 10, &commit).await?;
    f.click(G, 10, &commit).await?;
    assert_eq!(f.app.store.warning_list(G, 42)?.len(), 1);
    assert_eq!(f.app.store.warning_list(G, 42)?[0]["reason"], "вторая");
    assert!(
        f.requests("restrictChatMember").is_empty() && f.requests("unbanChatMember").is_empty()
    );
    Ok(())
}
