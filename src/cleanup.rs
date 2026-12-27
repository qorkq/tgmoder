//! Group message retention, timed deletions and single-use cleanup previews.
use crate::app::{App, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[path = "range_cleanup.rs"]
mod range_cleanup;

const TTL: i64 = 48 * 60 * 60;
const CONFIRM_SECONDS: i64 = 120;

fn limit(config: &Value) -> i64 {
    config["deleteLimit"].as_i64().unwrap_or(20).clamp(1, 100)
}

fn button(label: &str, data: String) -> Value {
    json!({"text":label,"callback_data":data})
}

fn screen(body: &str, rows: Vec<Vec<Value>>) -> Value {
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

fn tr<'a>(en: bool, ru: &'a str, english: &'a str) -> &'a str {
    if en { english } else { ru }
}

pub fn render(chat: i64, config: &Value, page: &str) -> Option<Value> {
    let en = config["lang"] == "en";
    let go = |label: &str, target: &str| vec![button(label, format!("s:{chat}:{target}"))];
    let back = |target: &str| go(tr(en, "🔙 Назад", "🔙 Back"), target);
    let toggle = |label: &str, key: &str| {
        let mark = if config[key] == true { "✅" } else { "❌" };
        vec![button(
            &format!("{label} {mark}"),
            format!("t:{chat}:{key}"),
        )]
    };
    let edit = |label: &str, key: &str| vec![button(label, format!("e:{chat}:{key}"))];
    let preview = |scope: &str| {
        vec![button(
            tr(en, "👀 Предпросмотр", "👀 Preview"),
            format!("clean:{chat}:preview:{scope}"),
        )]
    };
    let simple =
        |body: &str, label: &str, key: &str| screen(body, vec![toggle(label, key), back("delete")]);
    let result = match page {
        "delete" => screen(
            tr(
                en,
                "🗑 <b>Удаление сообщений</b>\nКакие сообщения вы хотите удалить с помощью бота?",
                "🗑 <b>Message deletion</b>\nWhich messages should the bot delete?",
            ),
            vec![
                go(tr(en, "🤖 Команды", "🤖 Commands"), "delete_commands"),
                go(tr(en, "🤫 Полная тишина", "🤫 Global silence"), "silence"),
                go(
                    tr(en, "🔕 Уведомления о наказаниях", "🔕 Penalty notices"),
                    "delete_silent",
                ),
                go(
                    tr(en, "✍️ Проверка редактирования", "✍️ Edited messages"),
                    "delete_edited",
                ),
                go(
                    tr(en, "💥 Системные сообщения", "💥 Service messages"),
                    "delete_service",
                ),
                go(
                    tr(en, "🕗 Удаление по таймеру", "🕗 Timed deletion"),
                    "delete_timer",
                ),
                go(
                    tr(en, "📓 Массовое удаление", "📓 Bulk deletion"),
                    "delete_bulk",
                ),
                go(
                    tr(en, "💥 Удаление всех сообщений", "💥 Delete all messages"),
                    "delete_all",
                ),
                go(
                    tr(en, "♻️ Автоудаление сообщений", "♻️ Auto-delete messages"),
                    "delete_auto",
                ),
                back("main"),
            ],
        ),
        "delete_commands" => simple(
            tr(
                en,
                "🤖 <b>Команды</b>\n\nПосле выполнения команды бот удалит из группы сообщение с этой командой.",
                "🤖 <b>Commands</b>\n\nRemove commands from the group after processing them.",
            ),
            tr(en, "🗑 Удалять команды", "🗑 Delete commands"),
            "deleteCommands",
        ),
        "delete_silent" => simple(
            tr(
                en,
                "🔕 <b>Уведомления о наказаниях</b>\n\nБот продолжит модерировать группу без уведомлений об автоматических наказаниях.",
                "🔕 <b>Penalty notices</b>\n\nKeep moderating without posting automatic penalties to the group.",
            ),
            tr(en, "🔕 Скрывать уведомления", "🔕 Hide notices"),
            "silent",
        ),
        "delete_edited" => simple(
            tr(
                en,
                "✍️ <b>Проверка редактирования</b>\n\nУдалять сообщения обычных участников после любого изменения текста или подписи.",
                "✍️ <b>Edited messages</b>\n\nDelete regular members’ messages after any edit to the text or caption.",
            ),
            tr(en, "🗑 Удалять после изменения", "🗑 Delete after editing"),
            "deleteEdited",
        ),
        "delete_service" => screen(
            tr(
                en,
                "💥 <b>Системные сообщения</b>\n\nВыберите события, уведомления о которых нужно удалять. Если включены все события, отдельные настройки не влияют на удаление.",
                "💥 <b>Service messages</b>\n\nSelect which group events to remove. The all-events switch overrides individual choices.",
            ),
            vec![
                toggle(tr(en, "💥 Все события", "💥 All events"), "deleteService"),
                toggle(tr(en, "👋 Вход в группу", "👋 Joins"), "deleteJoins"),
                toggle(
                    tr(en, "🚪 Выход из группы", "🚪 Departures"),
                    "deleteLeaves",
                ),
                toggle(tr(en, "📌 Закрепление сообщения", "📌 Pins"), "deletePins"),
                back("delete"),
            ],
        ),
        "delete_timer" => {
            let delay = num(&config["deleteAfter"]);
            let status = match (delay, en) {
                (0, _) => tr(en, "Выкл ❌", "Off ❌").to_owned(),
                (_, true) => format!("{delay} sec"),
                (_, false) => format!("{delay} сек."),
            };
            let body = tr(
                en,
                "🕗 <b>Удаление по таймеру</b>\n\nТаймер действует на новые сообщения. Чтобы отменить все таймеры в группе, задайте 0. Удаление у границы 48 часов может начаться на несколько секунд раньше.",
                "🕗 <b>Timed deletion</b>\n\nThe timer applies to new messages. Enter 0 to cancel all timers in the group. At the 48-hour limit deletion may start a few seconds early.",
            );
            screen(
                &format!("{body}\n\n🕗 <b>{status}</b>"),
                vec![
                    edit(tr(en, "✍️ Установить время", "✍️ Set delay"), "deleteAfter"),
                    back("delete"),
                ],
            )
        }
        "delete_bulk" | "delete_all" => {
            let all = page == "delete_all";
            let title = if all {
                tr(en, "💥 Удаление всех сообщений", "💥 Delete all messages").to_owned()
            } else {
                format!(
                    "{} · {}",
                    tr(en, "📓 Массовое удаление", "📓 Bulk deletion"),
                    limit(config)
                )
            };
            let details = tr(
                en,
                "Для удаления доступны только сообщения этой группы, которые бот получил за последние 48 часов. Перед удалением бот покажет количество сообщений и попросит подтверждение.",
                "Only messages received by the bot in this group in the last 48 hours are available. Review the count and confirm before deleting.",
            );
            let mut rows = vec![];
            if !all {
                rows.push(edit(
                    tr(en, "✍️ Изменить количество", "✍️ Set message count"),
                    "deleteLimit",
                ));
            }
            rows.push(preview(if all { "all" } else { "last" }));
            rows.push(back("delete"));
            screen(&format!("<b>{title}</b>\n\n{details}"), rows)
        }
        "delete_auto" => simple(
            tr(
                en,
                "♻️ <b>Автоудаление сообщений</b>\n\nПо умолчанию бот удаляет сообщения нарушителей. Их можно оставить в чате при выдаче наказания. У фильтров со своей настройкой удаления она имеет приоритет.",
                "♻️ <b>Auto-delete messages</b>\n\nBy default the bot removes offending messages. You can keep them when applying a penalty. Individual filter settings take precedence.",
            ),
            tr(
                en,
                "Оставлять сообщения нарушителей",
                "Keep offending messages",
            ),
            "keepMessages",
        ),
        _ => return None,
    };
    Some(result)
}

pub fn remove_service(m: &Value, config: &Value) -> bool {
    let all = config["deleteService"] == true;
    [
        ("new_chat_members", "deleteJoins"),
        ("left_chat_member", "deleteLeaves"),
        ("pinned_message", "deletePins"),
    ]
    .iter()
    .any(|&(event, key)| !m[event].is_null() && (all || config[key] == true))
        || all
            && [
                "group_chat_created",
                "supergroup_chat_created",
                "new_chat_title",
                "new_chat_photo",
                "delete_chat_photo",
                "video_chat_started",
                "video_chat_ended",
                "video_chat_scheduled",
                "video_chat_participants_invited",
                "forum_topic_created",
                "forum_topic_edited",
                "forum_topic_closed",
                "forum_topic_reopened",
                "general_forum_topic_hidden",
                "general_forum_topic_unhidden",
                "message_auto_delete_timer_changed",
                "migrate_from_chat_id",
                "migrate_to_chat_id",
                "boost_added",
                "chat_background_set",
                "proximity_alert_triggered",
            ]
            .iter()
            .any(|key| !m[*key].is_null())
}

fn can_delete(member: &Value) -> bool {
    member["status"] == "creator"
        || (member["status"] == "administrator" && member["can_delete_messages"] == true)
}

impl App {
    pub fn track_message(&self, m: &Value, config: &Value, now: i64) -> Result<()> {
        let chat = num(&m["chat"]["id"]);
        let id = num(&m["message_id"]);
        let sent = num(&m["date"]);
        if !matches!(text(&m["chat"]["type"]), "group" | "supergroup")
            || chat >= 0
            || id <= 0
            || sent <= 0
            || sent <= now - TTL
            || sent > now + 30
            || !m["edit_date"].is_null()
        {
            return Ok(());
        }
        // The Bot API requires age strictly below 48h. Allow the polling
        // interval and a few seconds for the last possible network request.
        let delay = num(&config["deleteAfter"]).clamp(0, TTL - 10);
        let due = if delay > 0 { sent + delay } else { 0 };
        self.store
            .track_deletion(chat, id, sent, due, range_cleanup::topic(m))
    }

    pub(crate) async fn delete_batch(&self, chat: i64, ids: &[i64]) -> Result<()> {
        let ok = self
            .api
            .call("deleteMessages", json!({"chat_id":chat,"message_ids":ids}))
            .await?;
        ensure!(ok == true, "Telegram не подтвердил удаление.");
        self.store.finish_deletions(chat, ids, None)
    }

    pub async fn sweep_deletions(&self, now: i64) -> Result<()> {
        let mut groups = BTreeMap::<i64, Vec<i64>>::new();
        for (chat, message_id) in self.store.due_deletions(now)? {
            groups.entry(chat).or_default().push(message_id);
        }
        for (chat, ids) in groups {
            for batch in ids.chunks(100) {
                if let Err(err) = self.delete_batch(chat, batch).await {
                    eprintln!("Удаление по таймеру: {err}");
                    self.store.finish_deletions(chat, batch, Some(now + 60))?;
                }
            }
        }
        Ok(())
    }

    async fn cleanup_rights(&self, chat: i64, user: i64) -> Result<()> {
        let admin = self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":user}))
            .await?;
        ensure!(
            can_delete(&admin),
            "Нет доступа к удалению сообщений в этой группе."
        );
        let bot = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":chat,"user_id":self.bot["id"]}),
            )
            .await?;
        ensure!(
            can_delete(&bot),
            "Добавьте бота в администраторы с правом удаления сообщений."
        );
        Ok(())
    }

    pub async fn cleanup_callback(&self, q: &Value, now: i64) -> Result<String> {
        let data = text(&q["data"]);
        let msg = &q["message"];
        let source = num(&msg["chat"]["id"]);
        let mid = num(&msg["message_id"]);
        let actor = num(&q["from"]["id"]);
        let mut parts = data.split(':');
        let prefix = parts.next();
        let chat = parts
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let action = parts.next().unwrap_or("");
        let arg = parts.next().unwrap_or("");
        ensure!(
            prefix == Some("clean")
                && chat < 0
                && actor > 0
                && mid > 0
                && num(&self.bot["id"]) > 0
                && msg["from"]["id"] == self.bot["id"]
                && (source == chat && matches!(text(&msg["chat"]["type"]), "group" | "supergroup")
                    || source == actor && msg["chat"]["type"] == "private")
                && parts.next().is_none()
                && !arg.is_empty(),
            "Эта кнопка недоступна в данном чате."
        );
        // Telegram warns that clients can submit arbitrary callback data.
        if let Some(rows) = msg["reply_markup"]["inline_keyboard"].as_array() {
            ensure!(
                rows.iter()
                    .filter_map(Value::as_array)
                    .flatten()
                    .any(|b| b["callback_data"] == data),
                "Эта кнопка устарела."
            );
        }
        let key = format!("cleanup:{source}:{mid}");
        let config = self.config(chat)?;
        let en = config["lang"] == "en";
        if action == "preview" {
            ensure!(matches!(arg, "all" | "last"), "Эта кнопка устарела.");
            self.cleanup_rights(chat, actor).await?;
            let group = self.api.call("getChat", json!({"chat_id":chat})).await?;
            ensure!(
                num(&group["id"]) == chat && matches!(text(&group["type"]), "group" | "supergroup"),
                "Укажите группу для удаления сообщений."
            );
            let all = arg == "all";
            let snapshot =
                self.store
                    .deletion_preview(chat, now, (!all).then(|| limit(&config)))?;
            let count = num(&snapshot["count"]);
            if count == 0 {
                return Ok(tr(
                    en,
                    "За последние 48 часов сообщений для удаления нет.",
                    "There are no messages to delete in the last 48 hours.",
                )
                .into());
            }
            let nonce = format!("{:024x}", rand::random::<u128>() >> 32);
            let state =
                json!({"chat":chat, "actor":actor, "nonce":nonce, "snapshot":snapshot, "all":all});
            let title = text(&group["title"])
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let body = if en {
                format!(
                    "⚠️ <b>Confirm deletion</b>\n\n{title} · <code>{chat}</code>\nMessages selected in the last 48 hours: <b>{count}</b>.\n\nNew messages are excluded. This cannot be undone. Confirm within 2 minutes."
                )
            } else {
                format!(
                    "⚠️ <b>Подтвердите удаление</b>\n\n{title} · <code>{chat}</code>\nВыбрано сообщений за 48 часов: <b>{count}</b>.\n\nНовые сообщения останутся в чате. Отменить удаление нельзя. Подтверждение действует 2 минуты."
                )
            };
            let mut yes = button(
                tr(en, "🗑 Подтвердить удаление", "🗑 Confirm deletion"),
                format!("clean:{chat}:confirm:{nonce}"),
            );
            yes["style"] = "danger".into();
            let cancel = button(
                tr(en, "✖️ Отмена", "✖️ Cancel"),
                format!("clean:{chat}:cancel:{nonce}"),
            );
            self.store.put(&key, &state, now + CONFIRM_SECONDS)?;
            if let Err(e) = self
                .edit(msg, screen(&body, vec![vec![yes], vec![cancel]]))
                .await
            {
                self.store.consume_preview(&key, &state, now)?;
                return Err(e);
            }
            return Ok(String::new());
        }
        ensure!(
            matches!(action, "confirm" | "cancel"),
            "Эта кнопка устарела."
        );
        let state = self.store.get(&key, now)?;
        ensure!(
            state["chat"] == chat && state["nonce"] == arg,
            "Эта кнопка устарела. Откройте настройки заново."
        );
        ensure!(
            state["actor"] == actor,
            "Кнопка доступна только создателю запроса."
        );
        if action == "confirm" {
            self.cleanup_rights(chat, actor).await?;
        }
        ensure!(
            self.store.consume_preview(&key, &state, now)?,
            "Эта кнопка устарела."
        );
        if action == "cancel" {
            if state["command"].is_string() {
                self.edit(
                    msg,
                    screen(tr(en, "Удаление отменено.", "Deletion cancelled."), vec![]),
                )
                .await?;
                return Ok(String::new());
            }
            let page = if state["all"] == true {
                "delete_all"
            } else {
                "delete_bulk"
            };
            self.edit(msg, render(chat, &config, page).unwrap()).await?;
            return Ok(tr(en, "Удаление отменено.", "Deletion cancelled.").into());
        }
        let mut submitted = 0;
        let mut failed = false;
        let started = std::time::Instant::now();
        loop {
            let current = now + started.elapsed().as_secs() as i64;
            let ids = self
                .store
                .deletion_batch(chat, current, &state["snapshot"])?;
            if ids.is_empty() {
                break;
            }
            if let Err(e) = self.delete_batch(chat, &ids).await {
                eprintln!("Массовое удаление: {e}");
                failed = true;
                break;
            }
            submitted += ids.len();
            if ids.len() < 100 {
                break;
            }
        }
        // deleteMessages may silently skip IDs already absent in the group.
        let body = match (en, failed) {
            (false, false) => format!(
                "🗑 Telegram принял запрос на удаление сообщений. Всего в запросе: {submitted}."
            ),
            (true, false) => format!("🗑 Messages submitted to Telegram for deletion: {submitted}."),
            (false, true) => format!(
                "⚠️ Удаление прервано. Telegram принял сообщений: {submitted}. Проверьте права бота и повторите попытку."
            ),
            (true, true) => format!(
                "⚠️ Deletion stopped. Telegram accepted {submitted} messages. Check the bot’s permissions and try again."
            ),
        };
        let back = button(tr(en, "🔙 Назад", "🔙 Back"), format!("s:{chat}:delete"));
        let rows = if state["command"].is_string() {
            vec![]
        } else {
            vec![vec![back]]
        };
        self.edit(msg, screen(&body, rows)).await?;
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Api;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    use tgmoderator::storage::Store;

    const GROUP: i64 = -1002345678901;
    const NOW: i64 = 1_700_000_000;
    const ACTOR: i64 = 875;
    const BOT: i64 = 998;

    #[derive(Default)]
    struct Requests {
        revoke: Cell<i64>,
        fail: Cell<bool>,
        last_edit: RefCell<Value>,
        deleted: RefCell<Vec<Value>>,
    }

    fn fixture() -> Result<(App, Rc<Requests>)> {
        let requests = Rc::new(Requests::default());
        let calls = requests.clone();
        let mut api = Api::new("998:zzzzzzzzzzzzzzzzzzzzzzz")?;
        api.mock = Some(Box::new(move |method, body| match method {
            "getChat" => {
                Ok(json!({"id":body["chat_id"],"title":"A&B <group>","type":"supergroup"}))
            }
            "getChatMember" => Ok(json!({
                "status":"administrator",
                "can_delete_messages":body["user_id"] != calls.revoke.get(),
            })),
            "editMessageText" => {
                calls.last_edit.replace(body.clone());
                Ok(json!(true))
            }
            "deleteMessages" => {
                ensure!(!calls.fail.get(), "API unavailable");
                calls.deleted.borrow_mut().push(body.clone());
                Ok(json!(true))
            }
            _ => panic!("Unexpected method {method}"),
        }));
        Ok((
            App {
                api,
                store: Store::open(":memory:")?,
                models: None,
                bot: json!({"id":BOT}),
            },
            requests,
        ))
    }

    fn query(data: &str) -> Value {
        json!({"from":{"id":ACTOR},"message":{
            "from":{"id":BOT},"chat":{"id":GROUP,"type":"supergroup"},"message_id":888
        },"data":data})
    }

    fn message(chat: i64, id: i64, date: i64) -> Value {
        json!({"chat":{"id":chat, "type":"supergroup"},"date":date,"message_id":id,"text":"Sample"})
    }

    fn click(req: &Requests, row: usize) -> Value {
        let edit = req.last_edit.borrow();
        let data = text(&edit["reply_markup"]["inline_keyboard"][row][0]["callback_data"]);
        assert!(data.len() <= 64);
        let mut q = query(data);
        q["message"]["reply_markup"] = edit["reply_markup"].clone();
        q
    }

    #[test]
    fn menu_reaches_every_subsection_and_service_switches_are_selective() {
        for lang in ["ru", "en"] {
            let cfg = json!({"lang":lang});
            let root = render(GROUP, &cfg, "delete").unwrap();
            let rows = root["reply_markup"]["inline_keyboard"].as_array().unwrap();
            assert_eq!(rows.len(), 10);
            for row in &rows[..rows.len() - 1] {
                let data = text(&row[0]["callback_data"]);
                let child = crate::panel::view(
                    &json!({"id":GROUP}),
                    &cfg,
                    data.rsplit(':').next().unwrap(),
                );
                let subrows = child["reply_markup"]["inline_keyboard"].as_array().unwrap();
                assert_eq!(
                    subrows.last().unwrap()[0]["callback_data"],
                    format!("s:{GROUP}:delete")
                );
            }
        }
        assert!(render(GROUP, &json!({}), "other").is_none());
        assert!(can_delete(&json!({"status":"creator"})));
        assert!(!can_delete(
            &json!({"status":"member","can_delete_messages":true})
        ));
        for (event, key) in [
            ("new_chat_members", "deleteJoins"),
            ("left_chat_member", "deleteLeaves"),
            ("pinned_message", "deletePins"),
        ] {
            let m = json!({event:{}});
            assert!(remove_service(&m, &json!({key:true})));
            assert!(remove_service(&m, &json!({"deleteService":true})));
            assert!(!remove_service(&m, &json!({})));
        }
        assert!(!remove_service(
            &json!({"pinned_message":{}}),
            &json!({"deleteLeaves":true})
        ));
        assert!(!remove_service(
            &json!({"text":"x"}),
            &json!({"deleteService":true})
        ));
    }

    #[tokio::test]
    async fn preview_is_single_use_and_excludes_late_updates_and_other_groups() -> Result<()> {
        let (app, req) = fixture()?;
        app.store.save(GROUP, &json!({"deleteLimit":2}), NOW)?;
        // The local clock can lag Telegram. An update beyond the preview's
        // timestamp must stay out even if it already has a lower queue ID.
        app.track_message(&message(GROUP, 6, NOW + 1), &Value::Null, NOW)?;
        for i in 1..=3 {
            app.track_message(&message(GROUP, i, NOW - 5 + i), &Value::Null, NOW)?;
            app.track_message(&message(-42, i, NOW - 5 + i), &Value::Null, NOW)?;
        }
        let preview = query(&format!("clean:{GROUP}:preview:last"));
        app.cleanup_callback(&preview, NOW).await?;
        assert!(req.deleted.borrow().is_empty());
        let body = req.last_edit.borrow()["text"].as_str().unwrap().to_owned();
        assert!(body.contains("A&amp;B &lt;group&gt;") && body.contains("<b>2</b>"));
        let confirm = click(&req, 0);
        app.track_message(&message(GROUP, 4, NOW - 3), &Value::Null, NOW)?;
        app.track_message(&message(GROUP, 5, NOW + 1), &Value::Null, NOW + 1)?;
        for field in ["user", "chat", "mid", "bot", "data", "markup"] {
            let mut other = confirm.clone();
            match field {
                "user" => other["from"]["id"] = json!(ACTOR + 1),
                "chat" => other["message"]["chat"]["id"] = json!(-42),
                "mid" => other["message"]["message_id"] = json!(42),
                "bot" => other["message"]["from"]["id"] = json!(BOT + 1),
                "data" => other["data"] = json!(format!("clean:{GROUP}:confirm:fake")),
                _ => other["message"]["reply_markup"]["inline_keyboard"] = json!([]),
            }
            assert!(
                app.cleanup_callback(&other, NOW + 1).await.is_err(),
                "{field}"
            );
        }
        for id in [ACTOR, BOT] {
            req.revoke.set(id);
            assert!(app.cleanup_callback(&confirm, NOW + 1).await.is_err());
        }
        assert!(req.deleted.borrow().is_empty());
        req.revoke.set(0);
        app.cleanup_callback(&confirm, NOW + 1).await?;
        assert!(app.cleanup_callback(&confirm, NOW + 1).await.is_err());
        assert_eq!(
            *req.deleted.borrow(),
            vec![json!({"chat_id":GROUP,"message_ids":[2,3]})]
        );
        assert_eq!(app.store.deletion_preview(-42, NOW + 1, None)?["count"], 3);
        assert_eq!(
            app.store.deletion_preview(GROUP, NOW + 1, None)?["count"],
            4
        );
        Ok(())
    }

    #[tokio::test]
    async fn private_cleanup_needs_fresh_confirmation_and_batches_by_one_hundred() -> Result<()> {
        let (app, req) = fixture()?;
        for id in 1..=204 {
            app.track_message(&message(GROUP, id, NOW), &Value::Null, NOW)?;
        }
        let mut q = query(&format!("clean:{GROUP}:preview:all"));
        let private = json!({"type":"private","id":ACTOR});
        q["message"]["chat"] = private.clone();
        app.cleanup_callback(&q, NOW).await?;
        let mut cancel = click(&req, 1);
        let mut yes = click(&req, 0);
        cancel["message"]["chat"] = private.clone();
        yes["message"]["chat"] = private.clone();
        app.cleanup_callback(&cancel, NOW + 1).await?;
        assert!(app.cleanup_callback(&yes, NOW + 1).await.is_err());
        app.cleanup_callback(&q, NOW).await?;
        let mut expired = click(&req, 0);
        expired["message"]["chat"] = private.clone();
        assert!(
            app.cleanup_callback(&expired, NOW + CONFIRM_SECONDS)
                .await
                .is_err()
        );
        assert!(req.deleted.borrow().is_empty());
        app.cleanup_callback(&q, NOW + CONFIRM_SECONDS).await?;
        let mut current = click(&req, 0);
        current["message"]["chat"] = private;
        app.cleanup_callback(&current, NOW + CONFIRM_SECONDS + 1)
            .await?;
        let batches = req.deleted.borrow();
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0]["message_ids"].as_array().unwrap().len(), 100);
        assert_eq!(batches[1]["message_ids"].as_array().unwrap().len(), 100);
        assert_eq!(batches[2]["message_ids"], json!([201, 202, 203, 204]));
        assert!(batches.iter().all(|b| b["chat_id"] == GROUP));
        Ok(())
    }

    #[tokio::test]
    async fn timer_retries_then_expires_and_disabling_it_cancels_pending_deletions() -> Result<()> {
        let (app, req) = fixture()?;
        let config = json!({"deleteAfter":10});
        for id in [1, 2] {
            app.track_message(&message(GROUP, id, NOW), &config, NOW)?;
            app.track_message(&message(GROUP, id, NOW + 1), &config, NOW + 1)?;
        }
        app.track_message(&message(-42, 1, NOW), &config, NOW)?;
        app.store.save(-42, &json!({"deleteAfter":0}), NOW + 1)?;
        app.track_message(&message(GROUP, 3, NOW - TTL), &config, NOW)?;
        app.track_message(&message(ACTOR, 4, NOW), &config, NOW)?;
        assert_eq!(app.store.deletion_preview(GROUP, NOW, None)?["count"], 2);
        app.sweep_deletions(NOW + 9).await?;
        req.fail.set(true);
        app.sweep_deletions(NOW + 10).await?;
        req.fail.set(false);
        app.sweep_deletions(NOW + 69).await?;
        assert!(req.deleted.borrow().is_empty());
        app.sweep_deletions(NOW + 70).await?;
        assert_eq!(
            *req.deleted.borrow(),
            vec![json!({"chat_id":GROUP,"message_ids":[1,2]})]
        );
        assert!(app.store.deletion_preview(GROUP, NOW + 70, None)?.is_null());
        assert_eq!(app.store.deletion_preview(-42, NOW + 70, None)?["count"], 1);
        app.sweep_deletions(NOW + TTL).await?;
        assert!(app.store.deletion_preview(-42, NOW, None)?.is_null());
        Ok(())
    }
}
