use super::*;
const G: i64 = -1001;
fn event(id: i64, name: &str, payload: Value) -> Value {
    json!({"message":{"chat":chat_info(G),"message_id":id,"date":100,"from":{"id":10},name:payload}})
}

#[tokio::test]
async fn service_timers_delete_only_the_notice_and_preserve_user_content_after_config_changes()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.click(10, 10, "s:-1001:delete_service").await?;
    let root = f.requests("editMessageText").pop().unwrap();
    let select = callback_for(&root, "☑️ Списки задач");
    f.click(10, 10, &select).await?;
    let tasks = f.requests("editMessageText").pop().unwrap();
    f.click(10, 10, &callback_for(&tasks, "2 мин")).await?;
    f.click(10, 10, "t:-1001:deletePinsNoticeAfter.30").await?;
    f.click(10, 10, "e:-1001:deleteCommunityEventsNoticeAfter")
        .await?;
    f.message(10, 10, 21, "1м 15с").await?;
    let mut cfg = f.app.config(G)?;
    assert_eq!(cfg["deleteCommunityEventsNoticeAfter"], 75);
    assert_eq!(cfg["deleteTaskEventsNoticeAfter"], 120);
    f.app
        .update(
            &event(
                110,
                "checklist_tasks_added",
                json!({"checklist_message":{"message_id":22}}),
            ),
            100,
        )
        .await?;
    f.app
        .update(
            &event(
                111,
                "checklist_tasks_done",
                json!({"checklist_message":{"message_id":22}}),
            ),
            105,
        )
        .await?;
    f.app
        .update(&event(112, "pinned_message", json!({"message_id":23})), 107)
        .await?;
    f.app
        .update(&event(113, "community_chat_added", json!({})), 100)
        .await?;
    f.app
        .update(&event(114, "community_chat_joined", json!({})), 101)
        .await?;
    f.app
        .update(&event(115, "community_chat_removed", json!({})), 102)
        .await?;
    assert!(f.requests("deleteMessage").is_empty());
    assert!(f.app.store.due_deletions(129)?.is_empty());
    assert_eq!(f.app.store.due_deletions(130)?, [(G, 112)]);
    assert_eq!(f.app.store.due_deletions(175)?.len(), 4);
    assert_eq!(f.app.store.due_deletions(220)?.len(), 6);
    cfg["deleteAfter"] = json!(0);
    cfg["timerIgnore"] = json!(["other"]);
    f.app.store.save(G, &cfg, 120)?;
    f.click(10, 10, "t:-1001:deleteCommunityEventsNoticeAfter.off")
        .await?;
    f.app.sweep_deletions(220).await?;
    let mut ids: Vec<_> = f
        .requests("deleteMessages")
        .into_iter()
        .flat_map(|v| v["message_ids"].as_array().unwrap().clone())
        .map(|v| num(&v))
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, [110, 111, 112]);
    assert!(f.app.store.due_deletions(500)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn service_controls_split_old_profile_setting_and_preserve_protected_events() -> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.app
        .store
        .save(G, &json!({"deleteProfileEvents":true}), 90)?;
    f.app
        .update(&event(101, "new_chat_title", json!("Чат")), 100)
        .await?;
    f.click(10, 10, "t:-1001:deleteTitleEventsNoticeAfter.off")
        .await?;
    f.app
        .update(&event(102, "new_chat_title", json!("Название")), 100)
        .await?;
    f.app
        .update(&event(103, "delete_chat_photo", json!(true)), 100)
        .await?;
    f.click(10, 10, "t:-1001:deletePhotoEventsNoticeAfter.10")
        .await?;
    f.app
        .update(
            &event(104, "new_chat_photo", json!([{"file_id":"photo"}])),
            100,
        )
        .await?;
    f.click(10, 10, "t:-1001:deleteService.on").await?;
    for (i, k) in [
        "forum_topic_created",
        "supergroup_chat_created",
        "channel_chat_created",
        "forum_topic_closed",
    ]
    .iter()
    .enumerate()
    {
        f.app
            .update(&event(110 + i as i64, k, json!({})), 100)
            .await?;
    }
    let ids: Vec<_> = f
        .requests("deleteMessage")
        .iter()
        .map(|m| num(&m["message_id"]))
        .collect();
    assert_eq!(ids, [101, 103, 113]);
    f.click(10, 10, "t:-1001:deleteService.off").await?;
    f.app
        .update(&event(120, "new_chat_photo", json!([{}])), 100)
        .await?;
    assert_eq!(f.app.store.due_deletions(110)?, [(G, 104), (G, 120)]);
    let cfg = f.app.config(G)?;
    assert_eq!(cfg["deleteTitleEvents"], false);
    assert_eq!(cfg["deletePhotoEventsNoticeAfter"], 10);
    Ok(())
}

#[tokio::test]
async fn service_delays_require_rights_and_cannot_address_arbitrary_settings_or_messages()
-> Result<()> {
    let mut f = Fixture::new()?;
    let bot = f.bot_admin();
    bot.borrow_mut()["can_delete_messages"] = json!(false);
    f.click(10, 10, "t:-1001:deleteTaskEventsNoticeAfter.60")
        .await?;
    assert!(f.app.config(G)?["deleteTaskEventsNoticeAfter"].is_null());
    assert!(settings::change(&json!({}), "deleteTaskEventsNoticeAfter.123456", None).is_err());
    assert!(settings::change(&json!({}), "deleteTaskEventsNoticeAfter", Some("49ч")).is_err());
    for key in [
        "unrelatedNoticeAfter",
        "deleteServiceNoticeAfter",
        "deletePhotoEvents",
        "deletePinsNoticeAfter.10",
    ] {
        assert!(f.app.store.track_notice(G, 1, 100, 10, key).is_err());
    }
    f.app.store.save(
        G,
        &json!({"deletePinsNoticeAfter":10,"deleteService":true}),
        99,
    )?;
    f.app
        .store
        .track_notice(G, 1, 100, 10, "deletePinsNoticeAfter")?;
    assert!(f.app.store.due_deletions(200)?.is_empty());
    Ok(())
}
