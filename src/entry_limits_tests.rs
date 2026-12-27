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
