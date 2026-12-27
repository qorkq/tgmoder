use super::*;

const G: i64 = -1001;
fn welcome(ids: &[i64], at: i64, mid: i64) -> Value {
    let people = ids
        .iter()
        .map(|uid| json!({"id":uid,"first_name":"Тест"}))
        .collect::<Vec<_>>();
    json!({"message":{"chat":chat_info(G),"from":{"id":ids[0]},"message_id":mid,"date":at,"new_chat_members":people}})
}

fn departure(who: i64, from: i64, at: i64, mid: i64) -> Value {
    json!({"message":{"chat":chat_info(G),"from":{"id":from},"message_id":mid,"date":at,"left_chat_member":{"id":who}}})
}

#[tokio::test]
async fn quick_exit_only_removes_the_members_own_group_greeting_and_service_posts() -> Result<()> {
    for member_first in [false, true] {
        let mut f = Fixture::new()?;
        let base = f.app.api.mock.take().unwrap();
        let mid = Cell::new(50);
        f.app.api.mock = Some(Box::new(move |method, body| {
            let mut answer = base(method, body)?;
            if matches!(method, "sendPhoto" | "sendMessage") && body["chat_id"] == G {
                let current = mid.get();
                mid.set(current + 1);
                answer = json!({"message_id":current});
            }
            Ok(answer)
        }));
        f.app.store.save(
            G,
            &json!({"welcomeOn":true,"welcome":"м".repeat(1150),"goodbyeOn":true,
            "attachments":{"welcome":{"type":"photo","file_id":"photo"}}}),
            85,
        )?;
        f.click(10, 10, "t:-1001:quickClean.on").await?;
        assert_eq!(f.app.config(G)?["quickClean"], true);
        assert_eq!(f.app.config(G)?["lockRejoin"], false);
        if member_first {
            f.app
                .update(&member_arrival(G, 42, 42, 100, "link"), 100)
                .await?;
        }
        f.app.update(&welcome(&[42], 100, 30), 100).await?;
        if !member_first {
            f.app
                .update(&member_arrival(G, 42, 42, 100, "link"), 100)
                .await?;
        }
        f.app.update(&welcome(&[43], 102, 31), 102).await?;
        assert_eq!(f.events_in("sendPhoto", G).len(), 2);
        if member_first {
            f.app
                .update(&member_arrival(G, 42, 42, 110, "leave"), 110)
                .await?;
        }
        f.app.update(&departure(42, 42, 110, 32), 110).await?;
        if !member_first {
            f.app
                .update(&member_arrival(G, 42, 42, 110, "leave"), 110)
                .await?;
        }
        assert_eq!(
            f.events_in("deleteMessages", G),
            [json!({"chat_id":G,"message_ids":[50,51,30]})]
        );
        assert_eq!(
            f.events_in("deleteMessage", G),
            [json!({"chat_id":G,"message_id":32})]
        );
        assert_eq!(f.events_in("sendMessage", G).len(), 2);
        assert_eq!(
            f.app.store.get("notice:-1001:-1001:welcome", 110)?,
            json!([52, 53])
        );
        assert!(f.requests("banChatMember").is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn quick_cleanup_respects_bulk_joins_staff_actions_old_events_and_distinct_sessions()
-> Result<()> {
    let f = Fixture::new()?;
    f.app.store.save(
        G,
        &json!({"quickClean":true,"quickWindow":90,"goodbyeOn":true,"goodbye":"До встречи"}),
        80,
    )?;
    f.app.update(&welcome(&[42, 43], 100, 10), 100).await?;
    f.app.update(&departure(42, 42, 101, 11), 101).await?;
    assert!(f.requests("deleteMessages").is_empty());
    assert_eq!(f.requests("deleteMessage")[0]["message_id"], 11);
    f.app.update(&departure(43, 10, 110, 12), 110).await?;
    f.app.update(&welcome(&[42], 120, 13), 120).await?;
    f.app.update(&departure(42, 42, 210, 14), 219).await?;
    assert_eq!(f.events_in("sendMessage", G).len(), 2);
    assert_eq!(f.requests("deleteMessage").len(), 1);
    assert!(f.requests("deleteMessages").is_empty());
    f.app.update(&welcome(&[42], 240, 15), 240).await?;
    f.app.update(&departure(42, 42, 248, 16), 248).await?;
    assert_eq!(f.requests("deleteMessages")[0]["message_ids"], json!([15]));
    assert_eq!(f.requests("deleteMessage")[1]["message_id"], 16);
    Ok(())
}

#[tokio::test]
async fn quick_cleanup_never_deletes_the_private_greeting_or_reuses_a_previous_entry() -> Result<()>
{
    let f = Fixture::new()?;
    f.app.store.save(
        G,
        &json!({"quickClean":true,"welcomeOn":true,"approvalWelcome":"immediate",
        "welcome":"Здравствуйте","goodbyeOn":true,"goodbyePrivate":true,"goodbye":"Пока"}),
        80,
    )?;
    f.app.update(&json!({"chat_join_request":{"chat":chat_info(G),"from":{"id":42},"date":85,"user_chat_id":42000}}),90).await?;
    f.app
        .update(&member_arrival(G, 42, 42, 92, "request"), 92)
        .await?;
    f.app
        .update(&member_arrival(G, 42, 42, 93, "leave"), 93)
        .await?;
    assert_eq!(f.events_in("sendMessage", 42000).len(), 1);
    assert_eq!(f.events_in("sendMessage", 42).len(), 1);
    assert!(f.requests("deleteMessages").is_empty());
    assert!(f.requests("deleteMessage").is_empty());
    Ok(())
}
