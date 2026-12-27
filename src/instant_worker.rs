//! List enforcement runs outside message polling. A connection is inert
//! until its group owner enables it explicitly in the private chat.
use crate::{
    api,
    app::{App, num, present, text},
    audit::Event,
    moderation::restriction_key,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::time::Instant;
use tgmoderator::storage::{ListResult, ListTask};

impl App {
    fn retry_list_check(&self, task: &ListTask, e: &anyhow::Error, now: i64) -> Result<()> {
        if let Some(wait) = api::retry_after(e) {
            self.store.retry_list_task(task, now + wait.max(1), true)
        } else if task.attempts < 3 && !api::rejected(e, "getChatMember", 400) {
            self.store
                .retry_list_task(task, now + 15 * (task.attempts + 1), false)
        } else {
            self.store.finish_list_task(task, ListResult::Failed)
        }
    }

    pub(crate) async fn instant_step(&self, now: i64) -> Result<()> {
        let start = Instant::now();
        let Some(task) = self.store.next_list_task(now)? else {
            return Ok(());
        };
        let group = task.group;
        let id = task.member;
        if id == num(&self.bot["id"]) || !self.store.list_task_current(&task, now)? {
            return self.store.finish_list_task(&task, ListResult::Skipped);
        }

        let member = |uid: i64| {
            self.api
                .call("getChatMember", json!({"chat_id":group,"user_id":uid}))
        };
        let checks = tokio::try_join!(
            self.api.call("getChat", json!({"chat_id":group})),
            member(task.owner),
            member(num(&self.bot["id"])),
            member(id)
        );
        let (chat, owner, bot, target) = match checks {
            Ok(values) => values,
            Err(e) => {
                if api::rejected(&e, "getChatMember", 403) || api::rejected(&e, "getChat", 403) {
                    return self.store.pause_instant(group, Some(&task.permit));
                }
                return self.retry_list_check(&task, &e, now);
            }
        };
        if chat["id"] != group
            || chat["type"] != "supergroup"
            || owner["user"]["id"] != task.owner
            || owner["status"] != "creator"
            || bot["user"]["id"] != self.bot["id"]
            || bot["status"] != "administrator"
            || bot["can_restrict_members"] != true
        {
            return self.store.pause_instant(group, Some(&task.permit));
        }
        if target["user"]["id"] != id
            || target["user"]["is_bot"] == true
            || !present(&target)
            || !matches!(text(&target["status"]), "member" | "restricted")
        {
            return self.store.finish_list_task(&task, ListResult::Skipped);
        }
        let current = now + start.elapsed().as_secs() as i64;
        let key = restriction_key(group, id);
        let prior = self.store.get(&key, 0)?;
        if !self.store.claim_list_task(&task, current)? {
            return self.store.finish_list_task(&task, ListResult::Skipped);
        }
        // Never translate a relative interval back to an absolute deadline
        // after waiting on Telegram. Zero here is an explicitly permanent row.
        let result = self
            .api
            .call(
                "banChatMember",
                json!({
                    "chat_id":group,"user_id":id,"until_date":task.expires
                }),
            )
            .await;
        match result {
            Ok(Value::Bool(true)) => {}
            Err(e) if api::retry_after(&e).is_some() => {
                return self.retry_list_check(&task, &e, current);
            }
            _ => return self.store.finish_list_task(&task, ListResult::Failed),
        }
        if self.store.get(&key, 0)? == prior && self.store.upgraded_to(group)?.is_none() {
            let ticket = json!({"action":"ban","group":group,"id":id,"issued":current,"until":task.expires,
                "moderator":id,"reason":"Общий чёрный список","stamp":format!("{:032x}",rand::random::<u128>())});
            self.store.put(&key, &ticket, task.expires)?;
        }
        self.store.finish_list_task(&task, ListResult::Banned)?;
        let cfg = self.config(group)?;
        let ctx = self.context(&chat, &target["user"], &Value::Null, &cfg, "user", current);
        let period = if task.expires == 0 {
            "без срока".into()
        } else {
            let time = chrono::DateTime::from_timestamp(task.expires, 0).unwrap();
            format!("до {}", time.format("%d.%m.%Y %H:%M UTC"))
        };
        ctx.event(
            Event::Automatic,
            &format!("⚡ Блокировка по общему чёрному списку\nУчастник [{id}] · {period}"),
        )
        .await;
        Ok(())
    }
}
