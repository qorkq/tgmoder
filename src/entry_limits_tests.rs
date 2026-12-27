use super::*;
const G: i64 = -1001;

#[tokio::test]
async fn mass_panel_has_presets_custom_values_and_keeps_older_settings() -> Result<()> {
    let mut f = Fixture::new()?;
    let bot = f.bot_admin();
    let defaults = f.app.config(G)?;
    assert_eq!(defaults["massLimit"], 4);
    assert_eq!(defaults["massWindow"], 2);
    assert_eq!(entry_limits::mass_action(&defaults), "off");
    f.app
        .store
        .save(-1002, &json!({"lockMass":true,"massLimit":20}), 10)?;
    let older = f.app.config(-1002)?;
    assert_eq!(older["massLimit"], 20);
    assert_eq!(older["massWindow"], 60);
    assert_eq!(entry_limits::mass_action(&older), "kick");
    f.click(10, 10, "s:-1001:block").await?;
    let root = f.requests("editMessageText").pop().unwrap();
    let data = callback_for(&root, "👥 Массовый вход · ❌");
    f.click(10, 10, &data).await?;
    let main = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&main, "Вступления · 4"))
        .await?;
    let counts = f.requests("editMessageText").pop().unwrap();
    for n in [2, 3, 4, 5, 6, 7, 8, 10, 12, 15, 20, 25] {
        assert_eq!(
            callback_for(&counts, &n.to_string()),
            format!("t:-1001:massLimit.{n}")
        );
    }
    f.click(10, 10, &callback_for(&counts, "8")).await?;
    f.click(10, 10, &callback_for(&main, "Интервал · 2 с"))
        .await?;
    let times = f.requests("editMessageText").pop().unwrap();
    for n in [1, 2, 3, 4, 5, 6, 8, 10, 15, 20, 25, 30] {
        assert_eq!(
            callback_for(&times, &n.to_string()),
            format!("t:-1001:massWindow.{n}")
        );
    }
    f.click(10, 10, &callback_for(&times, "Указать своё значение"))
        .await?;
    f.message(10, 10, 10, "37").await?;
    bot.borrow_mut()["can_restrict_members"] = json!(false);
    let ban = callback_for(&main, "🚫 Бан");
    f.click(10, 10, &ban).await?;
    assert_eq!(f.app.config(G)?["lockMass"], false);
    bot.borrow_mut()["can_restrict_members"] = json!(true);
    f.click(10, 10, &ban).await?;
    f.click(10, 10, "e:-1001:massDuration").await?;
    f.message(10, 10, 11, "2ч 30м").await?;
    let saved = f.app.config(G)?;
    assert_eq!(saved["massDuration"], 9000);
    assert_eq!(saved["massLimit"], 8);
    assert_eq!(saved["massWindow"], 37);
    assert_eq!(entry_limits::mass_action(&saved), "ban");
    for key in [
        "massLimit.0",
        "massAction.delete",
        "massWindow.61",
        "massDuration.29",
        "massDuration.-1",
    ] {
        assert!(entry_limits::change(&saved, key, None).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn join_bursts_count_distinct_transitions_by_event_time_and_stop_after_the_window()
-> Result<()> {
    for mode in ["kick", "ban"] {
        let f = Fixture::new()?;
        f.app.store.save(G,&json!({"lockMass":true,"massAction":mode,"massDuration":3600,"massWindow":2,"massLimit":3}),90)?;
        let started = Utc::now().timestamp();
        for (uid, date) in [
            (31, 95),
            (32, 100),
            (33, 100),
            (34, 101),
            (35, 101),
            (36, 103),
        ] {
            let update = member_arrival(G, uid, uid, date, "link");
            f.app.update(&update, 500).await?;
            f.app.update(&update, 502).await?;
        }
        let method = if mode == "kick" {
            "unbanChatMember"
        } else {
            "banChatMember"
        };
        let actions = f.events_in(method, G);
        assert_eq!(
            actions
                .iter()
                .map(|m| num(&m["user_id"]))
                .collect::<Vec<_>>(),
            [34, 35]
        );
        if mode == "ban" {
            assert!(
                actions
                    .iter()
                    .all(|m| num(&m["until_date"]) >= started + 3600)
            );
        }
        assert_eq!(f.app.store.arrivals_between(G, 101, 2)?, 4);
        assert_eq!(f.app.store.arrivals_between(G, 103, 2)?, 1);
        assert_eq!(f.app.store.arrivals_between(-1002, 101, 2)?, 0);
    }
    Ok(())
}

#[tokio::test]
async fn mass_mute_takes_over_from_captcha_and_preserves_longer_newcomer_limits() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    let mut cfg = visual_policy(7200, 1800);
    for (key, value) in [
        ("lockMass", json!(true)),
        ("massAction", json!("mute")),
        ("massWindow", json!(5)),
        ("massLimit", json!(2)),
        ("massDuration", json!(3600)),
        ("captcha", json!(true)),
        ("captchaMode", json!("button")),
    ] {
        cfg[key] = value;
    }
    f.app.store.save(G, &cfg, 90)?;
    f.app.store.observe(G, &json!({"id":41}), 99, "join")?;
    f.join(G, 42, 18).await?;
    assert_eq!(f.requests("restrictChatMember").len(), 1);
    let q = f.events_in("sendMessage", G).pop().unwrap();
    f.click(G, 42, &callback_for(&q, "Подтвердить вход"))
        .await?;
    let ticket = f.app.store.get("sanction:-1001:42", 0)?;
    let start = num(&ticket["issued"]);
    assert_eq!(ticket["reason"], "Массовое вступление");
    assert_eq!(ticket["newcomer"]["can_send_photos"], start + 7200);
    assert_eq!(ticket["newcomer"]["can_send_messages"], start + 3600);
    assert_eq!(ticket["newcomer"]["can_react_to_messages"], start + 3600);
    assert_eq!(f.requests("restrictChatMember").len(), 2);
    assert_eq!(live.borrow()["can_send_messages"], false);
    assert!(f.app.store.get("mass-mute:-1001:42", 100)?.is_null());
    f.app.sweep_sanctions(start + 3600).await?;
    assert_eq!(live.borrow()["can_send_messages"], true);
    assert_eq!(live.borrow()["can_send_photos"], false);
    Ok(())
}

#[tokio::test]
async fn mass_mute_is_cancelled_when_rule_is_disabled_while_captcha_is_pending() -> Result<()> {
    let mut f = Fixture::new()?;
    let live = f.track_target(42);
    f.app.store.save(
        G,
        &json!({"lockMass":true,"massAction":"mute","massWindow":3,
        "massLimit":2,"massDuration":0,"captcha":true,"captchaMode":"button"}),
        90,
    )?;
    f.app.store.observe(G, &json!({"id":41}), 99, "join")?;
    f.join(G, 42, 20).await?;
    let q = f.events_in("sendMessage", G).pop().unwrap();
    assert_eq!(f.app.store.get("mass-mute:-1001:42", 100)?, 0);
    f.click(10, 10, "t:-1001:massAction.off").await?;
    assert!(f.app.store.get("mass-mute:-1001:42", 100)?.is_null());
    f.click(G, 42, &callback_for(&q, "Подтвердить вход"))
        .await?;
    assert_eq!(live.borrow()["status"], "member");
    assert!(f.app.store.get("sanction:-1001:42", 0)?.is_null());
    Ok(())
}

fn bot_service(from: i64, bot: i64, at: i64) -> Value {
    json!({"message":{"chat":chat_info(G),"from":{"id":from,"is_bot":false},"message_id":50,
        "new_chat_members":[{"id":bot,"is_bot":true,"first_name":"Помощник"}],"date":at}})
}

#[tokio::test]
async fn bot_protection_excludes_unapproved_bots_but_spares_admins_and_legacy_groups() -> Result<()>
{
    let f = Fixture::new()?;
    assert_eq!(f.app.config(G)?["blockBots"], true);
    f.app.store.save(-1002, &json!({"welcomeOn":true}), 90)?;
    assert_eq!(f.app.config(-1002)?["blockBots"], false);
    f.app
        .update(&member_arrival(G, 81, 10, 95, "bot"), 95)
        .await?;
    f.app
        .update(&member_arrival(G, 82, 42, 96, "bot"), 96)
        .await?;
    f.app
        .update(&member_arrival(-1002, 83, 42, 97, "bot"), 97)
        .await?;
    assert_eq!(
        f.requests("unbanChatMember"),
        [json!({"chat_id":G,"user_id":82,"only_if_banned":false})]
    );
    assert!(f.requests("sendMessage").is_empty());
    assert_eq!(f.app.store.warning_snapshot(G, None)?, 0);
    Ok(())
}

#[tokio::test]
async fn only_a_matching_membership_event_can_warn_the_verified_bot_inviter_once() -> Result<()> {
    for first in [true, false] {
        let f = Fixture::new()?;
        f.app.store.save(
            G,
            &json!({"blockBots":true,"botPenalty":"warn","botWarnTime":7200}),
            90,
        )?;
        let service = bot_service(42, 81, 96);
        let full = member_arrival(G, 81, 42, 96, "bot");
        if first {
            f.app.update(&service, 96).await?;
            assert_eq!(f.app.store.warning_snapshot(G, None)?, 0);
        }
        f.app.update(&full, 96).await?;
        f.app.update(&service, 97).await?;
        f.app.update(&full, 99).await?;
        assert_eq!(f.requests("unbanChatMember").len(), 1);
        assert_eq!(f.requests("unbanChatMember")[0]["user_id"], 81);
        let warns = f.app.store.warning_list(G, 42)?;
        assert_eq!(warns.len(), 1);
        assert_eq!(warns[0]["expires"], 7296);
        assert_eq!(warns[0]["moderator"], 42);
        assert_eq!(f.app.store.warning_snapshot(G, Some(81))?, 0);
        let notices = f.events_in("sendMessage", G);
        assert_eq!(notices.len(), 1);
        assert!(text(&notices[0]["text"]).contains("Добавление бота без разрешения"));
        assert!(text(&notices[0]["text"]).contains("id=42"));
        assert_eq!(f.app.store.member(G, 42)?["invited"], 0);
    }
    Ok(())
}

#[tokio::test]
async fn staff_exemptions_failed_proofs_and_protection_mode_do_not_punish_the_inviter() -> Result<()>
{
    let f = Fixture::new()?;
    f.app
        .store
        .save(G, &json!({"blockBots":true,"botPenalty":"ban"}), 90)?;
    f.app.update(&bot_service(42, 81, 91), 91).await?;
    f.app
        .update(&member_arrival(G, 81, 43, 91, "bot"), 92)
        .await?;
    f.app.update(&bot_service(42, 82, 93), 93).await?;
    let mut link = member_arrival(G, 82, 42, 93, "bot");
    link["chat_member"]["invite_link"] = json!({"invite_link":"https://t.me/+example"});
    f.app.update(&link, 93).await?;
    for (who, role) in [(45, "free"), (46, "moderator")] {
        f.app.store.observe(G, &json!({"id":who}), 94, "seen")?;
        f.app.store.set_role(G, who, role)?;
        f.app
            .update(&member_arrival(G, who + 100, who, 95, "bot"), 95)
            .await?;
    }
    f.app.store.save(
        G,
        &json!({"blockBots":false,"botPenalty":"ban","protectionUntil":300}),
        96,
    )?;
    f.app
        .update(&member_arrival(G, 90, 42, 97, "bot"), 97)
        .await?;
    assert_eq!(f.requests("unbanChatMember").len(), 5);
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("restrictChatMember").is_empty());
    assert_eq!(f.app.store.warning_snapshot(G, None)?, 0);
    Ok(())
}

#[tokio::test]
async fn action_for_adding_bots_has_independent_durations_and_verified_rights() -> Result<()> {
    let mut f = Fixture::new()?;
    let rights = f.bot_admin();
    f.track_target(42);
    f.click(10, 10, "s:-1001:block").await?;
    let menu = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&menu, "🤖 Добавление ботов · ✅"))
        .await?;
    let page = f.requests("editMessageText").pop().unwrap();
    assert_eq!(
        callback_for(&page, "Без наказания"),
        "t:-1001:botPenalty.off"
    );
    rights.borrow_mut()["can_restrict_members"] = json!(false);
    f.click(10, 10, &callback_for(&page, "🚫 Бан")).await?;
    assert!(f.app.config(G)?["botPenalty"].is_null());
    rights.borrow_mut()["can_restrict_members"] = json!(true);
    for (id, op, field, t) in [
        (1, "ban", "botBanTime", "7д"),
        (2, "warn", "botWarnTime", "2ч"),
        (3, "mute", "botMuteTime", "10м"),
    ] {
        f.click(10, 10, &format!("t:-1001:botPenalty.{op}")).await?;
        f.click(10, 10, &format!("e:-1001:{field}")).await?;
        f.message(10, 10, id, t).await?;
    }
    let cfg = f.app.config(G)?;
    assert_eq!(cfg["botBanTime"], 604800);
    assert_eq!(cfg["botWarnTime"], 7200);
    assert_eq!(cfg["botMuteTime"], 600);
    let at = Utc::now().timestamp();
    f.app
        .update(&member_arrival(G, 81, 42, 110, "bot"), 110)
        .await?;
    let mute = f.requests("restrictChatMember").pop().unwrap();
    assert_eq!(mute["user_id"], 42);
    assert!(num(&mute["until_date"]) >= at + 600);
    assert!(f.requests("banChatMember").is_empty());
    f.click(10, 10, "t:-1001:botGate.off").await?;
    f.app
        .update(&member_arrival(G, 82, 42, 111, "bot"), 111)
        .await?;
    assert_eq!(f.requests("unbanChatMember").len(), 1);
    Ok(())
}
