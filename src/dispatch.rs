//! A guard query has ten seconds including time in the polling queue.
//! Run it alongside messages in unrelated chats. Only the ordered reader
//! advances the durable Telegram cursor, one completed update at a time.
use crate::{
    Value,
    app::{App, num},
};
use anyhow::Result;
use chrono::Utc;
use futures_util::{StreamExt, stream};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::oneshot;

fn applicant(update: &Value) -> Option<(i64, i64)> {
    let request = &update["chat_join_request"];
    let group = num(&request["chat"]["id"]);
    let user = num(&request["from"]["id"]);
    (group < 0 && user > 0 && request["query_id"].as_str().is_some_and(|s| !s.is_empty()))
        .then_some((group, user))
}

// Private messages and callbacks can edit settings or lists across chats.
// Chat migration, ordinary join requests and membership events affect
// permissions and ongoing challenges. Keep all of them as global barriers.
fn group_message(update: &Value) -> Option<(i64, i64)> {
    let m = update
        .get("message")
        .or_else(|| update.get("edited_message"))?;
    let group = num(&m["chat"]["id"]);
    let user = num(&m["from"]["id"]);
    (group < 0
        && user > 0
        && matches!(m["chat"]["type"].as_str(), Some("group" | "supergroup"))
        && m["sender_chat"].is_null()
        && m["migrate_from_chat_id"].is_null()
        && m["migrate_to_chat_id"].is_null()
        && !crate::cleanup::is_service(m))
    .then_some((group, user))
}

#[derive(Default)]
struct Affected {
    groups: BTreeSet<i64>,
    users: BTreeSet<i64>,
}

fn segment(app: &App, updates: &[&Value]) -> Result<usize> {
    let mut regular = Affected::default();
    let mut guards = Affected::default();
    let mut checked = BTreeSet::new();
    for (index, update) in updates.iter().enumerate() {
        if let Some((chat, user)) = applicant(update) {
            if regular.groups.contains(&chat) || regular.users.contains(&user) {
                return Ok(index);
            }
            // A seemingly independent moderation command might remove this
            // applicant from a group whose membership is required for entry.
            if checked.insert(chat) {
                let required = crate::subscriptions::ids(&app.store.config(chat)?);
                if required.iter().any(|g| regular.groups.contains(g)) {
                    return Ok(index);
                }
                guards.groups.extend(required);
            }
            guards.groups.insert(chat);
            guards.users.insert(user);
        } else if let Some((chat, user)) = group_message(update) {
            if guards.groups.contains(&chat) || guards.users.contains(&user) {
                return Ok(index);
            }
            regular.groups.insert(chat);
            regular.users.insert(user);
        } else {
            return Ok(index.max(1));
        }
    }
    Ok(updates.len())
}

impl App {
    async fn dispatch_one(&self, update: &Value) {
        let now = Utc::now().timestamp();
        if let Err(e) = self.update(update, now).await {
            eprintln!("Не удалось обработать событие {}: {e}", update["update_id"]);
        }
    }

    async fn ordered_segment<'a, F: Future<Output = ()>>(
        &self,
        updates: &[&'a Value],
        key: &str,
        offset: &mut i64,
        stop: &crate::Stop,
        dispatch: impl Fn(&'a Value) -> F,
    ) -> Result<()> {
        let mut jobs = BTreeMap::<_, Vec<_>>::new();
        let ordered: Vec<_> = updates
            .iter()
            .map(|&update| {
                let wait = applicant(update).map(|(_, who)| {
                    let (done, wait) = oneshot::channel();
                    jobs.entry(who).or_default().push((update, done));
                    wait
                });
                (update, wait)
            })
            .collect();

        // Start with the oldest applicant in the batch, not the smallest ID.
        // A person can apply to two linked groups in the same batch.
        let mut batches: Vec<_> = jobs.into_values().collect();
        batches.sort_unstable_by_key(|requests| num(&requests[0].0["update_id"]));
        let send = &dispatch;
        let guards = stream::iter(batches).for_each_concurrent(12, |requests| async move {
            for (update, done) in requests {
                if stop.requested() {
                    break;
                }
                send(update).await;
                let _ = done.send(());
            }
        });
        let reader = async {
            for (update, wait) in ordered {
                if let Some(wait) = wait {
                    // A shutdown can cancel jobs that have not yet started.
                    if wait.await.is_err() {
                        break;
                    }
                } else {
                    if stop.requested() {
                        break;
                    }
                    send(update).await;
                }
                // A restart before the cursor catches up is safe for guards.
                // request() records each query ID before reporting completion.
                *offset = num(&update["update_id"]) + 1;
                self.store
                    .put(key, &json!(*offset), Utc::now().timestamp() + 6 * 86400)?;
            }
            Ok(())
        };
        let ((), result) = tokio::join!(biased; guards,reader);
        result
    }

    pub(crate) async fn dispatch_batch(
        &self,
        batch: &[Value],
        key: &str,
        mut offset: i64,
        stop: &crate::Stop,
    ) -> Result<i64> {
        let mut floor = offset;
        let selected: Vec<_> = batch
            .iter()
            .filter(|v| {
                let Some(id) = v["update_id"].as_i64() else {
                    return false;
                };
                if id < floor || id == i64::MAX {
                    return false;
                }
                floor = id + 1;
                true
            })
            .collect();
        let mut pending = selected.as_slice();
        while !pending.is_empty() && !stop.requested() {
            let (work, rest) = pending.split_at(segment(self, pending)?);
            self.ordered_segment(work, key, &mut offset, stop, |update| {
                self.dispatch_one(update)
            })
            .await?;
            pending = rest;
        }
        Ok(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Api, Stop, Store};
    use std::cell::RefCell;
    use tokio::sync::Notify;
    use tokio::time::{Duration, timeout};

    fn example() -> Result<App> {
        Ok(App {
            api: Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?,
            store: Store::open(":memory:")?,
            bot: json!({"id":999}),
            models: None,
        })
    }

    fn ordinary(n: i64, g: i64, u: i64) -> Value {
        json!({"update_id":n, "message":{"chat":{"id":g,"type":"supergroup"},
             "from":{"id":u}, "message_id":n,"text":"Проверка"}})
    }

    fn request(n: i64, g: i64, u: i64) -> Value {
        json!({"update_id":n, "chat_join_request":{"chat":{"id":g,"type":"supergroup"},
             "from":{"id":u},"query_id":format!("query{n}")}})
    }

    #[test]
    fn permissions_applicants_and_required_memberships_keep_their_telegram_order() -> Result<()> {
        let app = example()?;
        let guard = request(2, -1001, 10);
        let free = ordinary(1, -1002, 42);
        assert_eq!(segment(&app, &[&free, &guard])?, 2);
        assert_eq!(segment(&app, &[&guard, &free])?, 2);
        let mut migration = free.clone();
        migration["message"]["migrate_from_chat_id"] = json!(-1001);
        let mut service = free.clone();
        service["message"]["new_chat_members"] = json!([{"id":10}]);
        let mut different = request(1, -3000, 43);
        different["chat_join_request"]["query_id"] = Value::Null;
        for blocker in [
            ordinary(1, -1001, 42),
            ordinary(1, -1002, 10),
            json!({"message":{"chat":{"id":42,"type":"private"},"from":{"id":42}}}),
            json!({"callback_query":{"data":"t:-1002:botGuard"}}),
            json!({"my_chat_member":{}}),
            json!({"chat_member":{}}),
            migration,
            service,
            different,
        ] {
            assert_eq!(segment(&app, &[&blocker, &guard])?, 1, "{blocker}");
            assert_eq!(segment(&app, &[&guard, &blocker])?, 1, "{blocker}");
        }
        app.store.save(
            -1001,
            &json!({"requiredChannel":-1003,"requiredChats":[-1002]}),
            1,
        )?;
        assert_eq!(segment(&app, &[&free, &guard])?, 1);
        assert_eq!(segment(&app, &[&guard, &free])?, 1);
        assert_eq!(segment(&app, &[&ordinary(1, -1003, 50), &guard])?, 1);
        Ok(())
    }

    #[tokio::test]
    async fn a_blocked_message_does_not_hold_a_guard_in_an_unrelated_group() -> Result<()> {
        let app = example()?;
        let (_signal, stop) = Stop::channel();
        let first = ordinary(7, -1005, 10);
        let guard = request(8, -1001, 42);
        let again = request(9, -1002, 42);
        let batch = [&first, &guard, &again];
        assert_eq!(segment(&app, &batch)?, 3);
        let cursor = "offset:race";
        let mut offset = 7;
        let started = Notify::new();
        let done = Notify::new();
        let events = RefCell::new(vec![]);
        let action = |u: &Value| {
            let id = num(&u["update_id"]);
            let (app, started, done, events) = (&app, &started, &done, &events);
            async move {
                match id {
                    7 => {
                        started.notify_one();
                        done.notified().await;
                        // Finishing the following guards cannot acknowledge 7.
                        assert!(app.store.get(cursor, 0).unwrap().is_null());
                    }
                    8 => started.notified().await,
                    9 => done.notify_one(),
                    _ => unreachable!(),
                }
                events.borrow_mut().push(id);
            }
        };
        timeout(
            Duration::from_secs(2),
            app.ordered_segment(&batch, cursor, &mut offset, &stop, action),
        )
        .await??;
        assert_eq!(*events.borrow(), [8, 9, 7]);
        assert_eq!(app.store.get(cursor, 0)?, 10);
        assert_eq!(offset, 10);
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_cannot_skip_an_earlier_unstarted_message() -> Result<()> {
        let app = example()?;
        let (signal, stop) = Stop::channel();
        let first = ordinary(1, -1002, 10);
        let second = request(2, -1001, 42);
        let third = request(3, -1001, 42);
        let mut offset = 1;
        let events = RefCell::new(vec![]);
        app.ordered_segment(
            &[&first, &second, &third],
            "offset:test",
            &mut offset,
            &stop,
            |u| {
                events.borrow_mut().push(num(&u["update_id"]));
                signal.send(true).unwrap();
                std::future::ready(())
            },
        )
        .await?;
        assert_eq!(events.into_inner(), [2]);
        assert_eq!(offset, 1);
        assert!(app.store.get("offset:test", 0)?.is_null());
        Ok(())
    }
}
