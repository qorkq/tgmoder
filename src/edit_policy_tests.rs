use super::*;
const G: i64 = -1001;
fn update(m: Value, actor: i64, id: i64, at: i64, topic: i64) -> Value {
    let mut m = m;
    m["chat"] = chat_info(G);
    m["message_id"] = json!(id);
    m["from"] = json!({"id":actor});
    m["date"] = json!(at);
    if topic > 0 {
        m["message_thread_id"] = json!(topic);
        m["is_topic_message"] = json!(true);
    }
    json!({if m["edit_date"].is_i64() {"edited_message"}else{"message"}:m})
}

#[tokio::test]
async fn late_edits_use_telegram_timestamps_links_and_attachments_but_ignore_plain_text()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.bot_admin();
    f.click(10, 10, "t:-1001:editMode.late").await?;
    let cfg = f.app.config(G)?;
    assert_eq!(cfg["editDelay"], 60);
    assert_eq!(cfg["deleteLateEdits"], true);
    for (i,payload) in [
        json!({"edit_date":159,"text":"https://example.net"}),
        json!({"edit_date":160,"text":"https://example.net"}),
        json!({"edit_date":600,"text":"Исправил текст"}),
        json!({"edit_date":160,"photo":[{"file_id":"f"}],"caption":"Фото"}),
        json!({"edit_date":160,"text":"😀 тут","entities":[{"type":"text_link","offset":3,"length":3,"url":"https://t.me/other"}]}),
        json!({"edit_date":99,"video":{"file_id":"file"}}),
        json!({"edit_date":600,"text":"https://example.org"}),
    ].into_iter().enumerate() {
        let uid=if i==6 {10}else{42};
        f.app.update(&update(payload,uid,i as i64+1,100,0),700).await?;
    }
    let ids = f
        .requests("deleteMessage")
        .into_iter()
        .map(|m| num(&m["message_id"]))
        .collect::<Vec<_>>();
    assert_eq!(ids, [2, 4, 5]);
    assert!(f.requests("banChatMember").is_empty());
    assert!(f.requests("sendMessage").is_empty());
    f.click(10, 10, "e:-1001:editDelay").await?;
    f.message(10, 10, 26, "1м 10с").await?;
    assert_eq!(f.app.config(G)?["editDelay"], 70);
    f.click(10, 10, "t:-1001:editMode.all").await?;
    assert_eq!(f.app.config(G)?["deleteLateEdits"], false);
    assert_eq!(f.app.config(G)?["deleteEdited"], true);
    f.click(10, 10, "t:-1001:editMode.off").await?;
    assert_eq!(f.app.config(G)?["deleteEdited"], false);
    Ok(())
}
#[tokio::test]
async fn a_late_edit_cannot_hide_a_stronger_matching_rule_or_reissue_a_command() -> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        G,
        &json!({"deleteLateEdits":true,"editDelay":60,"words":"warn",
        "silent":true,"wordsDelete":false,"bannedWords":["слово"],"keepMessages":true}),
        90,
    )?;
    f.app
        .update(
            &update(
                json!({"text":"/ban 45 слово https://example.net","edit_date":201}),
                42,
                1,
                100,
                0,
            ),
            250,
        )
        .await?;
    assert_eq!(f.requests("deleteMessage").len(), 1);
    assert_eq!(f.app.store.member(G, 42)?["warns"], 1);
    assert!(f.requests("banChatMember").is_empty());
    Ok(())
}

#[tokio::test]
async fn correction_tips_are_private_in_the_original_topic_and_rate_limited_per_author()
-> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        G,
        &json!({"editHints":true,"flood":"off","floodDelete":false}),
        90,
    )?;
    for (i, (raw, who, topic)) in [
        ("Сегодня в шесть", 42, 30),
        ("*завтра", 43, 30),
        ("*завтра", 42, 40),
        ("*выделение*", 42, 30),
        ("* пункт списка", 42, 30),
        ("завтра*", 42, 30),
        ("*сегодня", 42, 30),
        ("текст", 10, 30),
        ("*исправление", 10, 30),
    ]
    .into_iter()
    .enumerate()
    {
        let t = 100 + i as i64;
        f.app
            .update(
                &update(json!({"text":raw}), who, 50 + i as i64, t, topic),
                t,
            )
            .await?;
    }
    let replies = f.requests("sendMessage");
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["chat_id"], G);
    assert_eq!(replies[0]["message_thread_id"], 30);
    assert_eq!(
        replies[0]["ephemeral_message_parameters"]["receiver_user_id"],
        42
    );
    assert!(f.requests("deleteMessage").is_empty());
    Ok(())
}

#[tokio::test]
async fn expired_or_unrelated_corrections_never_prompt_and_failed_tips_never_go_public()
-> Result<()> {
    let mut f = Fixture::new()?;
    let base = f.app.api.mock.take().unwrap();
    f.app.api.mock = Some(Box::new(move |method, body| {
        let v = base(method, body)?;
        if method == "sendMessage" {
            anyhow::bail!("Недоступно.")
        }
        Ok(v)
    }));
    f.app.store.save(G, &json!({"editHints":true}), 90)?;
    f.app
        .update(&update(json!({"text":"опечатка"}), 42, 11, 100, 0), 100)
        .await?;
    f.app
        .update(&update(json!({"text":"*слово"}), 42, 12, 230, 0), 230)
        .await?;
    f.app
        .update(
            &update(
                json!({"text":"слово*","reply_to_message":{"message_id":12,"from":{"id":43}}}),
                42,
                13,
                231,
                0,
            ),
            231,
        )
        .await?;
    assert!(f.requests("sendMessage").is_empty());
    f.app
        .update(&update(json!({"text":"*наконец"}), 42, 14, 232, 0), 232)
        .await?;
    let replies = f.requests("sendMessage");
    assert_eq!(replies.len(), 1);
    assert_eq!(
        replies[0]["ephemeral_message_parameters"]["receiver_user_id"],
        42
    );
    Ok(())
}
