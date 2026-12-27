//! Group message retention, timed deletions and single-use cleanup previews.
use crate::app::{App, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use tgmoderator::settings::TIMER_KINDS;

#[path = "notice_timers.rs"]
mod notice_timers;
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
                "🗑 <b>Удаление сообщений</b>\n\nЗдесь можно настроить уборку чата и выбрать, как долго хранить сообщения участников и ответы бота.",
                "🗑 <b>Message deletion</b>\nWhich messages should the bot delete?",
            ),
            vec![
                go(tr(en, "🤖 Команды", "🤖 Commands"), "delete_commands"),
                go(tr(en, "🤫 Полная тишина", "🤫 Global silence"), "silence"),
                go(
                    tr(en, "✍️ Проверка редактирования", "✍️ Edited messages"),
                    "delete_edited",
                ),
                go(
                    tr(en, "💥 Системные сообщения", "💥 Service messages"),
                    "delete_service",
                ),
                go(
                    tr(en, "🕗 Таймеры ответов бота", "🕗 Bot reply timers"),
                    "delete_notices",
                ),
                go(
                    tr(
                        en,
                        "💬 Таймер сообщений участников",
                        "💬 Member message timer",
                    ),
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
                toggle(
                    tr(en, "🖼 Название и фото", "🖼 Title and photo"),
                    "deleteProfileEvents",
                ),
                toggle(
                    tr(en, "📞 Видеочаты", "📞 Video chats"),
                    "deleteVoiceEvents",
                ),
                toggle(
                    tr(en, "💬 Изменения тем", "💬 Topic updates"),
                    "deleteTopicEvents",
                ),
                toggle(tr(en, "⚡ Бусты", "⚡ Boosts"), "deleteBoostEvents"),
                toggle(
                    tr(en, "⏳ Изменения автоудаления", "⏳ Auto-delete settings"),
                    "deleteTimerEvents",
                ),
                back("delete"),
            ],
        ),
        "delete_types" => {
            let mut rows = Vec::new();
            for pair in TIMER_KINDS.chunks(2) {
                rows.push(
                    pair.iter()
                        .map(|&(key, ru, english)| {
                            let mark = if ignored(config, key) { "❌" } else { "✅" };
                            button(
                                &format!("{mark} {}", tr(en, ru, english)),
                                format!("t:{chat}:timerIgnore.{key}"),
                            )
                        })
                        .collect(),
                );
            }
            rows.push(back("delete_timer"));
            screen(
                tr(
                    en,
                    "🕗 <b>Типы сообщений</b>\n\n✅ Удалять по таймеру\n❌ Оставлять в группе\n\nПри отключении типа бот отменит и уже запущенные таймеры для него.",
                    "🕗 <b>Message types</b>\n\n✅ Delete on timer\n❌ Keep in the group\n\nDisabling a type cancels its pending timers.",
                ),
                rows,
            )
        }
        "delete_timer" => {
            let delay = num(&config["deleteAfter"]);
            let status = match (delay, en) {
                (0, _) => tr(en, "Выкл ❌", "Off ❌").to_owned(),
                (_, true) => format!("{delay} sec"),
                (_, false) => format!("{delay} сек."),
            };
            let body = tr(
                en,
                "💬 <b>Таймер сообщений участников</b>\n\nТаймер действует на новые сообщения участников. Закрепление отменяет таймер сообщения даже после открепления. Введите 0, чтобы отключить этот таймер. Сроки для ответов бота останутся прежними. Удаление у границы 48 часов может начаться на несколько секунд раньше.",
                "💬 <b>Member message timer</b>\n\nThe timer applies to new member messages. Pinning a message cancels its timer, even if it is later unpinned. Enter 0 to disable this timer without changing bot reply timers. At the 48-hour limit deletion may start a few seconds early.",
            );
            let preset = |label: &str, n: i64| button(label, format!("t:{chat}:deleteAfter.{n}"));
            screen(
                &format!("{body}\n\n🕗 <b>{status}</b>"),
                vec![
                    vec![
                        preset(tr(en, "10 с", "10 s"), 10),
                        preset(tr(en, "1 мин", "1 min"), 60),
                        preset(tr(en, "10 мин", "10 min"), 600),
                    ],
                    vec![
                        preset(tr(en, "1 ч", "1 h"), 3600),
                        preset(tr(en, "1 день", "1 day"), 86400),
                        preset(tr(en, "Выкл", "Off"), 0),
                    ],
                    edit(tr(en, "✍️ Установить время", "✍️ Set delay"), "deleteAfter"),
                    go(
                        tr(en, "💬 Типы сообщений", "💬 Message types"),
                        "delete_types",
                    ),
                    toggle(
                        tr(
                            en,
                            "🛡 Защитить персонал и исключения",
                            "🛡 Protect staff and exempt users",
                        ),
                        "timerProtectStaff",
                    ),
                    toggle(
                        tr(
                            en,
                            "📢 Оставлять сообщения от каналов",
                            "📢 Keep messages sent as channels",
                        ),
                        "timerIgnoreChannels",
                    ),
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
        _ => return notice_timers::panel(chat, config, page),
    };
    Some(result)
}

fn service_kind(m: &Value) -> Option<&'static str> {
    let has = |keys: &[&str]| keys.iter().any(|key| !m[*key].is_null());
    if has(&[
        "supergroup_chat_created",
        "channel_chat_created",
        "forum_topic_created",
    ]) {
        return Some("protected");
    }
    [
        ("deleteJoins", &["new_chat_members"][..]),
        ("deleteLeaves", &["left_chat_member"]),
        ("deletePins", &["pinned_message"]),
        (
            "deleteProfileEvents",
            &["new_chat_title", "new_chat_photo", "delete_chat_photo"],
        ),
        (
            "deleteVoiceEvents",
            &[
                "video_chat_started",
                "video_chat_ended",
                "video_chat_scheduled",
                "video_chat_participants_invited",
            ],
        ),
        (
            "deleteTopicEvents",
            &[
                "forum_topic_edited",
                "forum_topic_closed",
                "forum_topic_reopened",
                "general_forum_topic_hidden",
                "general_forum_topic_unhidden",
            ],
        ),
        ("deleteTimerEvents", &["message_auto_delete_timer_changed"]),
        ("deleteBoostEvents", &["boost_added"]),
        (
            "deleteService",
            &[
                "group_chat_created",
                "migrate_from_chat_id",
                "migrate_to_chat_id",
                "chat_background_set",
                "proximity_alert_triggered",
                "giveaway_created",
                "giveaway_completed",
                "users_shared",
                "chat_shared",
                "write_access_allowed",
                "connected_website",
            ],
        ),
    ]
    .into_iter()
    .find(|(_, keys)| has(keys))
    .map(|(key, _)| key)
}

pub fn is_service(m: &Value) -> bool {
    service_kind(m).is_some()
}

pub fn remove_service(m: &Value, config: &Value) -> bool {
    service_kind(m).is_some_and(|key| {
        key != "protected" && (config["deleteService"] == true || config[key] == true)
    })
}

fn ignored(config: &Value, kind: &str) -> bool {
    config["timerIgnore"]
        .as_array()
        .is_some_and(|kinds| kinds.iter().any(|k| k == kind))
}

fn message_kind(m: &Value) -> &'static str {
    if m["live_photo"].is_object() {
        return "photo";
    }
    if m["game"].is_object() {
        return "dice";
    }
    TIMER_KINDS
        .iter()
        .find(|&&(k, _, _)| !m[k].is_null())
        .map_or("other", |t| t.0)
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
        let author = m["sender_chat"]["id"]
            .as_i64()
            .unwrap_or_else(|| num(&m["from"]["id"]));
        let kind = message_kind(m);
        let timer = delay > 0
            && !ignored(config, kind)
            && !(author < 0 && config["timerIgnoreChannels"] == true);
        let due = if timer { sent + delay } else { 0 };
        self.store.track_retention(
            chat,
            id,
            sent,
            due,
            range_cleanup::topic(m),
            timer.then_some((author, kind)),
        )
    }

    pub(crate) async fn delete_batch(&self, chat: i64, ids: &[i64]) -> Result<()> {
        let ok = self
            .api
            .call("deleteMessages", json!({"chat_id":chat,"message_ids":ids}))
            .await?;
        ensure!(ok == true, "Telegram не подтвердил удаление.");
        self.store.finish_deletions(chat, ids, None)
    }

    // Service updates cover *each* pin. getChat only exposes the latest
    // by message date, but can catch a pin missed while the bot was offline.
    pub(crate) fn keep_pin(&self, chat: i64, pinned: &Value) -> Result<()> {
        let mid = num(&pinned["message_id"]);
        if mid > 0 && pinned["chat"]["id"].as_i64().is_none_or(|id| id == chat) {
            self.store.finish_deletions(chat, &[mid], Some(0))?;
        }
        Ok(())
    }

    async fn refresh_pin(&self, chat: i64) -> Result<()> {
        let found = self.api.call("getChat", json!({"chat_id":chat})).await?;
        ensure!(found["id"] == chat, "Telegram не вернул данные группы.");
        let pin = &found["pinned_message"];
        ensure!(
            pin.is_null()
                || (num(&pin["message_id"]) > 0
                    && pin["chat"]["id"].as_i64().is_none_or(|id| id == chat)),
            "Не удалось проверить закреплённое сообщение."
        );
        self.keep_pin(chat, pin)
    }

    pub async fn sweep_deletions(&self, now: i64) -> Result<()> {
        let mut groups = BTreeMap::<i64, Vec<i64>>::new();
        for (chat, message_id) in self.store.due_deletions(now)? {
            groups.entry(chat).or_default().push(message_id);
        }
        for (chat, ids) in groups {
            let mut admins = None;
            for batch in ids.chunks(100) {
                if self.config(chat)?["timerProtectStaff"] == true
                    && admins.is_none()
                    && self
                        .store
                        .pending_timers(chat, batch, now)?
                        .iter()
                        .any(|t| !t.notice)
                {
                    match self.timer_admins(chat).await {
                        Ok(list) => admins = Some(list),
                        Err(error) => {
                            eprintln!("Не удалось проверить персонал перед удалением: {error}");
                            if let Some(delay) = crate::api::retry_after(&error) {
                                self.store.defer_deletions(chat, now + delay)?;
                                break;
                            }
                            self.store.finish_deletions(chat, batch, Some(now + 60))?;
                            continue;
                        }
                    }
                }
                if let Err(error) = self.refresh_pin(chat).await {
                    eprintln!("Не удалось проверить закрепления перед удалением: {error}");
                    let delay = crate::api::retry_after(&error).unwrap_or(60);
                    self.store.defer_deletions(chat, now + delay)?;
                    break;
                }
                // A pin, cancellation or change of filters may have arrived
                // while the Telegram requests were in flight.
                let protect = self.config(chat)?["timerProtectStaff"] == true;
                let mut skip = vec![];
                let mut remove = vec![];
                for timer in self.store.pending_timers(chat, batch, now)? {
                    if !timer.notice
                        && protect
                        && (timer.author == 0
                            || timer.staff
                            || admins.as_ref().is_none_or(|a| a.contains(&timer.author)))
                    {
                        skip.push(timer.message);
                    } else {
                        remove.push(timer.message);
                    }
                }
                if !skip.is_empty() {
                    self.store.finish_deletions(chat, &skip, Some(0))?;
                }
                if !remove.is_empty()
                    && let Err(err) = self.delete_batch(chat, &remove).await
                {
                    eprintln!("Удаление по таймеру: {err}");
                    if let Some(delay) = crate::api::retry_after(&err) {
                        self.store.defer_deletions(chat, now + delay)?;
                        break;
                    }
                    self.store.finish_deletions(chat, &remove, Some(now + 60))?;
                }
            }
        }
        Ok(())
    }

    async fn timer_admins(&self, chat: i64) -> Result<HashSet<i64>> {
        let response = self
            .api
            .call(
                "getChatAdministrators",
                json!({"chat_id":chat,"return_bots":true}),
            )
            .await?;
        let mut admins = HashSet::new();
        if let Some(list) = response.as_array() {
            for member in list {
                let uid = num(&member["user"]["id"]);
                ensure!(
                    uid > 0 && matches!(text(&member["status"]), "creator" | "administrator"),
                    "Некорректный список администраторов."
                );
                admins.insert(uid);
            }
        }
        ensure!(!admins.is_empty(), "Список администраторов недоступен.");
        Ok(admins)
    }

    pub(crate) async fn cleanup_rights(&self, chat: i64, user: i64) -> Result<()> {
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
        roster_failed: Cell<bool>,
        roster_calls: Cell<u32>,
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
            "getChatAdministrators" => {
                calls.roster_calls.set(calls.roster_calls.get() + 1);
                assert_eq!(body["return_bots"], true);
                ensure!(!calls.roster_failed.get(), "Список недоступен");
                Ok(
                    json!([{"status":"creator","user":{"id":ACTOR}},{"status":"administrator","user":{"id":21}}]),
                )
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
    async fn rate_limit_defers_only_this_group_even_beyond_the_first_500_timers() -> Result<()> {
        let (mut app, req) = fixture()?;
        let cfg = json!({"deleteAfter":10});
        app.store.save(GROUP, &cfg, NOW)?;
        for id in (1..=513).rev() {
            app.track_message(&message(GROUP, id, NOW), &cfg, NOW)?;
        }
        app.store.finish_deletions(GROUP, &[10], Some(0))?;
        let base = app.api.mock.take().unwrap();
        let first = std::cell::Cell::new(true);
        app.api.mock = Some(Box::new(move |method, body| {
            if method == "deleteMessages" && body["chat_id"] == GROUP && first.replace(false) {
                return crate::api::Api::decode(
                    method,
                    json!({"ok":false,"error_code":429,"parameters":{"retry_after":120}}),
                );
            }
            base(method, body)
        }));
        app.sweep_deletions(NOW + 10).await?;
        assert!(app.store.due_deletions(NOW + 129)?.is_empty());
        assert!(req.deleted.borrow().is_empty());
        app.store.save(-42, &cfg, NOW + 10)?;
        app.track_message(&message(-42, 1, NOW + 10), &cfg, NOW + 10)?;
        app.sweep_deletions(NOW + 20).await?;
        assert_eq!(req.deleted.borrow()[0]["chat_id"], -42);
        app.sweep_deletions(NOW + 130).await?;
        app.sweep_deletions(NOW + 131).await?;
        let batches = req.deleted.borrow();
        let sent = batches
            .iter()
            .filter(|b| b["chat_id"] == GROUP)
            .flat_map(|b| b["message_ids"].as_array().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(sent.len(), 512);
        assert!(sent.iter().all(|id| **id != 10));
        Ok(())
    }

    #[tokio::test]
    async fn timer_retries_then_expires_and_disabling_it_cancels_pending_deletions() -> Result<()> {
        let (app, req) = fixture()?;
        let config = json!({"deleteAfter":10});
        app.store.save(GROUP, &config, NOW)?;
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

    #[test]
    fn protected_service_messages_bypass_both_filters_and_deletion() {
        for event in [
            "supergroup_chat_created",
            "forum_topic_created",
            "channel_chat_created",
        ] {
            let msg = json!({event:true});
            assert!(is_service(&msg));
            assert!(!remove_service(
                &msg,
                &json!({"deleteService":true,"deleteTopicEvents":true})
            ));
        }
        for (event, key) in [
            ("new_chat_title", "deleteProfileEvents"),
            ("video_chat_ended", "deleteVoiceEvents"),
            ("forum_topic_closed", "deleteTopicEvents"),
            ("boost_added", "deleteBoostEvents"),
            ("message_auto_delete_timer_changed", "deleteTimerEvents"),
        ] {
            let msg = json!({event:{}});
            assert!(is_service(&msg) && remove_service(&msg, &json!({key:true})));
            assert!(!remove_service(&msg, &json!({"deletePins":true})));
        }
    }

    #[tokio::test]
    async fn staff_and_exempt_users_are_checked_at_deletion_time() -> Result<()> {
        let (app, req) = fixture()?;
        let cfg = json!({"deleteAfter":10,"timerProtectStaff":true,"namedRoles":{"edit":{}}});
        app.store.save(GROUP, &cfg, NOW)?;
        for (i, uid) in [ACTOR, 21, 22, 23, 24, 25, 26].into_iter().enumerate() {
            let mut m = message(GROUP, i as i64 + 1, NOW);
            m["from"] = json!({"id":uid});
            app.store.observe(GROUP, &m["from"], NOW, "message")?;
            app.track_message(&m, &cfg, NOW)?;
        }
        app.store.set_role(GROUP, 22, "free")?;
        app.store.set_role(GROUP, 23, "helper")?;
        app.store
            .set_named_grant(GROUP, 24, "edit", Some(NOW + 11))?;
        app.store
            .set_named_grant(GROUP, 25, "edit", Some(NOW + 10))?;
        app.track_message(&message(GROUP, 8, NOW), &cfg, NOW)?;
        app.sweep_deletions(NOW + 10).await?;
        assert_eq!(req.roster_calls.get(), 1);
        assert_eq!(req.deleted.borrow()[0]["message_ids"], json!([6, 7]));
        assert_eq!(
            app.store.deletion_preview(GROUP, NOW + 10, None)?["count"],
            6
        );
        assert!(app.store.due_deletions(NOW + 20)?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn disabling_a_type_cancels_pending_timers_including_failed_requests() -> Result<()> {
        let (app, req) = fixture()?;
        let mut cfg = json!({"deleteAfter":10,"timerProtectStaff":true});
        app.store.save(GROUP, &cfg, NOW)?;
        for (index, kind) in ["photo", "voice", "video", "animation", "video"]
            .into_iter()
            .enumerate()
        {
            let mut m = json!({"chat":{"type":"supergroup","id":GROUP},"message_id":index+1,"date":NOW,"from":{"id":42},kind:{}, "caption":"x"});
            if index == 2 {
                m["sender_chat"] = json!({"id":-9999});
            }
            if kind == "animation" {
                m["document"] = json!({});
            }
            app.track_message(&m, &cfg, NOW)?;
        }
        req.roster_failed.set(true);
        app.sweep_deletions(NOW + 10).await?;
        assert!(req.deleted.borrow().is_empty());
        cfg["timerIgnore"] = json!(["photo", "voice", "animation"]);
        cfg["timerIgnoreChannels"] = json!(true);
        app.store.save(GROUP, &cfg, NOW + 11)?;
        app.store
            .finish_deletions(GROUP, &[1, 2, 3, 4], Some(NOW + 14))?;
        assert!(app.store.due_deletions(NOW + 15)?.is_empty());
        let next = json!({"deleteAfter":10,"timerProtectStaff":true});
        app.store.save(GROUP, &next, NOW + 17)?;
        req.roster_failed.set(false);
        app.sweep_deletions(NOW + 70).await?;
        assert_eq!(req.deleted.borrow()[0]["message_ids"], json!([5]));
        assert_eq!(
            app.store.deletion_preview(GROUP, NOW + 70, None)?["count"],
            4
        );
        Ok(())
    }

    #[test]
    fn timer_controls_preserve_existing_groups_and_limit_the_delay() -> Result<()> {
        use tgmoderator::settings::change;
        let (app, _) = fixture()?;
        let cfg = app.config(GROUP)?;
        assert_eq!(cfg["timerProtectStaff"], true);
        app.store.save(GROUP, &json!({"deleteAfter":10}), NOW)?;
        assert_eq!(app.config(GROUP)?["timerProtectStaff"], false);
        for (raw, n) in [
            ("3", 3),
            ("45", 45),
            ("2м", 120),
            ("1h 5m", 3900),
            ("2д", 172800),
            ("0", 0),
        ] {
            assert_eq!(
                change(&cfg, "deleteAfter", Some(raw)).unwrap().0["deleteAfter"],
                n
            );
        }
        for raw in ["-3", "172801", "3д", "1h reason"] {
            assert!(change(&cfg, "deleteAfter", Some(raw)).is_err());
        }
        assert!(change(&cfg, "deleteAfter.80000", None).is_err());
        for (key, _, _) in TIMER_KINDS {
            let (new, page) = change(&cfg, &format!("timerIgnore.{key}"), None).unwrap();
            assert!(ignored(&new, key));
            assert_eq!(page, "delete_types");
            assert!(render(GROUP, &cfg, &page).is_some());
        }
        Ok(())
    }
}
