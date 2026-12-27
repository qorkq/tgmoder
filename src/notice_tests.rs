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
    db.track_notice(G, 82, 100, 5, false)?;
    db.track_notice(G, 83, 100, 15, true)?;
    db.track_notice(G, 84, 100, 15, true)?;
    db.finish_deletions(G, &[82], Some(120))?;
    f.app.keep_pin(G, &json!({"message_id":84}))?;
    cfg["manualNoticeAfter"] = json!(0);
    db.save(G, &cfg, 102)?;
    db.track_notice(G, 85, 101, 5, false)?;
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
