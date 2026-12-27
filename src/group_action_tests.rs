use super::*;
const G: i64 = -1001;

fn basic_group() -> Result<Fixture> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let mut v = base(method, body)?;
        if method == "getChat" && body["chat_id"] == G {
            v["type"] = json!("group");
        }
        Ok(v)
    }));
    Ok(f)
}

async fn basic_command(f: &Fixture, mid: i64, command: &str) -> Result<()> {
    f.app
        .update(
            &json!({"message":{"chat":{"id":G,"type":"group","title":"Группа"},"from":{"id":10},
        "date":100,"message_id":mid,"text":command,
        "reply_to_message":{"message_id":40,"from":{"id":42,"first_name":"Тест"}}}}),
            100,
        )
        .await
}

#[tokio::test]
async fn basic_groups_reject_timed_bans_without_deleting_the_target_or_confirming_a_batch()
-> Result<()> {
    let f = basic_group()?;
    for (index, command) in ["/ban 10м", "/delban 35с спам", "/multiban 42,43 | 2ч"]
        .iter()
        .enumerate()
    {
        let error = basic_command(&f, 50 + index as i64, command)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), moderation::BASIC_TIMED_BAN);
        let reply = f.requests("sendMessage").pop().unwrap();
        assert_eq!(reply["text"], moderation::BASIC_TIMED_BAN);
        assert!(reply["reply_markup"].is_null());
    }
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("deleteMessage").is_empty());
    assert!(f.app.store.get("sanction:-1001:42", 100)?.is_null());
    Ok(())
}

#[tokio::test]
async fn a_basic_group_uses_single_removal_and_retains_warnings_after_failed_escalation()
-> Result<()> {
    let f = basic_group()?;
    f.app.store.save(
        G,
        &json!({"warnAction":"ban","warnLimit":1,"warnDuration":3600,"manualSilent":true}),
        90,
    )?;
    basic_command(&f, 51, "/warn флуд").await?;
    assert_eq!(f.app.store.member(G, 42)?["warns"], 1);
    let response = f.requests("sendMessage").pop().unwrap();
    assert!(text(&response["text"]).contains(moderation::BASIC_TIMED_BAN));
    assert!(f.requests("banChatMember").is_empty());
    basic_command(&f, 52, "/kick").await?;
    assert_eq!(
        f.requests("banChatMember"),
        [json!({"chat_id":G,"user_id":42})]
    );
    assert!(f.requests("unbanChatMember").is_empty());
    assert!(f.app.store.get("sanction:-1001:42", 100)?.is_null());
    assert!(basic_command(&f, 53, "/mute 15м").await.is_err());
    assert!(f.requests("restrictChatMember").is_empty());
    assert!(basic_command(&f, 54, "/unban").await.is_err());
    assert!(f.requests("unbanChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn deferred_actions_verify_unknown_chat_types_and_do_not_guess_from_chat_ids() -> Result<()> {
    let f = basic_group()?;
    let cfg = f.app.config(G)?;
    let minimal = json!({"id":G});
    let who = json!({"id":10});
    let ctx = f
        .app
        .context(&minimal, &who, &Value::Null, &cfg, "admin", 100);
    assert!(ctx.punish(42, "ban", 7200, "Причина").await.is_err());
    assert_eq!(f.requests("getChat").len(), 1);
    assert!(f.requests("banChatMember").is_empty());
    f.message(-1002, 10, 1, "/ban 42 2ч").await?;
    let ban = f.requests("banChatMember").pop().unwrap();
    assert_eq!(ban["chat_id"], -1002);
    assert!(num(&ban["until_date"]) > Utc::now().timestamp() + 7100);
    Ok(())
}

#[tokio::test]
async fn basic_group_settings_reject_timed_entry_bans_before_saving() -> Result<()> {
    let f = basic_group()?;
    f.app.store.save(G, &json!({"blockBots":true}), 90)?;
    for key in ["massAction.ban", "botPenalty.ban"] {
        f.click(10, 10, &format!("t:{G}:{key}")).await?;
        let answer = f.requests("answerCallbackQuery").pop().unwrap();
        assert_eq!(answer["text"], moderation::BASIC_TIMED_BAN);
        assert_eq!(answer["show_alert"], true);
    }
    let cfg = f.app.config(G)?;
    assert_ne!(cfg["botPenalty"], "ban");
    assert_ne!(cfg["lockMass"], true);
    f.click(10, 10, "t:-1001:massAction.kick").await?;
    assert_eq!(entry_limits::mass_action(&f.app.config(G)?), "kick");
    Ok(())
}
