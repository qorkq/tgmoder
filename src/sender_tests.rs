use super::*;

const K: &str = "sanction:-1001:-882";

fn q(actor: i64, button: &str) -> Value {
    json!({"id":"query","from":{"id":actor},"data":button,
        "message":{"chat":chat_info(-1001),"from":{"id":999},"message_id":88}})
}

#[tokio::test]
async fn native_channel_bans_are_confirmed_once_and_undo_never_targets_a_fake_user() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    let preview = f.channel_role_preview("/delban ссылки <18>").await?;
    assert!(text(&preview["text"]).contains("любого из его каналов"));
    assert!(text(&preview["text"]).contains("Новости &lt;три&gt;"));
    let button = callback_for(&preview, "Заблокировать канал");
    assert!(f.requests("banChatSenderChat").is_empty());
    assert!(f.requests("deleteMessage").is_empty());
    for (actor, group, mid, now) in [
        (12, -1001, 88, 100),
        (10, -1002, 88, 101),
        (10, -1001, 87, 102),
        (10, -1001, 88, 220),
    ] {
        let mut bad = q(actor, &button);
        bad["message"]["message_id"] = json!(mid);
        bad["message"]["chat"] = chat_info(group);
        assert!(f.app.sender_callback(&bad, now).await.is_err());
    }
    f.admin.set(false);
    assert!(f.app.sender_callback(&q(10, &button), 102).await.is_err());
    f.admin.set(true);
    let ok = q(10, &button);
    f.app.sender_callback(&ok, 105).await?;
    assert!(f.app.sender_callback(&ok, 106).await.is_err());
    let request = json!({"chat_id":-1001,"sender_chat_id":-882});
    assert_eq!(
        f.requests("banChatSenderChat").as_slice(),
        std::slice::from_ref(&request)
    );
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":-1001,"message_id":19})]
    );
    let card = f.requests("editMessageText").pop().unwrap();
    let undo = callback_for(&card, "✅ Разблокировать");
    assert!(f.app.sender_callback(&q(42, &undo), 107).await.is_err());
    f.app.sender_callback(&q(10, &undo), 108).await?;
    assert!(f.app.sender_callback(&q(10, &undo), 109).await.is_err());
    assert_eq!(f.requests("unbanChatSenderChat"), [request]);
    assert!(f.requests("banChatMember").is_empty() && f.requests("unbanChatMember").is_empty());
    assert!(f.app.store.get(K, 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn a_channel_mute_filters_edits_and_guest_posts_but_leaves_the_linked_discussion_alone()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    let receipt = f.channel_role_preview("/mute 2м реклама").await?;
    assert!(text(&receipt["text"]).contains("unix=\"220\""));
    assert_eq!(f.app.store.get(K, 100)?["action"], "mute");
    assert_eq!(f.app.store.get(K, 100)?["reason"], "реклама");
    for (mode, mid, now) in [
        ("direct", 20, 101),
        ("edit", 21, 102),
        ("forward", 22, 103),
        ("other", 23, 104),
        ("guest", 24, 105),
        ("late", 25, 220),
    ] {
        let mut m = channel_message("Текст");
        m["message_id"] = json!(mid);
        match mode {
            "edit" => m["edit_date"] = json!(now),
            "forward" => m["is_automatic_forward"] = json!(true),
            "other" => m["chat"] = chat_info(-1002),
            "guest" => {
                m["guest_bot_caller_chat"] = m["sender_chat"].take();
                m["from"] = json!({"id":200,"is_bot":true});
            }
            _ => {}
        }
        let field = if mode == "edit" {
            "edited_message"
        } else {
            "message"
        };
        f.app.update(&json!({field:m}), now).await?;
    }
    assert_eq!(
        f.requests("deleteMessage")
            .iter()
            .map(|m| num(&m["message_id"]))
            .collect::<Vec<_>>(),
        [20, 21, 24]
    );
    f.app.sweep_sanctions(221).await?;
    assert!(f.app.store.get(K, 0)?.is_null());
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(f.requests("unbanChatSenderChat").is_empty());
    assert!(
        !f.requests("getChatMember")
            .iter()
            .any(|m| num(&m["user_id"]) < 0 || m["user_id"] == 136817688)
    );
    Ok(())
}

#[tokio::test]
async fn a_replaced_mute_cannot_be_undone_from_an_old_card_and_an_unknown_id_is_not_a_channel()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    assert!(f.message(-1001, 10, 1, "/mute -882 1ч").await.is_err());
    let initial = f.channel_role_preview("/mute 1м").await?;
    let old = q(10, &callback_for(&initial, "🔊 Снять ограничения"));
    f.message(-1001, 10, 2, "/mute -882 1ч новый срок").await?;
    assert!(f.app.sender_callback(&old, 104).await.is_err());
    let now = f.app.store.get(K, 105)?;
    assert_eq!(now["until"], 3700);
    assert_eq!(now["reason"], "новый срок");
    f.message(-1001, 10, 3, "/mutelist").await?;
    let reply = f.events_in("sendMessage", 10).pop().unwrap();
    assert!(text(&reply["text"]).contains("Новости &lt;три&gt;"));
    assert!(!text(&reply["text"]).contains("tg://user?id=-"));
    let button = text(&reply["reply_markup"]["inline_keyboard"][0][0]["callback_data"]);
    f.click(10, 10, button).await?;
    let private = f.events_in("sendMessage", 10).pop().unwrap();
    let undo = callback_for(&private, "🔊 Снять ограничения");
    f.click(10, 10, &undo).await?;
    assert!(f.app.store.get(K, 0)?.is_null());
    Ok(())
}

#[tokio::test]
async fn mixed_batches_deduplicate_ids_and_recheck_channel_identity_and_old_sanctions() -> Result<()>
{
    for mode in ["unchanged", "renamed", "restricted", "staff"] {
        let mut f = Fixture::new()?;
        f.bot_admin();
        f.track_target(42);
        let mut m = channel_message("Здравствуйте");
        m["sender_chat"]["username"] = json!("PressDesk");
        f.app.update(&json!({"message":m}), 100).await?;
        let base = f.app.api.mock.take().unwrap();
        f.app.api.mock = Some(Box::new(move |method, body| {
            if method == "getChat" && body["chat_id"] == "@pressdesk" {
                return Ok(
                    json!({"type":"channel","id":if mode=="renamed"{-888}else{-882},"username":"PressDesk"}),
                );
            }
            base(method, body)
        }));
        f.message(
            -1001,
            10,
            28,
            "/mmute 42, t.me/PressDesk, -882 | 1ч реклама",
        )
        .await?;
        let preview = f.requests("sendMessage").pop().unwrap();
        let body = text(&preview["text"]);
        assert!(body.contains("из 2") && body.contains("📢 Новости &lt;три&gt;"));
        assert!(body.contains("только выбранного канала"));
        f.click(-1001, 10, &callback_for(&preview, "✅ Подтвердить"))
            .await?;
        f.app.multi_step(100).await?;
        if mode == "restricted" {
            f.message(-1001, 10, 29, "/mute -882 5ч дольше").await?;
        }
        if mode == "staff" {
            f.grant_channel_role("/mod").await?;
        }
        f.app.multi_step(101).await?;
        let state = f.app.store.get(K, 102)?;
        assert_eq!(f.requests("restrictChatMember").len(), 1);
        assert_eq!(f.requests("restrictChatMember")[0]["user_id"], 42);
        match mode {
            "unchanged" => {
                assert_eq!(state["reason"], "реклама");
                assert_eq!(state["until"], 3701);
            }
            "restricted" => assert_eq!(state["reason"], "дольше"),
            _ => assert!(state.is_null(), "{mode} {state}"),
        }
        assert!(f.requests("banChatSenderChat").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn channel_filters_apply_the_configured_duration_and_respect_silent_mode() -> Result<()> {
    for (kind, seconds, silent) in [
        ("mute", 60, true),
        ("ban", 120, false),
        ("kick", 0, false),
        ("ban", 0, false),
    ] {
        let mut f = Fixture::new()?;
        f.bot_admin();
        let cfg = json!({"channel":kind,"channelDelete":true,
            "penalties":{"channel":{(kind):seconds,"reason":"Правило 3","silent":silent}}});
        f.app.store.save(-1001, &cfg, 100)?;
        f.app
            .update(&json!({"message":channel_message("Публикация")}), 100)
            .await?;
        let state = f.app.store.get(K, 100)?;
        let native = kind == "ban" && seconds == 0;
        assert_eq!(state["native"], native, "{kind} {state}");
        assert_eq!(state["reason"], "Правило 3");
        assert_eq!(f.requests("banChatSenderChat").len(), usize::from(native));
        assert_eq!(
            f.events_in("sendMessage", -1001).len(),
            usize::from(!silent)
        );
        assert_eq!(f.requests("deleteMessage").len(), 1);
        assert!(f.requests("restrictChatMember").is_empty());
        if !native {
            let mut second = channel_message("Ещё одно");
            second["message_id"] = json!(23);
            f.app.update(&json!({"message":second}), 110).await?;
            assert_eq!(f.requests("deleteMessage").len(), 2);
            assert_eq!(f.app.store.get(K, 110)?, state);
            assert_eq!(
                state["until"],
                100 + if kind == "kick" { 30 } else { seconds }
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_native_ban_never_applies_to_a_group_linked_channel_or_stale_confirmation() -> Result<()>
{
    for mode in [
        "linked", "changed", "rights", "cancel", "moved", "role", "false",
    ] {
        let mut f = Fixture::new()?;
        let bot = f.bot_admin();
        let prompt = f.channel_role_preview("/ban").await?;
        let btn = callback_for(&prompt, "Заблокировать канал");
        let base = f.app.api.mock.take().unwrap();
        f.app.api.mock = Some(Box::new(move |method, body| {
            let mut result = base(method, body)?;
            if mode == "linked" && method == "getChat" {
                result["linked_chat_id"] = json!(-882);
            }
            if mode == "false" && method == "banChatSenderChat" {
                return Ok(json!(false));
            }
            Ok(result)
        }));
        match mode {
            "changed" => f.message(-1001, 10, 2, "/mute -882 1ч").await?,
            "cancel" => {
                f.app
                    .sender_callback(&q(10, &callback_for(&prompt, "Отмена")), 101)
                    .await?;
            }
            "rights" => bot.borrow_mut()["can_restrict_members"] = json!(false),
            "role" => f.grant_channel_role("/helper").await?,
            "moved" => {
                f.app.store.upgrade_group(-1001, -2002)?;
            }
            _ => {}
        }
        assert!(
            f.app.sender_callback(&q(10, &btn), 102).await.is_err(),
            "{mode}"
        );
        assert_eq!(
            f.requests("banChatSenderChat").len(),
            usize::from(mode == "false"),
            "{mode}"
        );
        assert_ne!(f.app.store.get(K, 0)?["action"], "ban");
        assert!(f.app.store.get("sender-lock:-1001:-882", 0)?.is_null());
    }
    Ok(())
}

#[tokio::test]
async fn the_triggering_message_has_an_independent_delete_switch_and_multibans_warn_about_scope()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app.store.save(
        -1001,
        &json!({"channel":"ban","channelDelete":false,"penalties":{"channel":{"ban":60}}}),
        100,
    )?;
    f.app
        .update(&json!({"message":channel_message("Текст")}), 100)
        .await?;
    assert!(f.requests("deleteMessage").is_empty());
    let mut next = channel_message("Следующее");
    next["message_id"] = json!(20);
    f.app.update(&json!({"message":next}), 101).await?;
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":-1001,"message_id":20})]
    );
    f.message(-1001, 10, 21, "/mban -882 | Повтор").await?;
    let preview = f.requests("sendMessage").pop().unwrap();
    assert!(text(&preview["text"]).contains("любого из его каналов"));
    f.click(-1001, 10, &callback_for(&preview, "✅ Подтвердить"))
        .await?;
    f.app.multi_step(102).await?;
    assert_eq!(
        f.requests("banChatSenderChat"),
        [json!({"chat_id":-1001,"sender_chat_id":-882})]
    );
    assert_eq!(f.app.store.get(K, 102)?["native"], true);
    f.app.sweep_sanctions(180).await?;
    assert_eq!(f.app.store.get(K, 181)?["until"], 0);
    assert!(f.requests("unbanChatSenderChat").is_empty());
    Ok(())
}

#[tokio::test]
async fn channel_warnings_follow_the_same_expiry_and_exact_undo_rules_without_person_links()
-> Result<()> {
    let f = Fixture::new()?;
    f.app
        .store
        .save(-1001, &json!({"warnLimit":4,"warnAction":"off"}), 99)?;
    let first = f.channel_role_preview("/delwarn 1м первое <1>").await?;
    assert_eq!(
        f.requests("deleteMessage"),
        [json!({"chat_id":-1001,"message_id":19})]
    );
    assert!(text(&first["text"]).contains("первое &lt;1&gt;"));
    let revoke = callback_for(&first, "❌ Отмена");
    f.message(-1001, 10, 31, "/warn -882 2м второе").await?;
    assert_eq!(f.app.store.warning_list(-1001, -882)?.len(), 2);
    f.app.sender_callback(&q(10, &revoke), 101).await?;
    assert!(f.app.sender_callback(&q(10, &revoke), 102).await.is_err());
    let active = f.app.store.warning_list(-1001, -882)?;
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["reason"], "второе");
    assert_eq!(active[0]["expires"], 220);
    let mut policy = f.app.store.config(-1001)?;
    policy["hideUsers"] = json!(true);
    f.app.store.save(-1001, &policy, 100)?;
    f.message(-1001, 10, 32, "/ammoniti").await?;
    let list = f.events_in("sendMessage", 10).pop().unwrap();
    let data = text(&list["reply_markup"]["inline_keyboard"][0][0]["callback_data"]);
    assert_eq!(data, "s:-1001:warning_user.-882");
    f.click(10, 10, data).await?;
    let card = f.events_in("editMessageText", 10).pop().unwrap();
    assert!(text(&card["text"]).contains("Новости &lt;три&gt;"));
    assert!(!card.to_string().contains("tg://user?id=-"));
    assert!(text(&card["text"]).contains("второе"));
    f.app.store.expire_warnings(220)?;
    f.app.store.cleanup(221)?;
    assert!(f.app.store.member(-1001, -882)?.is_null());
    assert!(f.app.store.member(-1001, 136817688)?.is_null());
    Ok(())
}

#[tokio::test]
async fn channel_warning_buttons_never_clear_newer_warnings_and_recheck_the_limit() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app.store.save(
        -1001,
        &json!({"warnLimit":3,"warnAction":"mute","warnDuration":400}),
        90,
    )?;
    f.channel_role_preview("/warn").await?;
    f.message(-1001, 10, 25, "/warns -882").await?;
    let summary = f.requests("sendMessage").pop().unwrap();
    let reset = callback_for(&summary, "Сброс предупреждений");
    let plus = callback_for(&summary, "+1");
    assert!(f.app.sender_callback(&q(80, &plus), 101).await.is_err());
    f.message(-1001, 10, 26, "/warn -882").await?;
    assert!(f.app.sender_callback(&q(10, &reset), 102).await.is_err());
    assert_eq!(f.app.store.member(-1001, -882)?["warns"], 2);
    f.message(-1001, 10, 27, "/warns -882").await?;
    let summary = f.requests("sendMessage").pop().unwrap();
    f.app
        .sender_callback(&q(10, &callback_for(&summary, "+1")), 104)
        .await?;
    let receipt = f.app.store.get(K, 105)?;
    assert_eq!(receipt["action"], "mute");
    assert_eq!(receipt["until"], 504);
    assert!(f.app.store.warning_list(-1001, -882)?.is_empty());
    assert!(f.requests("restrictChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn channel_warning_escalation_is_confirmed_and_keeps_warnings_on_api_failure() -> Result<()> {
    for case in ["success", "limit", "fail", "expired", "cancel", "newer"] {
        let mut f = Fixture::new()?;
        f.bot_admin();
        let mut cfg = json!({"warnLimit":2,"warnAction":"ban","warnDuration":0});
        f.app.store.save(-1001, &cfg, 90)?;
        f.channel_role_preview("/warn 1м").await?;
        f.message(-1001, 10, 25, "/warn -882 10м").await?;
        let preview = f.requests("sendMessage").pop().unwrap();
        assert!(text(&preview["text"]).contains("любого из его каналов"));
        let confirm = callback_for(&preview, "Заблокировать канал");
        assert_eq!(f.app.store.member(-1001, -882)?["warns"], 1);
        assert!(f.requests("banChatSenderChat").is_empty());
        match case {
            "limit" => {
                cfg["warnLimit"] = json!(4);
                f.app.store.save(-1001, &cfg, 101)?;
            }
            "cancel" => {
                f.app
                    .sender_callback(&q(10, &callback_for(&preview, "Отмена")), 101)
                    .await?;
            }
            "newer" => {
                f.app.store.add_warning(-1001, -882, 10, 101, 0, "другое")?;
            }
            "fail" => {
                let base = f.app.api.mock.take().unwrap();
                f.app.api.mock = Some(Box::new(move |method, body| {
                    let out = base(method, body)?;
                    if method == "banChatSenderChat" {
                        anyhow::bail!("Недостаточно прав")
                    }
                    Ok(out)
                }));
            }
            _ => {}
        }
        let result = f
            .app
            .sender_callback(&q(10, &confirm), if case == "expired" { 161 } else { 102 })
            .await;
        assert_eq!(
            result.is_ok(),
            matches!(case, "success" | "fail"),
            "{case} {result:?}"
        );
        assert_eq!(
            f.requests("banChatSenderChat").len(),
            usize::from(matches!(case, "success" | "fail"))
        );
        assert_eq!(
            f.app.store.warning_list(-1001, -882)?.len(),
            match case {
                "success" | "expired" => 0,
                "fail" | "newer" => 2,
                _ => 1,
            },
            "{case}"
        );
        assert_eq!(f.app.store.get(K, 0)?.is_object(), case == "success");
    }
    Ok(())
}

#[tokio::test]
async fn automatic_channel_warnings_are_silent_and_do_not_mix_with_user_warnings() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app.store.save(
        -1001,
        &json!({"channel":"warn","checkJoin":false,"warnLimit":2,
        "penalties":{"channel":{"warn":360,"silent":true}},"warnAction":"ban","warnDuration":140}),
        90,
    )?;
    f.app.store.add_warning(-1001, 42, 10, 99, 0, "личное")?;
    for mid in 1..=2 {
        let mut post = channel_message("Для проверки");
        post["message_id"] = json!(mid);
        f.app.update(&json!({"message":post}), 100 + mid).await?;
        if mid == 1 {
            let warnings = f.app.store.warning_list(-1001, -882)?;
            assert_eq!(warnings[0]["moderator"], -882);
            assert_eq!(warnings[0]["expires"], 461);
        }
    }
    assert!(f.app.store.warning_list(-1001, -882)?.is_empty());
    assert_eq!(f.app.store.warning_list(-1001, 42)?.len(), 1);
    assert_eq!(f.app.store.get(K, 103)?["until"], 242);
    assert!(f.requests("sendMessage").is_empty());
    assert!(f.requests("banChatSenderChat").is_empty());
    Ok(())
}
