use super::*;

const G: i64 = -1001;

fn unique_replies(f: &mut Fixture) {
    let n = Cell::new(700);
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let mut value = base(method, body)?;
        if method == "sendMessage" {
            value["message_id"] = json!(n.get());
            n.set(n.get() + 1);
            value["date"] = json!(101);
        }
        Ok(value)
    }));
}

#[tokio::test]
async fn automatic_and_manual_replies_have_independent_timers_without_a_member_timer() -> Result<()>
{
    let mut f = Fixture::new()?;
    unique_replies(&mut f);
    let cfg = json!({"autoNoticeAfter":5,"manualNoticeAfter":30,"timerProtectStaff":true,
        "bannedWords":["слово"],"words":"warn","wordsDelete":false,"deleteAfter":0});
    f.app.store.save(G, &cfg, 99)?;
    f.message(G, 10, 1, "/mute 42 5м Причина").await?;
    f.message(G, 43, 2, "слово").await?;
    f.message(G, 10, 3, "/warns 43").await?;
    f.app.store.save(G, &cfg, 102)?;
    assert_eq!(f.requests("sendMessage").len(), 3);
    assert!(f.app.store.due_deletions(105)?.is_empty());
    assert_eq!(f.app.store.due_deletions(106)?, vec![(G, 701)]);
    f.app.sweep_deletions(106).await?;
    f.app.sweep_deletions(131).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [
            json!({"chat_id":G,"message_ids":[701]}),
            json!({"chat_id":G,"message_ids":[700]})
        ]
    );
    assert!(f.app.store.due_deletions(900)?.is_empty());
    assert_eq!(f.app.store.get("sanction:-1001:42", 102)?["action"], "mute");
    assert_eq!(f.app.store.member(G, 43)?["warns"], 1);
    assert!(f.requests("getChatAdministrators").is_empty());
    Ok(())
}

#[tokio::test]
async fn silent_moderation_keeps_actions_and_errors_but_never_leaks_reasons_as_notices()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app.store.save(
        G,
        &json!({"manualSilent":true,"silent":true,
        "words":"warn","bannedWords":["спам"],"wordsDelete":false}),
        99,
    )?;
    f.message(G, 10, 1, "/warn 42 ⚠️ скрытая причина").await?;
    f.message(G, 43, 2, "спам").await?;
    f.app.update(&json!({"message":{"chat":chat_info(G),"from":{"id":10},
             "message_id":20,"date":100,"text":"/warn ⚠️ закрыто","reply_to_message":channel_message("Новость")}}),100).await?;
    assert!(f.requests("sendMessage").is_empty());
    for id in [42, 43, -882] {
        assert_eq!(f.app.store.member(G, id)?["warns"], 1);
    }
    f.message(G, 10, 4, "/warns 42").await?;
    assert_eq!(f.requests("sendMessage").len(), 1);
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method == "deleteMessage" {
            anyhow::bail!("Telegram недоступен.")
        }
        Ok(v)
    }));
    f.app.update(&json!({"message":{"chat":chat_info(G),"from":{"id":10},
             "message_id":21,"date":100,"text":"/delwarn","reply_to_message":{"message_id":6,"from":{"id":44}}}}),100).await?;
    assert!(
        text(&f.requests("sendMessage").last().unwrap()["text"])
            .contains("Удалить сообщение не удалось")
    );
    Ok(())
}

#[tokio::test]
async fn disabling_one_outgoing_timer_cancels_retries_but_not_member_or_other_reply_timers()
-> Result<()> {
    let f = Fixture::new()?;
    let db = &f.app.store;
    let mut cfg = json!({"deleteAfter":10,"timerProtectStaff":false,"manualNoticeAfter":5,"autoNoticeAfter":15});
    db.save(G, &cfg, 99)?;
    db.track_retention(G, 81, 100, 110, 0, Some((42, "text")))?;
    db.track_notice(G, 82, 100, 5, "manualNoticeAfter")?;
    db.track_notice(G, 83, 100, 15, "autoNoticeAfter")?;
    db.track_notice(G, 84, 100, 15, "autoNoticeAfter")?;
    db.finish_deletions(G, &[82], Some(120))?;
    f.app.keep_pin(G, &json!({"message_id":84}))?;
    cfg["manualNoticeAfter"] = json!(0);
    db.save(G, &cfg, 102)?;
    db.track_notice(G, 85, 101, 5, "manualNoticeAfter")?;
    db.finish_deletions(G, &[82], Some(130))?;
    assert_eq!(db.due_deletions(150)?, [(G, 81), (G, 83)]);
    cfg["deleteAfter"] = json!(0);
    db.save(G, &cfg, 103)?;
    assert_eq!(db.due_deletions(150)?, [(G, 83)]);
    f.app.sweep_deletions(150).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":G,"message_ids":[83]})]
    );
    Ok(())
}

#[tokio::test]
async fn a_channel_confirmation_and_a_subscription_recheck_survive_while_a_warning_notice_expires()
-> Result<()> {
    let mut f = Fixture::new()?;
    unique_replies(&mut f);
    f.bot_admin();
    f.app
        .store
        .save(G, &json!({"manualNoticeAfter":5,"autoNoticeAfter":15}), 99)?;
    let confirm = f.channel_role_preview("/ban").await?;
    assert!(
        text(&confirm["text"]).contains("Заблокировать") || confirm["reply_markup"].is_object()
    );
    assert!(f.app.store.due_deletions(200)?.is_empty());
    f.channel_role_preview("/warn реклама").await?;
    assert_eq!(f.app.store.due_deletions(106)?, [(G, 701)]);
    let cfg = f.app.config(G)?;
    let msg = json!({"chat":chat_info(G),"from":{"id":44},"message_id":27});
    let ctx = f
        .app
        .context(&msg["chat"], &msg["from"], &msg, &cfg, "user", 102);
    let result = ctx.punish(44, "mute", 300, "Подписка").await?;
    ctx.subscription_notice(result, None).await?;
    assert_eq!(f.app.store.due_deletions(199)?, [(G, 701)]);
    Ok(())
}

#[tokio::test]
async fn durations_reenable_only_the_selected_section_and_support_both_languages() -> Result<()> {
    let f = Fixture::new()?;
    for lang in ["ru", "en"] {
        f.app.store.save(
            G,
            &json!({"lang":lang,"silent":true,"manualSilent":true}),
            90,
        )?;
        f.click(10, 10, "s:-1001:delete_silent").await?;
        f.click(10, 10, "t:-1001:manualNoticeAfter.30").await?;
        let cfg = f.app.config(G)?;
        assert_eq!(cfg["manualNoticeAfter"], 30);
        assert_eq!(cfg["manualSilent"], false);
        assert_eq!(cfg["silent"], true);
        f.click(10, 10, "e:-1001:autoNoticeAfter").await?;
        f.message(10, 10, 40, "2ч 5м").await?;
        let next = f.app.config(G)?;
        assert_eq!(next["autoNoticeAfter"], 7500);
        assert_eq!(next["silent"], false);
        assert_eq!(next["manualNoticeAfter"], 30);
        assert!(settings::change(&cfg, "autoNoticeAfter.999999", None).is_err());
        assert!(settings::change(&cfg, "autoNoticeAfter", Some("49ч")).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn each_part_of_a_welcome_has_its_own_clock_and_farewells_can_be_kept() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    let next = Cell::new(500_i64);
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if matches!(method, "sendPhoto" | "sendMessage") {
            let id = next.get();
            next.set(id + 1);
            return Ok(json!({"chat":{"id":body["chat_id"]},"message_id":id,"date":id-400}));
        }
        Ok(v)
    }));
    let mut cfg = json!({"welcomeOn":true,"goodbyeOn":true,"welcome":"а".repeat(1150),
        "goodbye":"Всего хорошего","attachments":{"welcome":{"type":"photo","file_id":"pic"}},
        "welcomeNoticeAfter":5,"goodbyeNoticeAfter":10,"timerProtectStaff":true});
    f.app.store.save(G, &cfg, 90)?;
    f.app
        .update(&member_arrival(G, 42, 42, 100, "link"), 100)
        .await?;
    f.app
        .update(&member_arrival(G, 42, 42, 102, "leave"), 102)
        .await?;
    assert_eq!(f.requests("sendPhoto").len(), 1);
    assert_eq!(f.requests("sendMessage").len(), 2);
    assert_eq!(f.app.store.due_deletions(105)?, [(G, 500)]);
    assert_eq!(
        f.app.store.due_deletions(112)?,
        [(G, 500), (G, 501), (G, 502)]
    );
    cfg["goodbyeNoticeAfter"] = json!(0);
    f.app.store.save(G, &cfg, 103)?;
    f.app.keep_pin(G, &json!({"message_id":501}))?;
    f.app.sweep_deletions(113).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":G,"message_ids":[500]})]
    );
    assert!(f.requests("getChatAdministrators").is_empty());
    assert!(f.app.store.due_deletions(500)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn rule_posts_and_command_chains_expire_without_touching_private_or_phrase_replies()
-> Result<()> {
    let mut f = Fixture::new()?;
    unique_replies(&mut f);
    let mut cfg = json!({"rules":"Правила чата","accessRules":"all","rulesNoticeAfter":15,"customNoticeAfter":30,
        "custom":{"begin":"один","more":"два","finish":"три"},"aliases":{"faqstart":"begin"},
        "responseOptions":{"custom":{"begin":{"then":"more"},"more":{"then":"finish"},"finish":{"private":true}}},
        "replies":{"день":"Автоответ"}});
    f.app.store.save(G, &cfg, 90)?;
    f.message(G, 42, 1, "/rules").await?;
    f.message(G, 42, 2, "/faqstart").await?;
    f.message(G, 42, 3, "день").await?;
    cfg["accessRules"] = json!("private");
    f.app.store.save(G, &cfg, 100)?;
    f.message(G, 42, 4, "/rules").await?;
    let private = f.events_in("sendMessage", 42);
    assert_eq!(private.len(), 2);
    assert_eq!(private[0]["text"], "три");
    assert_eq!(private[1]["text"], "Правила чата");
    assert!(
        f.events_in("sendMessage", G)
            .iter()
            .any(|m| m["text"] == "Автоответ")
    );
    assert_eq!(f.app.store.due_deletions(116)?, [(G, 700)]);
    assert_eq!(
        f.app.store.due_deletions(500)?,
        [(G, 700), (G, 701), (G, 702)]
    );
    f.app.sweep_deletions(140).await?;
    assert_eq!(
        f.requests("deleteMessages"),
        [json!({"chat_id":G,"message_ids":[700,701,702]})]
    );
    Ok(())
}

#[tokio::test]
async fn a_delivered_photo_still_expires_if_the_text_fails() -> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        match method {
            "sendPhoto" => Ok(json!({"chat":{"id":G},"message_id":920,"date":103})),
            "sendMessage" => anyhow::bail!("Ошибка доставки."),
            _ => Ok(v),
        }
    }));
    let cfg = json!({"rules":"x".repeat(1234),"rulesNoticeAfter":5,
        "attachments":{"rules":{"type":"photo","file_id":"p"}}});
    f.app.store.save(G, &cfg, 90)?;
    assert!(f.message(G, 10, 5, "/rules").await.is_err());
    assert!(f.app.store.due_deletions(107)?.is_empty());
    assert_eq!(f.app.store.due_deletions(108)?, [(G, 920)]);
    Ok(())
}

#[tokio::test]
async fn all_six_timers_support_short_delays_and_keep_penalty_visibility_separate() -> Result<()> {
    let f = Fixture::new()?;
    for lang in ["ru", "en"] {
        let original = json!({"lang":lang,"silent":true,"manualSilent":true});
        f.app.store.save(G, &original, 90)?;
        let menu = crate::cleanup::render(G, &original, "delete_notices").unwrap();
        let rows = menu["reply_markup"]["inline_keyboard"].as_array().unwrap();
        assert_eq!(rows.len(), settings::REPLY_TIMERS.len() + 1);
        for (row, key) in rows.iter().zip(settings::REPLY_TIMERS) {
            assert!(key.ends_with("NoticeAfter"));
            let cb = text(&row[0]["callback_data"]);
            f.click(10, 10, cb).await?;
            let reply = f.requests("editMessageText").pop().unwrap();
            assert!(
                reply["reply_markup"]
                    .to_string()
                    .contains(&format!("e:{G}:{key}"))
            );
            f.click(10, 10, &format!("e:{G}:{key}")).await?;
            f.message(10, 10, 11, if lang == "en" { "2 seconds" } else { "2с" })
                .await?;
            let config = f.app.config(G)?;
            assert_eq!(config[*key], 2, "{key}");
            assert_eq!(config["manualSilent"], *key != "manualNoticeAfter");
            assert_eq!(
                config["silent"],
                !matches!(*key, "autoNoticeAfter" | "manualNoticeAfter")
            );
            assert!(settings::change(&config, key, Some("2д 1с")).is_err());
            assert!(settings::change(&config, key, Some("48ч")).is_ok());
        }
    }
    assert!(tgmoderator::commands::duration_seconds("2с").is_none());
    assert!(
        f.app
            .store
            .track_notice(G, 32, 101, 2, "deleteAfter")
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn reply_timer_shortcuts_are_independent_and_stale_buttons_cannot_reenable_notices()
-> Result<()> {
    let f = Fixture::new()?;
    let menu = |cfg: &Value| {
        crate::cleanup::render(G, cfg, "delete_notices").unwrap()["reply_markup"]["inline_keyboard"]
            .clone()
    };
    let rows = menu(&f.app.config(G)?);
    for (i, key) in settings::REPLY_TIMERS.iter().enumerate() {
        let delay = [600, 600, 600, 120, 120, 300][i];
        let enable = text(&rows[i][1]["callback_data"]);
        f.click(10, 10, enable).await?;
        let cfg = f.app.config(G)?;
        assert_eq!(cfg[*key], delay);
        let disable = menu(&cfg)[i][1]["callback_data"].clone();
        assert!(settings::change(&cfg, enable.strip_prefix("t:-1001:").unwrap(), None).is_err());
        f.click(10, 10, text(&disable)).await?;
        assert_eq!(f.app.config(G)?[*key], 0);
    }
    let hidden = json!({"manualSilent":true,"silent":true});
    for i in [4, 5] {
        assert!(text(&menu(&hidden)[i][1]["callback_data"]).starts_with("s:"));
        let old = text(&rows[i][1]["callback_data"])
            .strip_prefix("t:-1001:")
            .unwrap();
        assert!(settings::change(&hidden, old, None).is_err());
    }
    assert!(settings::change(&hidden, "warnDuration.switch0", None).is_err());
    Ok(())
}
