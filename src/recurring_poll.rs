//! The saved message lives in the administrator's private conversation with
//! this bot. Never re-create a poll: every publication must refer to the same vote.
use super::{SLOTS, calendar, clear, exists, slot};
use crate::{
    api,
    app::{App, num, text},
    moderation::escape,
    panel,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

const STALE: &str = "Сообщение изменилось. Откройте расписание заново.";
const MIXED: &str = "Для опроса нужна отдельная публикация без текста, медиа и кнопок. Добавьте сообщение в разделе «Публикации по расписанию».";

pub(crate) fn index(key: &str) -> Option<usize> {
    match key {
        "repeatText" => Some(1),
        _ => key
            .strip_prefix("repeatText")
            .and_then(slot)
            .filter(|n| *n > 1),
    }
}

pub(super) fn source(cfg: &Value, n: usize) -> &Value {
    &cfg[format!("repeatPoll{n}")]
}

pub(crate) fn attached(cfg: &Value, key: &str) -> bool {
    index(key).is_some_and(|n| source(cfg, n).is_object())
}

fn check(cfg: &Value, n: usize) -> Result<(), String> {
    if !exists(cfg, n) {
        return Err(STALE.into());
    }
    if super::template_content(cfg, n) {
        return Err(MIXED.into());
    }
    Ok(())
}

pub(crate) fn install(
    mut cfg: Value,
    state: &Value,
    m: &Value,
    now: i64,
) -> Result<(Value, String), String> {
    let n = index(text(&state["key"])).ok_or(STALE)?;
    check(&cfg, n)?;
    let owner = num(&m["from"]["id"]);
    let p = &m["poll"];
    if state["version"] != source(&cfg, n)["version"]
        || num(&state["chat"]) >= 0
        || owner <= 0
        || m["chat"]["id"] != owner
        || m["chat"]["type"] != "private"
        || m["from"]["is_bot"] == true
        || num(&m["message_id"]) <= 0
        || m["edit_date"].is_number()
    {
        return Err(STALE.into());
    }
    if !p.is_object() || text(&p["id"]).is_empty() || text(&p["question"]).trim().is_empty() {
        return Err("Пришлите опрос Telegram или викторину. Для отмены — /cancel.".into());
    }
    if m["has_protected_content"] == true || m["chat"]["has_protected_content"] == true {
        return Err("У этого сообщения запрещена пересылка. Пришлите другой опрос.".into());
    }
    if p["is_anonymous"] != true {
        return Err(
            "Telegram не пересылает опросы с открытыми голосами. Пришлите анонимный опрос.".into(),
        );
    }
    if p["is_closed"] == true || p["close_date"].as_i64().is_some_and(|t| t <= now) {
        return Err("Этот опрос уже закрыт. Пришлите действующий опрос.".into());
    }
    cfg[format!("repeatPoll{n}")] = json!({
        "owner":owner,"message":m["message_id"],"id":p["id"],
        "question":text(&p["question"]).chars().take(300).collect::<String>(),
        "close":p["close_date"], "version":format!("{:032x}",rand::random::<u128>())
    });
    // Changing the message always requires a fresh, explicit start.
    cfg[format!("repeatEnabled{n}")] = json!(false);
    Ok((cfg, format!("repeat_{n}")))
}

pub(crate) fn may_enable(cfg: &Value, key: &str, actor: i64, now: i64) -> Result<()> {
    let Some(n) = key.strip_prefix("repeatEnabled").and_then(slot) else {
        return Ok(());
    };
    let p = source(cfg, n);
    if p.is_object() && !super::active(cfg, n) {
        ensure!(
            p["owner"] == actor,
            "Опрос может запустить только тот, кто прислал его боту. Вы можете прикрепить свой опрос."
        );
        ensure!(
            p["pause"] != "source" && p["pause"] != "closed" && !closed(p, now),
            "Прикрепите новый опрос. Этот опрос закрыт или недоступен."
        );
    }
    Ok(())
}

fn closed(p: &Value, now: i64) -> bool {
    p["close"].as_i64().is_some_and(|t| t <= now)
}

pub(super) fn description(p: &Value) -> String {
    if !p.is_object() {
        return String::new();
    }
    let note = match text(&p["pause"]) {
        "source" => {
            "\n⚠️ Исходное сообщение удалено или запрещено к пересылке. Прикрепите новый опрос."
        }
        "closed" => "\n⏹ Голосование завершено. Прикрепите новый опрос.",
        "access" => "\n⚠️ У автора нет доступа к настройкам. Проверьте права или замените опрос.",
        "destination" => {
            "\n⚠️ Telegram отклонил публикацию. Проверьте права бота и тему, затем включите расписание."
        }
        _ => "",
    };
    format!("\n📊 <b>Опрос</b> · {}{note}", escape(text(&p["question"])))
}

/// A copied configuration cannot carry another person's private message ID.
/// Keep any polls already owned by the destination at their original slots.
pub(crate) fn strip(cfg: &mut Value) {
    for n in SLOTS {
        if source(cfg, n).is_object() {
            clear(cfg, n);
        }
    }
}

pub(crate) fn preserve(before: &Value, after: &mut Value) {
    for n in SLOTS {
        if !source(before, n).is_object() {
            continue;
        }
        clear(after, n);
        for prefix in [
            "repeatPoll",
            "repeatPinBy",
            "repeatInterval",
            "repeatEnabled",
            "repeatMode",
        ]
        .into_iter()
        .chain(calendar::KEYS)
        {
            let key = format!("{prefix}{n}");
            if let Some(value) = before.get(&key) {
                after[key] = value.clone()
            }
        }
        if n == 1 {
            after["repeatMinutes"] = before["repeatMinutes"].clone();
        }
    }
}

impl App {
    pub(crate) async fn ask_poll(
        &self,
        chat: &Value,
        actor: i64,
        cfg: &Value,
        key: &str,
        now: i64,
    ) -> Result<()> {
        let n = index(key).ok_or_else(|| anyhow::anyhow!(STALE))?;
        check(cfg, n).map_err(anyhow::Error::msg)?;
        let title = escape(text(&chat["title"]));
        let sent=self.api.send(actor,json!({"parse_mode":"HTML","text":format!(
            "📊 <b>Опрос для группы «{title}»</b>\n\nПерешлите сюда анонимный опрос или викторину. При каждой публикации я перешлю то же сообщение. Голоса сохранятся, а в группе может быть видно имя автора.\n\nНе удаляйте сообщение из этой переписки. После замены опроса включите публикацию вручную.\n\nДля отмены — /cancel."
        )})).await?;
        self.store.put(
            &panel::pending(actor, actor),
            &json!({"key":key,"op":"poll","chat":chat["id"],
            "version":source(cfg,n)["version"],"prompt":sent["message_id"]}),
            now + 600,
        )?;
        Ok(())
    }

    async fn forward_poll(
        &self,
        dest: i64,
        p: &Value,
        thread: Option<i64>,
        silent: bool,
    ) -> Result<Value> {
        ensure!(
            num(&p["owner"]) > 0 && num(&p["message"]) > 0 && !text(&p["id"]).is_empty(),
            "{STALE}"
        );
        let mut body = json!({"chat_id":dest,"from_chat_id":p["owner"],"message_id":p["message"],"disable_notification":silent});
        if let Some(id) = thread.filter(|id| *id > 0) {
            body["message_thread_id"] = json!(id)
        }
        self.api.call("forwardMessage", body).await
    }

    pub(crate) async fn preview_poll(&self, cfg: &Value, key: &str, actor: i64) -> Result<()> {
        let n = index(key).ok_or_else(|| anyhow::anyhow!(STALE))?;
        let p = source(cfg, n);
        ensure!(
            p["owner"] == actor,
            "Предпросмотр доступен автору опроса в личных сообщениях."
        );
        match self.forward_poll(actor, p, None, true).await {
            Err(e) if api::forward_source_gone(&e) => {
                anyhow::bail!("Опрос больше недоступен. Прикрепите новый.")
            }
            result => {
                result?;
            }
        }
        Ok(())
    }

    fn pause_poll(
        &self,
        group: i64,
        n: usize,
        p: &Value,
        reason: &str,
        now: i64,
    ) -> Result<Vec<i64>> {
        let mut cfg = self.config(group)?;
        if source(&cfg, n) == p && super::active(&cfg, n) {
            cfg[format!("repeatEnabled{n}")] = json!(false);
            cfg[format!("repeatPoll{n}")]["pause"] = json!(reason);
            self.store.save(group, &cfg, now)?;
            self.schedule_repeats(group, &cfg, now)?;
        }
        Ok(vec![])
    }

    pub(super) async fn post_poll(
        &self,
        group: i64,
        cfg: &Value,
        n: usize,
        now: i64,
        thread: Option<i64>,
    ) -> Result<Vec<i64>> {
        let p = source(cfg, n);
        let pause = |reason: &str| self.pause_poll(group, n, p, reason, now);
        if closed(p, now) {
            return pause("closed");
        }
        let owner = num(&p["owner"]);
        if owner <= 0 {
            return pause("source");
        }
        let access = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":owner}))
            .await;
        let member = match access {
            Err(err)
                if api::rejected(&err, "getChatMember", 400)
                    || api::rejected(&err, "getChatMember", 403) =>
            {
                return pause("access");
            }
            result => result?,
        };
        if self.check_panel_member(group, owner, &member).is_err() {
            return pause("access");
        }
        if self.config(group)? != *cfg {
            anyhow::bail!("Параметры опроса изменились до отправки.");
        }
        let sent = match self
            .forward_poll(group, p, thread, cfg[format!("repeatSilent{n}")] == true)
            .await
        {
            Err(e) if api::forward_source_gone(&e) => return pause("source"),
            Err(e)
                if api::rejected(&e, "forwardMessage", 400)
                    || api::rejected(&e, "forwardMessage", 403) =>
            {
                return pause("destination");
            }
            other => other?,
        };
        if sent["poll"]["is_closed"] == true {
            return pause("closed");
        }
        if sent["poll"]["id"] != p["id"] {
            return pause("source");
        }
        Ok(sent["message_id"]
            .as_i64()
            .filter(|n| *n > 0)
            .into_iter()
            .collect())
    }
}
