//! Bulk actions operate on a snapshot of known IDs. Telegram is the authority
//! for permissions and the target's status at the time of each operation.
use crate::app::{App, num, text};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

const CONFIRM_TTL: i64 = 60;
const JOB_TTL: i64 = 86400;
const BATCH: usize = 5;
const CHUNK: usize = 200;
const PREFIX: &str = "users-job:";
const STALE: &str = "Кнопка подтверждения недействительна. Откройте раздел «Пользователи» заново.";

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Unmute,
    Unban,
    Kick,
    Deleted,
}

impl Action {
    fn parse(key: &str) -> Option<Self> {
        match key {
            "unmute" => Some(Self::Unmute),
            "unban" => Some(Self::Unban),
            "kick" => Some(Self::Kick),
            "deleted" => Some(Self::Deleted),
            _ => None,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Unmute => "🔊 Снять все муты",
            Self::Unban => "🔓 Снять все баны",
            Self::Kick => "👢 Исключить ограниченных",
            Self::Deleted => "🗑 Исключить удалённые аккаунты",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::Unmute => {
                "У участников с запретом отправки сообщений будут сняты персональные ограничения, в том числе назначенные другими администраторами."
            }
            Self::Unban => "Заблокированные в группе пользователи смогут снова вступить в неё.",
            Self::Deleted => {
                "Исключу только тех, чьи аккаунты Telegram пометил как удалённые. Имя и фотография не влияют на решение. Если не смогу проверить статус, остановлю операцию."
            }
            Self::Kick => {
                "Все участники с персональными ограничениями, даже частичными, будут исключены из группы. Они смогут вступить снова."
            }
        }
    }

    fn eligible(self, member: &Value, id: i64) -> bool {
        if member["user"]["id"] != id || member["user"]["is_bot"] != false {
            return false;
        }
        let restricted = member["status"] == "restricted" && member["is_member"] == true;
        match self {
            Self::Unmute => restricted && member["can_send_messages"] == false,
            Self::Unban => member["status"] == "kicked",
            Self::Kick => restricted,
            Self::Deleted => restricted || member["status"] == "member",
        }
    }
}

fn button(label: &str, data: String) -> Value {
    json!({"text":label, "callback_data":data})
}

fn back(chat: i64) -> Value {
    button("🔙 Назад", format!("s:{chat}:users"))
}

fn page(body: &str, row: Vec<Value>) -> Value {
    json!({"text":body,"reply_markup":{"inline_keyboard":[row]}})
}

pub fn render(chat: i64, config: &Value, section: &str) -> Option<Value> {
    if section != "users" || config["lang"] == "en" {
        return None;
    }
    let op = |key: &str, title: &str| button(title, format!("users:{chat}:{key}"));
    Some(json!({
        "text":"👥 Управление пользователями\n\nБот может проверить только известных ему пользователей этой группы. Перед массовым действием потребуется подтверждение. Администраторы, сотрудники и боты будут пропущены.",
        "reply_markup":{"inline_keyboard":[
            [op("unmute", Action::Unmute.title())],
            [op("unban", Action::Unban.title())],
            [op("kick", Action::Kick.title())],
            [op("deleted", "🗑 Удалённые аккаунты")],
            [button("🔙 Назад",format!("s:{chat}:more"))]
        ]}
    }))
}

fn source(q: &Value, bot: i64) -> Result<(i64, i64, &str)> {
    let message = &q["message"];
    let actor = num(&q["from"]["id"]);
    let origin = num(&message["chat"]["id"]);
    let (group, opcode) = text(&q["data"])
        .strip_prefix("users:")
        .and_then(|s| s.split_once(':'))
        .context(STALE)?;
    let group = group.parse::<i64>().ok().context(STALE)?;
    ensure!(
        group < 0
            && actor > 0
            && bot > 0
            && actor != bot
            && q["from"]["is_bot"] != true
            && message["from"]["id"] == bot
            && num(&message["message_id"]) > 0
            && ((origin == group
                && matches!(text(&message["chat"]["type"]), "group" | "supergroup"))
                || (origin == actor && message["chat"]["type"] == "private")),
        "{STALE}"
    );
    Ok((group, actor, opcode))
}

fn ticket_key(group: i64, message: &Value) -> String {
    format!(
        "users-preview:{group}:{}:{}",
        message["chat"]["id"], message["message_id"]
    )
}

fn matches_ticket(state: &Value, group: i64, actor: i64, message: &Value, nonce: &str) -> bool {
    state["group"] == group
        && state["actor"] == actor
        && state["origin"] == message["chat"]["id"]
        && state["mid"] == message["message_id"]
        && nonce.len() == 32
        && state["nonce"] == nonce
}

fn candidate(local: &Value, actor: i64, bot: i64) -> bool {
    let id = num(&local["id"]);
    id > 0
        && id != actor
        && id != bot
        && local["is_bot"] == false
        && matches!(text(&local["role"]), "user" | "free")
}

fn chunk_key(state: &Value, index: usize) -> String {
    format!("users-ids:{}:{}", text(&state["nonce"]), index / CHUNK)
}

fn progress(state: &Value, status: &str, running: bool) -> Result<Value> {
    let action = Action::parse(text(&state["operation"])).context(STALE)?;
    let group = num(&state["group"]);
    let button = if running {
        button(
            "⏹ Остановить",
            format!("users:{group}:stop:{}", text(&state["nonce"])),
        )
    } else {
        back(group)
    };
    Ok(page(
        &format!(
            "{}\n\n{status}\nПроверено: {} из {}\nВыполнено: {}\nОшибок: {}",
            action.title(),
            state["cursor"],
            state["count"],
            state["success"],
            state["errors"]
        ),
        vec![button],
    ))
}

impl App {
    async fn users_rights(&self, group: i64, actor: i64) -> Result<()> {
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":actor}))
            .await?;
        let changes = self.config(group)?["requireChangeInfo"] == true;
        ensure!(
            live["user"]["id"] == actor
                && live["user"]["is_bot"] != true
                && (live["status"] == "creator"
                    || (live["status"] == "administrator"
                        && live["can_restrict_members"] == true
                        && (!changes || live["can_change_info"] == true))),
            "Нет доступа к массовым операциям. Проверьте права на изменение настроек и блокировку участников."
        );
        let bot = self
            .api
            .call(
                "getChatMember",
                json!({"chat_id":group,"user_id":self.bot["id"]}),
            )
            .await?;
        ensure!(
            bot["user"]["id"] == self.bot["id"]
                && bot["status"] == "administrator"
                && bot["can_restrict_members"] == true,
            "Добавьте боту право блокировать участников."
        );
        Ok(())
    }

    pub async fn users_callback(&self, q: &Value, now: i64) -> Result<String> {
        let (group, actor, opcode) = source(q, num(&self.bot["id"]))?;
        let message = &q["message"];
        let ticket = ticket_key(group, message);
        let job = format!("{PREFIX}{group}");
        let chat = self.panel_chat(group, actor).await?;
        ensure!(chat["id"] == group, "{STALE}");
        if opcode == "deleted" && !self.api.accounts.enabled() {
            self.store.remove(&ticket)?;
            self.edit(message, page(
                "🗑 Удалённые аккаунты\n\nПроверка пока не подключена. Telegram Bot API не сообщает, удалён ли аккаунт. Имя «Deleted Account» может выбрать любой человек.\n\nВладелец бота может подключить проверку через Telegram API. До этого момента я никого не исключу по имени или фотографии.",
                vec![back(group)])).await?;
            return Ok(String::new());
        }
        if opcode == "deleted" && chat["type"] != "supergroup" {
            self.edit(
                message,
                page(
                    "Проверка удалённых аккаунтов доступна в супергруппах.",
                    vec![back(group)],
                ),
            )
            .await?;
            return Ok(String::new());
        }
        if let Some(nonce) = opcode.strip_prefix("stop:") {
            let state = self.store.get(&job, 0)?;
            ensure!(
                matches_ticket(&state, group, actor, message, nonce)
                    && self.store.consume_preview(&job, &state, 0)?,
                "{STALE}"
            );
            self.edit(
                message,
                progress(&state, "Остановлено администратором.", false)?,
            )
            .await?;
            return Ok("Операция остановлена.".into());
        }
        if let Some((verb, nonce)) = opcode.split_once(':') {
            ensure!(matches!(verb, "yes" | "no"), "{STALE}");
            let mut state = self.store.get(&ticket, now)?;
            ensure!(
                matches_ticket(&state, group, actor, message, nonce)
                    && self.store.consume_preview(&ticket, &state, now)?,
                "{STALE}"
            );
            if verb == "no" {
                self.edit(message, render(group, &json!({}), "users").context(STALE)?)
                    .await?;
                return Ok("Отменено.".into());
            }
            if state["operation"] == "deleted" {
                ensure!(
                    chat["type"] == "supergroup" && self.api.accounts.enabled(),
                    "Проверка удалённых аккаунтов недоступна."
                );
            }
            self.users_rights(group, actor).await?;
            ensure!(
                self.store.get(&job, 0)?.is_null(),
                "Нельзя начать новую проверку, пока в группе идёт предыдущая."
            );
            // Freeze the candidate list shown at preview time. Use small
            // immutable chunks so each subsequent tick updates only counters.
            let candidates = state["ids"].take();
            let ids = candidates.as_array().context(STALE)?;
            for (i, chunk) in ids.chunks(CHUNK).enumerate() {
                self.store
                    .put(&chunk_key(&state, i * CHUNK), &json!(chunk), now + JOB_TTL)?;
            }
            state["deadline"] = (now + JOB_TTL).into();
            if state["operation"] == "deleted" {
                let mut waiting = state.clone();
                waiting["running"] = json!(true);
                self.store.put(&job, &waiting, now + 120)?;
                // Initial MTProto authorization may take several seconds. Let
                // the scheduler start it after the confirmation is visible.
                if let Err(e) = self
                    .edit(
                        message,
                        progress(&state, "Проверяю статус аккаунтов…", true)?,
                    )
                    .await
                {
                    self.store.remove_state(&job, &waiting)?;
                    return Err(e);
                }
                self.store
                    .replace_state(&job, &waiting, &state, now.max(1))?;
            } else {
                self.store.put(&job, &state, now.max(1))?;
                self.users_batch(&job, state, now, true).await?;
            }
            return Ok(String::new());
        }
        let action = Action::parse(opcode).context(STALE)?;
        self.users_rights(group, actor).await?;
        ensure!(
            self.store.get(&job, 0)?.is_null(),
            "Нельзя начать новую проверку, пока в группе идёт предыдущая."
        );
        let ids: Vec<i64> = self
            .store
            .list(group)?
            .iter()
            .filter(|m| candidate(m, actor, num(&self.bot["id"])))
            .map(|m| num(&m["id"]))
            .collect();
        self.store.remove(&ticket)?;
        if ids.is_empty() {
            self.edit(
                message,
                page(
                    "В этой группе у бота пока нет известных пользователей для проверки.",
                    vec![back(group)],
                ),
            )
            .await?;
            return Ok(String::new());
        }
        let nonce = format!("{:032x}", rand::random::<u128>());
        let state = json!({"group":group,"actor":actor,"origin":message["chat"]["id"],"mid":message["message_id"],
            "operation":opcode,"nonce":nonce,"ids":ids,"count":ids.len(),"cursor":0,"success":0,"errors":0});
        self.store.put(&ticket, &state, now + CONFIRM_TTL)?;
        let mut confirm = button("Подтвердить", format!("users:{group}:yes:{nonce}"));
        confirm["style"] = "danger".into();
        let cancel = button("Отмена", format!("users:{group}:no:{nonce}"));
        let body = format!(
            "{}\n\n{}\n\nГруппа «{}» ({group}).\nИзвестных пользователей для проверки: {}. Администраторы и сотрудники будут пропущены.\n\nПодтверждение действует {} секунд.",
            action.title(),
            action.explanation(),
            text(&chat["title"]),
            ids.len(),
            CONFIRM_TTL
        );
        if let Err(e) = self.edit(message, page(&body, vec![cancel, confirm])).await {
            self.store.consume_preview(&ticket, &state, now)?;
            return Err(e);
        }
        Ok(String::new())
    }

    async fn users_apply(&self, state: &Value, id: i64, action: Action) -> Result<bool> {
        let group = num(&state["group"]);
        let local = self.store.member(group, id)?;
        if !candidate(&local, num(&state["actor"]), num(&self.bot["id"]))
            || !self
                .store
                .get(&format!("captcha:{group}:{id}"), 0)?
                .is_null()
        {
            return Ok(false);
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        if !action.eligible(&live, id)
            || self.store.get(&format!("{PREFIX}{group}"), 0)? != *state
            || !self
                .store
                .get(&format!("captcha:{group}:{id}"), 0)?
                .is_null()
            || !candidate(
                &self.store.member(group, id)?,
                num(&state["actor"]),
                num(&self.bot["id"]),
            )
        {
            return Ok(false);
        }
        let key = crate::moderation::restriction_key(group, id);
        let current = self.store.get(&key, 0)?;
        if action == Action::Unmute {
            crate::mute::release(
                &self.api,
                &self.store,
                group,
                id,
                &live,
                &current,
                chrono::Utc::now().timestamp(),
            )
            .await?;
        } else {
            // The unban action must never remove someone who has already rejoined.
            let body = json!({"chat_id":group,"user_id":id,"only_if_banned":action==Action::Unban});
            ensure!(
                self.api.call("unbanChatMember", body).await? == true,
                "Не удалось изменить статус."
            );
        }
        if self.store.get(&key, 0)? == current {
            self.store.remove(&key)?;
        }
        Ok(true)
    }

    async fn users_batch(&self, key: &str, mut state: Value, now: i64, first: bool) -> Result<()> {
        let group = num(&state["group"]);
        let actor = num(&state["actor"]);
        let action = Action::parse(text(&state["operation"])).context(STALE)?;
        ensure!(key == format!("{PREFIX}{group}"), "{STALE}");
        let msg = json!({"chat":{"id":state["origin"]},"message_id":state["mid"]});
        // A due timestamp is a wakeup, not the operation's authorization TTL.
        // Claim this exact cursor before making any irreversible request.
        let mut reservation = state.clone();
        reservation["running"] = true.into();
        if !self
            .store
            .replace_state(key, &state, &reservation, now + 120)?
        {
            return Ok(());
        }
        if now >= num(&state["deadline"]) || state["running"] == true {
            self.store.remove_state(key, &reservation)?;
            self.edit(
                &msg,
                progress(&state, "Проверка прервана. Запустите её заново.", false)?,
            )
            .await?;
            return Ok(());
        }
        if !first && self.users_rights(group, actor).await.is_err() {
            if !self.store.remove_state(key, &reservation)? {
                return Ok(());
            }
            self.edit(
                &msg,
                progress(
                    &state,
                    "Не удалось подтвердить права администратора или бота. Проверка остановлена.",
                    false,
                )?,
            )
            .await?;
            return Ok(());
        }
        let cursor = state["cursor"].as_u64().context(STALE)? as usize;
        let count = state["count"].as_u64().context(STALE)? as usize;
        let chunk = self.store.get(&chunk_key(&state, cursor), now)?;
        let ids = chunk.as_array().context(STALE)?;
        let end = count.min(cursor + BATCH);
        let deleted = if action == Action::Deleted {
            let batch = (cursor..end)
                .map(|pos| ids.get(pos % CHUNK).and_then(Value::as_i64).context(STALE))
                .collect::<Result<Vec<_>>>()?;
            let Ok(verified) = self.api.accounts.deleted(&batch).await else {
                if self.store.remove_state(key, &reservation)? {
                    state["errors"] = (num(&state["errors"]) + 1).into();
                    self.edit(&msg,progress(&state, "Не удалось подтвердить статус аккаунтов в Telegram. Проверка остановлена.",false)?).await?;
                }
                return Ok(());
            };
            // Permissions can change during connection setup or the lookup.
            if !verified.is_empty() && self.users_rights(group, actor).await.is_err() {
                if self.store.remove_state(key, &reservation)? {
                    self.edit(
                        &msg,
                        progress(&state, "Права изменились. Проверка остановлена.", false)?,
                    )
                    .await?;
                }
                return Ok(());
            }
            Some(verified)
        } else {
            None
        };
        // A crash after Telegram accepts a change must not replay the batch.
        for pos in cursor..end {
            if self.store.get(key, 0)? != reservation {
                return Ok(());
            }
            let id = ids
                .get(pos % CHUNK)
                .and_then(Value::as_i64)
                .context(STALE)?;
            if deleted
                .as_ref()
                .is_some_and(|verified| !verified.contains(&id))
            {
                state["cursor"] = (pos + 1).into();
                continue;
            }
            match self.users_apply(&reservation, id, action).await {
                Ok(true) => state["success"] = (num(&state["success"]) + 1).into(),
                Ok(false) => {}
                Err(_) => state["errors"] = (num(&state["errors"]) + 1).into(),
            }
            state["cursor"] = (pos + 1).into();
        }
        if self.store.get(key, 0)? != reservation {
            return Ok(());
        }
        if end.is_multiple_of(CHUNK) || end == count {
            self.store.remove(&chunk_key(&state, cursor))?;
        }
        let running = end < count;
        if first || !running || end.is_multiple_of(50) {
            let status = if running {
                "Проверка продолжается…"
            } else {
                "Проверка завершена."
            };
            if let Err(e) = self.edit(&msg, progress(&state, status, running)?).await {
                self.store.remove_state(key, &reservation)?;
                return Err(e);
            }
        }
        // Do not continue a bulk action if the progress message (and hence
        // the administrator's Stop button) could not be delivered.
        if running {
            self.store
                .replace_state(key, &reservation, &state, now + 1)?;
        } else if self.store.remove_state(key, &reservation)? {
            let cfg = self.config(group)?;
            let chat = json!({"id":group});
            let user = json!({"id":actor});
            self.context(&chat, &user, &msg, &cfg, "admin", now)
                .log(&format!(
                    "{} · администратор {actor}\nВыполнено: {}. Ошибок: {}.",
                    action.title(),
                    state["success"],
                    state["errors"]
                ))
                .await;
        }
        Ok(())
    }

    pub async fn sweep_users(&self, now: i64) -> Result<()> {
        // Bound the work per tick across all groups, leaving time for updates.
        if let Some((key, state)) = self.store.due(PREFIX, now)?.into_iter().next()
            && let Err(error) = self.users_batch(&key, state, now, false).await
        {
            eprintln!("Массовая операция остановлена: {error}");
        }
        Ok(())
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

    const GROUP: i64 = -100100;
    const ACTOR: i64 = 10;
    const BOT: i64 = 999;

    struct Harness {
        app: App,
        requests: Rc<RefCell<Vec<(String, Value)>>>,
        rights: Rc<Cell<bool>>,
        admin: Rc<Cell<bool>>,
    }

    fn query(data: &str) -> Value {
        json!({"data":data,"from":{"id":ACTOR},"message":{"chat":{"id":GROUP,"type":"supergroup"},"message_id":90,"from":{"id":BOT}}})
    }

    impl Harness {
        fn new() -> Result<Self> {
            let requests = Rc::new(RefCell::new(Vec::new()));
            let log = requests.clone();
            let rights = Rc::new(Cell::new(true));
            let can_restrict = rights.clone();
            let admin = Rc::new(Cell::new(true));
            let is_admin = admin.clone();
            let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
            api.mock = Some(Box::new(move |method, body| {
                log.borrow_mut().push((method.to_string(), body.clone()));
                let id = num(&body["user_id"]);
                Ok(match method {
                    "getChat" => json!({"id":body["chat_id"],"title":"Тест","type":"supergroup"}),
                    "getChatMember" => {
                        let status = match id {
                            ACTOR if !is_admin.get() => "member",
                            BOT | ACTOR | 11 | 22 => "administrator",
                            23 => "creator",
                            24 => "kicked",
                            25 => "member",
                            26 => "left",
                            _ => "restricted",
                        };
                        json!({"user":{"id":if id==31 { 1 } else { id },"is_bot":id==BOT || id==27},
                           "status":status,"can_change_info":true,
                           "can_restrict_members":id!=ACTOR || can_restrict.get(),
                           "is_member":id!=28,"can_send_messages":id==29})
                    }
                    _ => json!(true),
                })
            }));
            Ok(Self {
                app: App {
                    api,
                    store: Store::open(":memory:")?,
                    models: None,
                    bot: json!({"id":BOT}),
                },
                requests,
                rights,
                admin,
            })
        }

        fn seed(&self, ids: impl IntoIterator<Item = i64>) -> Result<()> {
            for id in ids {
                self.app.store.observe(
                    GROUP,
                    &json!({"id":id,"first_name":"Deleted Account","is_bot":false}),
                    1,
                    "message",
                )?;
            }
            Ok(())
        }

        fn calls(&self, method: &str) -> Vec<Value> {
            self.requests
                .borrow()
                .iter()
                .filter(|(name, _)| name == method)
                .map(|(_, body)| body.clone())
                .collect()
        }

        fn button(&self, i: usize) -> String {
            let views = self.calls("editMessageText");
            let data = text(
                &views.last().unwrap()["reply_markup"]["inline_keyboard"][0][i]["callback_data"],
            );
            assert!(!data.is_empty() && data.len() <= 64);
            data.to_owned()
        }

        async fn preview(&self, op: &str, now: i64) -> Result<Value> {
            self.app
                .users_callback(&query(&format!("users:{GROUP}:{op}")), now)
                .await?;
            Ok(query(&self.button(1)))
        }
    }

    #[tokio::test]
    async fn cannot_forge_move_or_reuse_confirmation() -> Result<()> {
        let h = Harness::new()?;
        h.seed([20])?;
        let ok = h.preview("kick", 10).await?;
        for (path, replacement) in [
            ("/from/id", json!(11)),
            ("/message/message_id", json!(91)),
            ("/message/from/id", json!(8)),
            ("/message/chat/id", json!(-100200)),
            ("/data", json!(text(&ok["data"]).replace("yes:", "no:abc"))),
            ("/data", json!(text(&ok["data"]).replace("yes:", "ban:"))),
        ] {
            let mut forged = ok.clone();
            *forged.pointer_mut(path).unwrap() = replacement;
            assert!(h.app.users_callback(&forged, 11).await.is_err());
        }
        assert!(h.calls("unbanChatMember").is_empty());
        h.app.users_callback(&ok, 12).await?;
        assert!(h.app.users_callback(&ok, 13).await.is_err());
        let requests = h.calls("unbanChatMember");
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0],
            json!({"user_id":20,"chat_id":GROUP,"only_if_banned":false})
        );
        let expired = h.preview("kick", 100).await?;
        assert!(
            h.app
                .users_callback(&expired, 100 + CONFIRM_TTL)
                .await
                .is_err()
        );
        let cancelled = h.preview("kick", 200).await?;
        h.app.users_callback(&query(&h.button(0)), 201).await?;
        assert!(h.app.users_callback(&cancelled, 202).await.is_err());
        assert_eq!(h.calls("unbanChatMember").len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn private_panel_requires_original_admin_and_current_rights() -> Result<()> {
        let h = Harness::new()?;
        h.seed([20])?;
        let mut open = query("users:-100100:unmute");
        open["message"]["chat"] = json!({"id":ACTOR,"type":"private"});
        h.app.users_callback(&open, 10).await?;
        let mut confirm = open.clone();
        confirm["data"] = h.button(1).into();
        let mut other = confirm.clone();
        other["from"]["id"] = 11.into();
        assert!(h.app.users_callback(&other, 11).await.is_err());
        assert!(
            h.app
                .users_callback(&query(text(&confirm["data"])), 11)
                .await
                .is_err()
        );
        h.rights.set(false);
        assert!(h.app.users_callback(&confirm, 12).await.is_err());
        assert!(h.app.users_callback(&open, 13).await.is_err());
        h.rights.set(true);
        h.admin.set(false);
        h.app.store.set_role(GROUP, ACTOR, "cofounder")?;
        assert!(h.app.users_callback(&open, 14).await.is_err());
        assert!(h.calls("restrictChatMember").is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn only_known_live_eligible_members_are_changed() -> Result<()> {
        for (op, method, want) in [
            ("unmute", "restrictChatMember", vec![20]),
            ("unban", "unbanChatMember", vec![24]),
            ("kick", "unbanChatMember", vec![20, 29]),
        ] {
            let h = Harness::new()?;
            h.seed(20..=31)?;
            h.seed([BOT, ACTOR])?;
            h.app.store.put(
                &format!("captcha:{GROUP}:30"),
                &json!({"target":GROUP}),
                999,
            )?;
            h.app
                .store
                .observe(-200, &json!({"id":100,"is_bot":false}), 1, "seen")?;
            let ok = h.preview(op, 10).await?;
            // Users arriving later, or promoted since the preview, are skipped.
            h.seed([50])?;
            h.app.store.set_role(GROUP, 21, "moderator")?;
            h.app.users_callback(&ok, 11).await?;
            for n in 12..20 {
                h.app.sweep_users(n).await?;
            }
            let requests = h.calls(method);
            assert_eq!(
                requests
                    .iter()
                    .map(|r| num(&r["user_id"]))
                    .collect::<Vec<_>>(),
                want,
                "{op}"
            );
            for r in requests {
                assert_eq!(r["chat_id"], GROUP);
                if op == "unmute" {
                    assert_eq!(r["permissions"]["can_send_messages"], true);
                } else {
                    assert_eq!(r["only_if_banned"], op == "unban");
                }
            }
            assert!(h.calls("banChatMember").is_empty());
            assert!(
                !h.calls("getChatMember")
                    .iter()
                    .any(|r| r["user_id"] == 50 || r["user_id"] == 100)
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn only_deleted_accounts_confirmed_by_both_apis_are_removed() -> Result<()> {
        let mut h = Harness::new()?;
        h.seed(20..=31)?;
        h.seed([ACTOR, BOT])?;
        let batches = Rc::new(RefCell::new(Vec::new()));
        let log = batches.clone();
        h.app.api.accounts.lookup = Some(Box::new(move |ids| {
            log.borrow_mut().push(ids.to_vec());
            // 20 is an active participant named "Deleted Account". 25 and
            // 29 really are deleted. Other matches are protected or have left.
            Ok(ids.iter().copied().filter(|n| *n != 20).collect())
        }));
        let confirm = h.preview("deleted", 10).await?;
        h.app.store.set_role(GROUP, 21, "helper")?;
        h.app.store.put(
            &format!("captcha:{GROUP}:30"),
            &json!({"target":GROUP}),
            999,
        )?;
        h.seed([40])?;
        assert!(batches.borrow().is_empty());
        h.app.users_callback(&confirm, 11).await?;
        assert!(batches.borrow().is_empty());
        for tick in 12..20 {
            h.app.sweep_users(tick).await?;
        }
        assert!(batches.borrow().iter().all(|ids| ids.len() <= BATCH
            && !ids.contains(&ACTOR)
            && !ids.contains(&BOT)
            && !ids.contains(&40)));
        let mut removed = h
            .calls("unbanChatMember")
            .iter()
            .map(|r| num(&r["user_id"]))
            .collect::<Vec<_>>();
        removed.sort_unstable();
        assert_eq!(removed, [25, 29]);
        assert!(h.calls("banChatMember").is_empty());
        assert!(h.app.users_callback(&confirm, 20).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_or_inconsistent_account_checks_never_fall_back_to_names() -> Result<()> {
        for case in ["error", "wrong", "duplicates", "demoted", "cancel"] {
            let mut h = Harness::new()?;
            h.seed([20, 25])?;
            let admin = h.admin.clone();
            let requested = Rc::new(Cell::new(false));
            let hit = requested.clone();
            h.app.api.accounts.lookup = Some(Box::new(move |_| {
                hit.set(true);
                match case {
                    "demoted" => {
                        admin.set(false);
                        Ok(vec![20])
                    }
                    "duplicates" => Ok(vec![20, 20]),
                    "wrong" => Ok(vec![20, 9999]),
                    _ => anyhow::bail!("private details must stay out of chat"),
                }
            }));
            let confirm = h.preview("deleted", 10).await?;
            h.app.users_callback(&confirm, 11).await?;
            if case == "cancel" {
                let stop = h.button(0);
                h.app.users_callback(&query(&stop), 12).await?;
            }
            h.app.sweep_users(12).await?;
            assert_eq!(requested.get(), case != "cancel");
            assert!(h.calls("unbanChatMember").is_empty() && h.calls("banChatMember").is_empty());
            assert!(
                !h.calls("editMessageText")
                    .iter()
                    .any(|m| text(&m["text"]).contains("private details"))
            );
            assert!(h.app.store.get(&format!("users-job:{GROUP}"), 0)?.is_null());
        }
        Ok(())
    }

    #[tokio::test]
    async fn deleted_account_names_never_authorize_a_kick() -> Result<()> {
        let h = Harness::new()?;
        h.seed([20])?;
        let menu = render(GROUP, &json!({}), "users").unwrap();
        let row = &menu["reply_markup"]["inline_keyboard"][3][0];
        h.app
            .users_callback(&query(text(&row["callback_data"])), 10)
            .await?;
        assert!(text(&h.calls("editMessageText")[0]["text"]).contains("Telegram Bot API"));
        assert!(h.calls("unbanChatMember").is_empty() && h.calls("banChatMember").is_empty());
        assert!(
            h.app
                .store
                .get(&ticket_key(GROUP, &query("")["message"]), 0)?
                .is_null()
        );
        Ok(())
    }

    #[tokio::test]
    async fn background_actions_stop_on_request_or_demotion() -> Result<()> {
        for demoted in [true, false] {
            let h = Harness::new()?;
            h.seed(100..=130)?;
            let ok = h.preview("kick", 10).await?;
            h.app.users_callback(&ok, 11).await?;
            assert_eq!(h.calls("unbanChatMember").len(), BATCH);
            if demoted {
                h.admin.set(false);
            } else {
                let stop = query(&h.button(0));
                h.app.users_callback(&stop, 12).await?;
                assert!(h.app.users_callback(&stop, 12).await.is_err());
            }
            h.app.sweep_users(13).await?;
            h.app.sweep_users(14).await?;
            assert_eq!(h.calls("unbanChatMember").len(), BATCH);
            assert!(h.app.store.get(&format!("{PREFIX}{GROUP}"), 0)?.is_null());
        }
        Ok(())
    }

    #[tokio::test]
    async fn replacement_preview_invalidates_old_buttons_and_jobs_advance_once() -> Result<()> {
        let h = Harness::new()?;
        h.seed(100..(100 + CHUNK as i64 + 1))?;
        let first = h.preview("kick", 10).await?;
        let current = h.preview("unmute", 11).await?;
        assert!(h.app.users_callback(&first, 12).await.is_err());
        h.app.users_callback(&current, 13).await?;
        let key = format!("{PREFIX}{GROUP}");
        let previous = h.app.store.get(&key, 0)?;
        h.app.sweep_users(14).await?;
        h.app.users_batch(&key, previous, 14, false).await?;
        assert_eq!(h.calls("restrictChatMember").len(), BATCH * 2);
        for now in 15..70 {
            h.app.sweep_users(now).await?;
        }
        let changed = h.calls("restrictChatMember");
        assert_eq!(changed.len(), CHUNK + 1);
        for (offset, request) in changed.iter().enumerate() {
            assert_eq!(request["user_id"], 100 + offset);
        }
        assert!(h.app.store.get(&key, 0)?.is_null());
        assert!(h.calls("unbanChatMember").is_empty());
        Ok(())
    }
}
