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

#[tokio::test]
async fn moderators_can_remove_an_older_warning_without_touching_recent_ones() -> Result<()> {
    let mut f = Fixture::new()?;
    let admin = f.track_target(10);
    *admin.borrow_mut() = json!({"status":"administrator","user":{"id":10},"can_change_info":true,"can_restrict_members":true});
    for i in 1..=107 {
        f.app
            .store
            .add_warning(G, 42, 10, 90, 0, &format!("причина <{i}>"))?;
    }
    let cfg = f.app.config(G)?;
    let older = f.app.warning_page(G, &cfg, "warning_user.42.100", 100)?;
    assert!(text(&older["text"]).contains("причина &lt;7&gt;"));
    assert!(text(&older["text"]).contains("причина &lt;4&gt;"));
    let next = callback_for(&older, "➡️");
    f.click(10, 10, &next).await?;
    let last = f.events_in("editMessageText", 10).pop().unwrap();
    let remove = callback_for(&last, "Снять № 2");
    f.click(G, 10, &remove).await?;
    assert!(f.events_in("editMessageText", G).is_empty());
    f.click(10, 10, &remove).await?;
    let dialog = f.events_in("editMessageText", 10).pop().unwrap();
    let yes = callback_for(&dialog, "Снять этот варн");
    assert!(text(&dialog["text"]).contains("№ 2"));
    f.app.store.add_warning(G, 42, 10, 100, 0, "не трогать")?;
    f.app
        .store
        .add_warning(-1002, 42, 10, 100, 0, "другая группа")?;
    admin.borrow_mut()["can_restrict_members"] = json!(false);
    f.click(10, 10, &yes).await?;
    f.click(10, 10, "warnall:-1001:ask").await?;
    assert_eq!(f.events_in("editMessageText", 10).len(), 2);
    assert_eq!(f.app.store.member(G, 42)?["warns"], 108);
    admin.borrow_mut()["can_restrict_members"] = json!(true);
    f.click(10, 10, &yes.replace("-1001", "-1002")).await?;
    f.click(10, 10, &yes).await?;
    f.click(10, 10, &yes).await?;
    assert_eq!(f.app.store.member(G, 42)?["warns"], 107);
    assert_eq!(f.app.store.warning_target(G, 2, 100)?, None);
    assert_eq!(f.app.store.warning_target(G, 1, 100)?, Some(42));
    assert_eq!(f.app.store.warning_list(G, 42)?[0]["reason"], "не трогать");
    assert_eq!(f.app.store.member(-1002, 42)?["warns"], 1);
    assert!(f.requests("restrictChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn expired_selected_warning_cannot_remove_a_replacement_or_leak_details_into_the_group()
-> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .add_warning(G, 42, 10, 90, 105, "личная причина")?;
    f.click(G, 10, "s:-1001:warning_user.42").await?;
    let card = f.events_in("sendMessage", 10).pop().unwrap();
    assert_eq!(card["protect_content"], true);
    let ask = callback_for(&card, "Снять № 1");
    f.click(10, 10, &ask).await?;
    let confirm = f.events_in("editMessageText", 10).pop().unwrap();
    let done = callback_for(&confirm, "Снять этот варн");
    f.app.store.expire_warnings(105)?;
    f.app
        .store
        .add_warning(G, 42, 10, 106, 0, "другое нарушение")?;
    f.click(10, 10, &done).await?;
    assert_eq!(f.app.store.member(G, 42)?["warns"], 1);
    assert_eq!(
        f.app.store.warning_list(G, 42)?[0]["reason"],
        "другое нарушение"
    );
    assert!(f.events_in("sendMessage", G).is_empty());
    assert!(f.events_in("editMessageText", G).is_empty());
    Ok(())
}

#[tokio::test]
async fn warning_settings_display_composite_durations_in_both_languages() -> Result<()> {
    let f = Fixture::new()?;
    for (lang, expected, heading) in [
        ("ru", "2 ч 30 мин", "Активные предупреждения"),
        ("en", "2 h 30 min", "Active warnings"),
    ] {
        f.app.store.save(
            G,
            &json!({"lang":lang,"warnDuration":9000,"warnAction":"ban","warnLimit":4}),
            60,
        )?;
        f.click(10, 10, "s:-1001:warnings").await?;
        let menu = f.events_in("editMessageText", 10).pop().unwrap();
        assert_eq!(callback_for(&menu, heading), "s:-1001:warning_list");
        assert!(text(&menu["text"]).contains(expected));
        assert_eq!(callback_for(&menu, "4"), "t:-1001:warnLimit.4");
        f.click(10, 10, "s:-1001:warning_list").await?;
        let empty = f.events_in("editMessageText", 10).pop().unwrap();
        assert!(text(&empty["text"]).contains(if lang == "en" {
            "No active warnings."
        } else {
            "Активных предупреждений нет."
        }));
    }
    Ok(())
}

#[test]
fn all_warning_period_editors_show_current_values_and_parse_compound_intervals() {
    for k in ["duration", "autoWarnDuration", "warnDuration"] {
        let config = settings::defaults();
        let (cfg, _) =
            settings::change(&config, k, Some("2 days, 3 hours, 4 minutes, 5 seconds")).unwrap();
        assert_eq!(cfg[k], 183845);
        assert!(
            settings::prompt(k, &cfg)
                .unwrap()
                .contains("2 д 3 ч 4 мин 5 с")
        );
        for bad in ["12", "29 секунд", "366д", "2ч неизвестно"] {
            assert!(settings::change(&config, k, Some(bad)).is_err());
        }
        let (cfg, _) = settings::change(&cfg, k, Some("0")).unwrap();
        assert!(settings::prompt(k, &cfg).unwrap().contains("Бессрочно"));
    }
}
