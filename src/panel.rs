//! Admin panels may live in the group or a private chat. A callback is only
//! a navigation hint. We re-fetch the user's current rights on every mutation.
use crate::{
    app::{App, admin, num, present, text},
    repeat, templates,
};

fn template(key: &str) -> bool {
    repeat::is_text_key(key) || matches!(key, "rules" | "welcome" | "goodbye" | "commentText")
}
fn change(
    config: &Value,
    key: &str,
    value: Option<&str>,
) -> std::result::Result<(Value, String), String> {
    if key == "exceptChannels" && value.is_some() {
        let (mut next, page) = settings::change(config, key, value)?;
        if next[key] != config[key] {
            next.as_object_mut().unwrap().remove("senderNames");
        }
        return Ok((next, page));
    }
    if key.split('.').next() == Some("lockJoin") {
        // A button from a panel created before per-entry modes existed.
        let (mut next, page) = settings::change(config, key, value)?;
        if let Some(fields) = next.as_object_mut() {
            fields.remove("joinBlock");
        }
        Ok((next, page))
    } else if crate::cleanup::command_cleanup::handles(key) {
        crate::cleanup::command_cleanup::change(config, key, value)
    } else if crate::bot_additions::handles(key) {
        crate::bot_additions::change(config, key, value)
    } else if crate::entry_limits::handles(key) {
        crate::entry_limits::change(config, key, value)
    } else if crate::entry_policy::handles(key) {
        crate::entry_policy::change(config, key, value)
    } else if crate::named_roles::handles(key) {
        crate::named_roles::change(config, key, value)
    } else if let Some(result) = crate::admission_menu::change(config, key, value) {
        result
    } else if repeat::handles(key) {
        repeat::change(config, key, value)
    } else {
        settings::change(config, key, value)
    }
}
pub(crate) fn apply_input(
    mut config: Value,
    state: &Value,
    m: &Value,
) -> std::result::Result<(Value, String), String> {
    let field = text(&state["key"]);
    let value = text(&m["text"]);
    let op = text(&state["op"]);
    if op == "e"
        && (field.starts_with("resp.") || matches!(field, "bind_custom_add" | "bind_replies_add"))
    {
        return crate::personal::input(&config, state, m);
    }
    if repeat::poll::attached(&config, field) {
        return Err(
            "Для опроса нельзя задать текст, вложения или кнопки. Добавьте отдельную публикацию."
                .into(),
        );
    }
    match op {
        "m" if template(field) => {
            config["attachments"][field] = if value.trim() == "-" {
                Value::Null
            } else {
                templates::attachment(m)
                    .ok_or("Пришлите фото, видео, GIF, документ, аудио или голосовое сообщение.")?
            };
        }
        "b" if template(field) => {
            config["buttons"][field] = templates::buttons(value).map_err(|e| e.to_string())?
        }
        "a" | "d" if matches!(field, "bannedWords" | "bannedWords2") => {
            let mut list = config[field].as_array().cloned().unwrap_or_default();
            if op == "d" {
                // Older versions accepted unmatched quotes and incomplete
                // expressions as plain text. The exact entry must be removable
                // even if the new parser would refuse to add it.
                let spelling = value.trim().to_lowercase();
                if list.iter().any(|entry| entry == &spelling) {
                    list.retain(|entry| entry != &spelling);
                    config[field] = json!(list);
                    return Ok((
                        config,
                        if field == "bannedWords" {
                            "words"
                        } else {
                            "words2"
                        }
                        .into(),
                    ));
                }
            }
            let (incoming, page) = settings::change(&config, field, Some(value))?;
            for item in incoming[field].as_array().into_iter().flatten() {
                if op == "d" {
                    list.retain(|v| v != item);
                } else if !list.contains(item) {
                    list.push(item.clone());
                }
            }
            if list.len() > 100 {
                return Err("В списке может быть не более 100 слов и фраз.".into());
            }
            config[field] = json!(list);
            return Ok((config, page));
        }
        "e" | "" => {
            let article = if template(field) && m["rich_message"].is_object() {
                Some(crate::article_template::capture(m)?)
            } else {
                None
            };
            let (mut updated, page) = change(
                &config,
                field,
                Some(if article.is_some() {
                    "📰 Статья"
                } else {
                    value
                }),
            )?;
            if let Some(post) = article {
                updated[field] = json!(post.body);
                updated["formatting"][field] = post.formatting;
            } else if template(field) {
                let rich = crate::rich_text::authored(m, text(&updated[field]));
                updated[field] = json!(rich.body);
                updated["formatting"][field] = json!(rich.entities);
            }
            if !template(field) || config["lang"] == "en" {
                return Ok((updated, page));
            }
            config = updated;
        }
        _ => return Err("Откройте настройки заново.".into()),
    }
    Ok((config, format!("edit_{field}")))
}
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::{commands, settings};

pub(crate) fn view(chat: &Value, config: &Value, page: &str) -> Value {
    let id = num(&chat["id"]);
    let view = crate::named_roles::render(id, config, page)
        .or_else(|| crate::bot_additions::render(id, config, page))
        .or_else(|| crate::entry_limits::render(id, config, page))
        .or_else(|| crate::entry_policy::render(id, config, page))
        .or_else(|| crate::subscriptions::render(id, config, page))
        .or_else(|| crate::audit::render(id, config, page))
        .or_else(|| crate::group_modes::render(id, config, page, chrono::Utc::now().timestamp()))
        .or_else(|| crate::blocked_media::render(id, config, page))
        .or_else(|| repeat::render(id, config, page))
        .or_else(|| crate::admission_menu::render(id, config, page))
        .or_else(|| crate::warning_panel::render(id, config, page))
        .or_else(|| crate::cleanup::render(id, config, page))
        .or_else(|| crate::users::render(id, config, page))
        .or_else(|| crate::mentions::render(id, config, page))
        .unwrap_or_else(|| {
            settings::settings(
                chat,
                config,
                if page == "mention_filter" {
                    "mentions"
                } else {
                    page
                },
            )
        });
    let mut view = crate::subscriptions::decorate(view, id, config, page);
    crate::trusted_channels::decorate(&mut view, id, config, page);
    if page == "block"
        && let Some(rows) = view["reply_markup"]["inline_keyboard"].as_array_mut()
    {
        crate::entry_policy::decorate(rows, id, config);
        crate::entry_limits::decorate(rows, id, config);
        let label = if config["lang"] == "en" {
            "📛 Shared blacklists"
        } else {
            "📛 Общие чёрные списки"
        };
        rows.insert(
            rows.len().min(1),
            json!([{"text":label,"callback_data":format!("blg:{id}:open")}]),
        );
    }
    view
}

fn edit_page<'a>(field: &str, page: &'a str) -> &'a str {
    match field.split('.').next().unwrap_or_default() {
        "notifyMentions" => "mentions",
        "mentions" | "maxMentions" => "mention_filter",
        "deleteCommands" => "delete_commands",
        "silent" if page == "warnings" => "delete_automatic",
        "duration" | "autoWarnDuration" if page == "warnings" => "warnings_more",
        "deleteService" => "delete_service",
        "keepMessages" => "delete_auto",
        _ => page,
    }
}

pub(crate) fn pending(chat: i64, user: i64) -> String {
    format!("edit:{chat}:{user}")
}

pub fn choose(chat: i64, bot: &Value) -> Value {
    let username = text(&bot["username"]);
    json!({"text":"Где вам удобнее настроить группу?\nВ общем чате меню увидят все участники.", "reply_markup":{"inline_keyboard":[
        [{"text":"👥 Настроить в группе","callback_data":format!("s:{chat}:main")}],
        [{"text":"💬 Перейти в личный чат","url":format!("https://t.me/{username}?start=settings_{chat}")}]
    ]}})
}

pub fn intro(id: i64) -> Value {
    json!({"text":"Я в группе. В /settings можно выбрать, как встречать новичков, что считать спамом и кому отправлять жалобы.",
      "reply_markup":{"inline_keyboard":[[
        {"text":"🌐 Язык","callback_data":format!("s:{id}:lang")},
        {"text":"⚙️ Настроить группу","callback_data":format!("s:{id}:choose")}
    ]]}})
}

impl App {
    pub(crate) async fn require_founder(&self, group: i64, user: i64) -> Result<()> {
        ensure!(group < 0 && user > 0, "Команда доступна в группе.");
        let role = self.role(group, user).await?;
        ensure!(
            role == "owner" || self.store.member(group, user)?["role"] == "cofounder",
            "Настройка доступна только владельцу и сооснователям группы."
        );
        Ok(())
    }

    pub(crate) async fn group_preferences(
        &self,
        ctx: &crate::app::Context<'_>,
        cmd: &Value,
    ) -> Result<()> {
        let group = ctx.group();
        let chat = self.panel_chat(group, ctx.actor()).await?;
        let mut cfg = self.config(group)?;
        let page = if cmd["name"] == "whosettings" {
            self.require_founder(group, ctx.actor()).await?;
            "access"
        } else {
            let code = text(&cmd["args"]).trim().to_lowercase();
            if matches!(code.as_str(), "ru" | "en") {
                cfg["lang"] = json!(code);
                self.store.save(group, &cfg, ctx.now)?;
            }
            "lang"
        };
        let mut page = view(&chat, &cfg, page);
        if ctx.message["is_topic_message"] == true {
            page["message_thread_id"] = ctx.message["message_thread_id"].clone();
        }
        self.api.send(group, page).await?;
        Ok(())
    }

    pub(crate) fn check_panel_member(&self, group: i64, user: i64, live: &Value) -> Result<()> {
        ensure!(
            present(live) && live["user"]["id"] == user,
            "Участник больше не состоит в группе."
        );
        match text(&live["status"]) {
            "creator" => {}
            "administrator" => ensure!(
                self.config(group)?["requireChangeInfo"] != true
                    || live["can_change_info"] == true
                    || self.store.member(group, user)?["role"] == "cofounder",
                "Настройки может менять администратор с правом изменения профиля группы."
            ),
            _ => ensure!(
                self.store.member(group, user)?["role"] == "cofounder",
                "Настройки доступны только администраторам этой группы."
            ),
        }
        Ok(())
    }

    pub(crate) async fn panel_chat(&self, group: i64, user: i64) -> Result<Value> {
        self.panel_access(group, user).await.map(|(chat, _)| chat)
    }

    pub(crate) async fn panel_access(&self, group: i64, user: i64) -> Result<(Value, Value)> {
        ensure!(
            group < 0 && user > 0,
            "Настройки доступны только администраторам этой группы."
        );
        ensure!(
            self.store.upgraded_to(group)?.is_none(),
            "Откройте настройки новой супергруппы."
        );
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":user}))
            .await?;
        self.check_panel_member(group, user, &live)?;
        let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
        ensure!(
            chat["id"] == group && matches!(text(&chat["type"]), "group" | "supergroup"),
            "Выберите группу для управления."
        );
        self.store.remember_group(group, user)?;
        Ok((chat, live))
    }

    pub async fn private_panel(&self, user: i64, group: i64, now: i64) -> Result<()> {
        let chat = self.panel_chat(group, user).await?;
        let cfg = self.config(group)?;
        let sent = self.api.send(user, view(&chat, &cfg, "main")).await?;
        self.settings_opened(&chat, user, &sent, &cfg, now).await;
        Ok(())
    }

    pub async fn editing(&self, m: &Value, now: i64) -> Result<bool> {
        let id = num(&m["chat"]["id"]);
        let uid = num(&m["from"]["id"]);
        let key = pending(id, uid);
        let state = self.store.get(&key, now)?;
        let value = text(&m["text"]);
        let field = text(&state["key"]);
        let accepts_media =
            field.starts_with("resp.") || matches!(field, "bind_custom_add" | "bind_replies_add");
        if state.is_null()
            || (value.is_empty()
                && state["op"] != "m"
                && state["op"] != "poll"
                && !(field == "timezone"
                    && state["op"] == "e"
                    && id == uid
                    && id > 0
                    && m["chat"]["type"] == "private"
                    && m["location"].is_object())
                && !(accepts_media && templates::attachment(m).is_some())
                && !((template(field) || accepts_media)
                    && state["op"] == "e"
                    && m["rich_message"].is_object()))
        {
            return Ok(false);
        }
        let command = if settings::is_forwarded(m) {
            Value::Null
        } else {
            commands::parse(&json!({"text":value,"username":self.bot["username"]}))
        };
        let name = text(&command["name"]);
        if matches!(
            name,
            "cancel"
                | "start"
                | "settings"
                | "help"
                | "support"
                | "lang"
                | "status"
                | "groups"
                | "ownedgroups"
                | "umh"
                | "pro"
                | "unpro"
        ) {
            self.store.remove(&key)?;
            if field == "timezone" && id == uid && id > 0 {
                self.close_location_keyboard(id, "Выбор часового пояса отменён.")
                    .await?;
                return Ok(name == "cancel");
            }
            if name == "cancel" {
                self.api
                    .send(id, json!({"text":"Изменение отменено."}))
                    .await?;
                return Ok(true);
            }
            return Ok(false);
        }
        let group = num(&state["chat"]);
        ensure!(group == id || uid == id, "Откройте настройки заново.");
        if group == id && m["reply_to_message"]["message_id"] != state["prompt"] {
            return Ok(false);
        }
        let (chat, live) = self.panel_access(group, uid).await?;
        let field = text(&state["key"]);
        if crate::authority::founder_setting(field) || crate::named_roles::handles(field) {
            self.require_founder(group, uid).await?;
        }
        if state["op"] == "e" && field == "timezone" {
            self.edit_zone(&chat, &state, m, now).await?;
            return Ok(true);
        }
        let edited = if state["op"] == "poll" {
            repeat::poll::install(self.config(group)?, &state, m, now)
        } else if field == "subAdd" && state["op"] == "e" {
            self.add_subscription(group, uid, value)
                .await
                .map(|c| (c, "subscriptions".to_owned()))
                .map_err(|e| e.to_string())
        } else {
            apply_input(self.config(group)?, &state, m)
        };
        let (mut config, page) = match edited {
            Ok(data) => data,
            Err(error) => {
                self.api.send(id, json!({"text":error})).await?;
                return Ok(true);
            }
        };
        if matches!(field, "logChat" | "staffChat" | "requiredChannel") && num(&config[field]) != 0
        {
            let target = num(&config[field]);
            ensure!(
                target != group,
                "Укажите другой чат. Для этих настроек нужна отдельная группа или канал."
            );
            let member = self
                .api
                .call("getChatMember", json!({"chat_id":target,"user_id":uid}))
                .await?;
            ensure!(
                member["user"]["id"] == uid
                    && matches!(text(&member["status"]), "creator" | "administrator"),
                "Укажите группу или канал, где у вас есть права администратора."
            );
            if field == "logChat" {
                ensure!(
                    member["status"] == "creator",
                    "Укажите канал, которым вы владеете."
                );
                let dest = self.api.call("getChat", json!({"chat_id":target})).await?;
                ensure!(
                    dest["type"] == "channel" && dest["id"] == target,
                    "Укажите ID канала событий."
                );
                config["logPublic"] = json!(!crate::audit::private_channel(&dest, target));
            }
            let me = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":target,"user_id":self.bot["id"]}),
                )
                .await?;
            ensure!(
                me["user"]["id"] == self.bot["id"]
                    && me["status"] == "administrator"
                    && (field != "logChat" || me["can_post_messages"] == true),
                "Добавьте бота в указанный чат как администратора и проверьте его права."
            );
        }
        if field == "massDuration" && config["lockMass"] == true {
            self.entry_rights(
                &chat,
                &live,
                crate::entry_limits::mass_action(&config),
                num(&config[field]),
            )
            .await?;
        }
        if matches!(field, "botBanTime" | "botMuteTime" | "botWarnTime")
            && config["blockBots"] == true
        {
            self.entry_rights(
                &chat,
                &live,
                text(&config["botPenalty"]),
                num(&config[field]),
            )
            .await?;
        }
        if (field == "deleteAfter" || settings::service_field(field).is_some())
            && num(&config[field]) > 0
        {
            self.cleanup_rights(group, uid).await?;
        }
        if field == "requiredChannel" {
            crate::subscriptions::single_target(&mut config);
        }
        if field == "logChat" {
            config["logEvents"] = Value::Null;
            config["logOwner"] = Value::Null;
            if num(&config[field]) < 0 {
                config["logLinkedBy"] = json!(uid);
                config["logLink"] = json!(format!("{:032x}", rand::random::<u128>()));
            } else {
                for key in ["logPublic", "logLinkedBy", "logLink"] {
                    config[key] = Value::Null;
                }
            }
        }
        self.store.save(group, &config, now)?;
        self.schedule_repeats(group, &config, now)?;
        self.settings_note(&chat, &m["from"], &config, field, now)
            .await;
        self.store.remove(&key)?;
        let mut saved = view(&chat, &config, edit_page(field, &page));
        if page.starts_with("allow_") {
            saved["protect_content"] = json!(true);
        }
        self.api.send(id, saved).await?;
        Ok(true)
    }

    pub(crate) async fn edit(&self, msg: &Value, mut payload: Value) -> Result<()> {
        payload["chat_id"] = msg["chat"]["id"].clone();
        payload["message_id"] = msg["message_id"].clone();
        self.api.call("editMessageText", payload).await?;
        Ok(())
    }

    pub async fn callback(&self, q: &Value, now: i64) -> Result<String> {
        let data = text(&q["data"]);
        let m = &q["message"];
        let user = &q["from"];
        let uid = num(&user["id"]);
        let id = num(&m["chat"]["id"]);
        ensure!(
            id != 0 && uid > 0 && m["from"]["id"] == self.bot["id"],
            "Эта кнопка устарела."
        );
        ensure!(
            id > 0 || self.store.upgraded_to(id)?.is_none(),
            "Откройте настройки новой супергруппы."
        );
        if data.starts_with("popup:") || data.starts_with("dismiss:") {
            return self.response_button(q, now).await;
        }
        if data.starts_with("bl:") {
            return self.list_callback(q, now).await;
        }
        if data.starts_with("blg:") {
            return self.group_list_callback(q, now).await;
        }
        if data.starts_with("trial:") {
            return self.trial_button(q, now).await;
        }
        if data.starts_with("chrole:") {
            return self.confirm_channel_role(q, now).await;
        }
        if data.starts_with("counter:") {
            return self.counter_button(q, now).await;
        }
        if data.starts_with("unlink:") {
            return self.unlink_callback(q, now).await;
        }
        if data.starts_with("invite:") {
            return self.invite_callback(q, now).await;
        }
        if data.starts_with("play:") {
            return self.play(q, now).await;
        }
        if data.starts_with("tgadm:") {
            return self.admin_callback(q, now).await;
        }
        if data.starts_with("post:") {
            return self.post_callback(q, now).await;
        }
        if data.starts_with("savecfg:") {
            return self.backup_callback(q, now).await;
        }
        if data.starts_with("block-file:") {
            return self.choose_media_block(q, now).await;
        }
        if data.starts_with("unpin:") {
            return self.unpin_callback(q, now).await;
        }
        if data.starts_with("perm:") {
            return self.permission_callback(q, now).await;
        }
        if data.starts_with("sender:") {
            return self.sender_callback(q, now).await;
        }
        if data.starts_with("multi:") {
            return self.multi_callback(q, now).await;
        }
        if data.starts_with("member:") {
            return self.member_callback(q, now).await;
        }
        if data.starts_with("users:") {
            return self.users_callback(q, now).await;
        }
        if data.starts_with("clean:") {
            return self.cleanup_callback(q, now).await;
        }
        if data.starts_with("report:") {
            return self.resolve_report(q, now).await;
        }
        if let Some(page) = data.strip_prefix("h:") {
            if page.starts_with("groups.") || page.starts_with("owned.") || page == "pick_group" {
                ensure!(
                    id == uid && m["chat"]["type"] == "private",
                    "Откройте /settings в личном чате."
                );
                self.store.remove(&pending(id, uid))?;
                if page == "pick_group" {
                    self.pick_group(uid, now).await?;
                } else {
                    let (kind, number) = page.split_once('.').unwrap();
                    self.edit(
                        m,
                        self.group_directory(uid, number.parse()?, now, kind == "owned")
                            .await?,
                    )
                    .await?;
                }
                return Ok(String::new());
            }
            if matches!(page, "home" | "home_en") {
                ensure!(
                    id == uid && m["chat"]["type"] == "private",
                    "Откройте главное меню в личном чате."
                );
                self.store.put(
                    &format!("language:{uid}"),
                    &json!(if page == "home_en" { "en" } else { "ru" }),
                    0,
                )?;
            }
            let payload = match page {
                "home" | "home_en" => settings::home(&self.bot, page.ends_with("_en")),
                _ => settings::help(page),
            };
            self.edit(m, payload).await?;
            return Ok(String::new());
        }
        let mut parts = data.splitn(3, ':');
        let op = parts.next().unwrap_or_default();
        let group = parts
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or_default();
        let key = parts.next().unwrap_or_default();
        ensure!(
            group < 0
                && (group == id || ((op == "c" || id == uid) && m["chat"]["type"] == "private")),
            "Кнопка недоступна в этом чате."
        );
        let config = self.config(group)?;
        if op == "c" {
            let config = crate::group_modes::admission_policy(config, now);
            let chat = json!({"id":group});
            return self
                .context(&chat, user, m, &config, "user", now)
                .captcha_answer(data)
                .await;
        }
        if op == "roster" {
            return self.roster_callback(q, group, key, now).await;
        }
        if op == "inactive" {
            let role = self.role(group, uid).await?;
            ensure!(admin(&role), "Только для администраторов.");
            let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
            self.context(&chat, user, m, &config, &role, now)
                .inactive_callback(data)
                .await?;
            return Ok(String::new());
        }
        if op == "demo" {
            return Ok(if key == "notice" {
                "Это пример. Права и предупреждения участников не меняются."
            } else {
                "Это предпросмотр. Проверка не запущена."
            }
            .into());
        }
        let (chat, live) = self.panel_access(group, uid).await?;
        if matches!(op, "warnall" | "warnone")
            && !key.starts_with("back.")
            && live["status"] == "administrator"
        {
            ensure!(
                live["can_restrict_members"] == true,
                "Для снятия предупреждений нужно право ограничивать участников."
            );
        }
        let config = self.config(group)?;
        let state = pending(id, uid);
        if id == group
            && (key.starts_with("allow_")
                || key == "allowedLinks"
                || key == "shared_telegram"
                || key.starts_with("sharedTelegram."))
        {
            let page = if key.starts_with("allow_telegram")
                || key == "shared_telegram"
                || key.starts_with("sharedTelegram.")
            {
                "allow_telegram"
            } else {
                "allow_links"
            };
            let mut list = view(&chat, &config, page);
            list["protect_content"] = json!(true);
            self.api.send(uid, list).await.map_err(|_| {
                anyhow::anyhow!("Сначала откройте личный чат с ботом и нажмите «Старт».")
            })?;
            return Ok(if config["lang"] == "en" {
                "I sent the exceptions in private."
            } else {
                "Исключения отправлены в личные сообщения."
            }
            .into());
        }
        if id == uid
            && matches!(op, "s" | "x" | "t" | "m" | "b" | "a" | "d" | "e")
            && key != "timezone"
        {
            let old = self.store.get(&state, now)?;
            if old["key"] == "timezone" && old["selection"].is_null() {
                self.store.remove_state(&state, &old)?;
                self.close_location_keyboard(
                    id,
                    if config["lang"] == "en" {
                        "Time zone selection cancelled."
                    } else {
                        "Выбор часового пояса отменён."
                    },
                )
                .await?;
            }
        }
        if matches!(op, "t" | "e")
            && (crate::authority::founder_setting(key) || crate::named_roles::handles(key))
        {
            self.require_founder(group, uid).await?;
        }
        match op {
            "wordhelp" => {
                let current = self.store.get(&state, now)?;
                let field = text(&current["key"]);
                let operation = text(&current["op"]);
                ensure!(
                    id == uid
                        && m["chat"]["type"] == "private"
                        && current["chat"] == group
                        && num(&current["prompt"]) > 0
                        && current["prompt"] == m["message_id"]
                        && matches!(field, "bannedWords" | "bannedWords2")
                        && matches!(operation, "a" | "d"),
                    "Эта форма уже закрыта. Откройте список заново."
                );
                let payload = if key == "cancel" {
                    ensure!(
                        self.store.remove_state(&state, &current)?,
                        "Форма уже закрыта."
                    );
                    let page = if field == "bannedWords2" {
                        "words2"
                    } else {
                        "words"
                    };
                    view(&chat, &config, page)
                } else {
                    ensure!(
                        operation == "a" && matches!(key, "examples" | "short"),
                        "Кнопка недоступна."
                    );
                    settings::word_prompt(group, &config, field, operation, key == "examples")
                };
                self.edit(m, payload).await?;
            }
            "try" => {
                self.store.remove(&state)?;
                return self.start_trial(&chat, user, &config, key, now, None).await;
            }
            "catalog" => {
                ensure!(
                    id == uid && m["chat"]["type"] == "private",
                    "Откройте /commands в группе."
                );
                let page = key
                    .parse::<usize>()
                    .ok()
                    .filter(|v| *v < 100)
                    .ok_or_else(|| anyhow::anyhow!("Откройте /commands в группе."))?;
                self.edit(m, crate::personal::command_index(group, &config, page))
                    .await?;
                return Ok(String::new());
            }
            "trust" => return self.trusted_forward_button(q, &chat, key, now).await,
            "zone" => return self.zone_choice(&chat, q, key, now).await,
            "sub" => return self.subscription_action(q, &chat, key, now).await,
            "audit" => return self.audit_callback(q, &chat, key, now).await,
            "mode" => return self.mode_callback(q, &chat, key, now).await,
            "files" => return self.blocked_file(q, group, key, now).await,
            "preview" => {
                return self
                    .response_preview(key, m, user, &chat, &config, now)
                    .await;
            }
            "warnview" => return self.public_warnings(q, group, key, now).await,
            "warnall" => return self.clear_group_warnings(q, group, key, now).await,
            "warnone" => return self.remove_selected_warning(q, group, key, now).await,
            "x" => {
                self.store.remove(&state)?;
                self.api
                    .call(
                        "deleteMessage",
                        json!({"chat_id":id,"message_id":m["message_id"]}),
                    )
                    .await?;
            }
            "s" => {
                self.store.remove(&state)?;
                if key.starts_with("resp.")
                    && tgmoderator::bindings::responses::resolve(
                        &config,
                        key.split(':').next().unwrap_or_default(),
                    )
                    .is_none()
                {
                    anyhow::bail!("Кнопка устарела. Снова откройте список команд.");
                }
                let payload = if key == "choose" {
                    choose(group, &self.bot)
                } else if let Some(page) = crate::group_modes::render(group, &config, key, now) {
                    page
                } else if let Some(page) = self.post_details(group, &config, key)? {
                    page
                } else if let Some(example) = key.strip_prefix("ex:") {
                    let ctx = self.context(&chat, user, m, &config, "admin", now);
                    let sample = ctx.example_receipt(example)?;
                    if id == group {
                        self.api.send(uid, sample).await.map_err(|_| {
                            anyhow::anyhow!(
                                "Сначала откройте личный чат с ботом и нажмите «Старт»."
                            )
                        })?;
                        return Ok("Пример отправлен в личные сообщения.".into());
                    }
                    sample
                } else if key == "diagnostics" {
                    ensure!(
                        id == uid && m["chat"]["type"] == "private",
                        "Откройте /status в личном чате."
                    );
                    self.group_status(&chat, &config, uid, now).await?
                } else if key == "guard_diagnostics" {
                    self.guard_health(group, &config, now).await?
                } else if let Some(period) = key.strip_prefix("guard_stats.") {
                    self.guard_stats(group, now, period.parse()?)?
                } else if matches!(key, "guard_preview" | "cap_preview") {
                    crate::admission_menu::preview(&chat, user, &config, key == "guard_preview")
                } else if key == "warning_list"
                    || key.starts_with("warning_list.")
                    || key.starts_with("warning_user.")
                {
                    let mut page = self.warning_page(group, &config, key, now)?;
                    if id == group
                        && (key.starts_with("warning_user.") || config["hideUsers"] == true)
                    {
                        page["protect_content"] = json!(true);
                        self.api.send(uid, page).await.map_err(|_| {
                            anyhow::anyhow!("Откройте личный чат с ботом и нажмите «Старт».")
                        })?;
                        return Ok("Отправлено в личные сообщения.".into());
                    }
                    page
                } else {
                    view(&chat, &config, key)
                };
                self.edit(m, payload).await?;
                if key == "main" {
                    self.settings_opened(&chat, uid, m, &config, now).await;
                }
            }
            "poll" => {
                self.ask_poll(&chat, uid, &config, key, now).await?;
                if id != uid {
                    self.store.remove(&state)?;
                    return Ok("Пришлите опрос в личные сообщения бота.".into());
                }
            }
            "t" => {
                repeat::poll::may_enable(&config, key, uid, now)?;
                let (mut next, page) = change(&config, key, None).map_err(anyhow::Error::msg)?;
                self.authorize_post_pin(group, &live, &mut next, key)
                    .await?;
                if (key.starts_with("massAction.") || key.split('.').next() == Some("lockMass"))
                    && next["lockMass"] == true
                {
                    self.entry_rights(
                        &chat,
                        &live,
                        crate::entry_limits::mass_action(&next),
                        crate::entry_limits::duration(&next),
                    )
                    .await?;
                }
                if (key == "botGate.on" || key == "blockBots" || key.starts_with("botPenalty."))
                    && next["blockBots"] == true
                {
                    let action = text(&next["botPenalty"]);
                    self.entry_rights(
                        &chat,
                        &live,
                        action,
                        crate::bot_additions::duration(&next, action),
                    )
                    .await?;
                }
                if matches!(key, "editMode.late" | "editMode.all" | "deleteService.on")
                    || (settings::service_field(key.split('.').next().unwrap_or_default())
                        .is_some()
                        && !key.ends_with(".off"))
                    || (crate::cleanup::command_cleanup::handles(key) && !key.ends_with(".off"))
                {
                    self.cleanup_rights(group, uid).await?;
                }
                if key == "checkInvite.gate" {
                    self.check_invite_rights(&chat).await?;
                }
                let timer_key = key.split('.').next().unwrap_or_default();
                if matches!(
                    timer_key,
                    "timerIgnore" | "timerIgnoreChannels" | "timerProtectStaff" | "deleteAfter"
                ) && num(&next["deleteAfter"]) > 0
                {
                    self.cleanup_rights(group, uid).await?;
                }
                if next["scanMedia"] == true && config["scanMedia"] != true {
                    let Some(path) = crate::local_models::configured() else {
                        anyhow::bail!(
                            "Сначала подключите локальную проверку файлов на сервере бота."
                        );
                    };
                    ensure!(
                        tokio::time::timeout(
                            std::time::Duration::from_secs(3),
                            crate::local_models::request(&path, 0, &[])
                        )
                        .await
                        .is_ok_and(|r| r.is_ok_and(|v| v["ready"] == true)),
                        "Проверка медиа сейчас недоступна. Повторите позже."
                    );
                }
                self.store.save(group, &next, now)?;
                self.schedule_repeats(group, &next, now)?;
                self.settings_note(&chat, user, &next, key, now).await;
                self.store.remove(&state)?;
                self.edit(m, view(&chat, &next, edit_page(key, &page)))
                    .await?;
            }
            "v" => {
                let (field, part) = key.split_once('.').unwrap_or_default();
                ensure!(template(field), "Кнопка недоступна.");
                if repeat::poll::attached(&config, field) {
                    ensure!(part == "all", "Откройте настройки опроса заново.");
                    self.preview_poll(&config, field, uid).await?;
                    return Ok("Опрос отправлен в личные сообщения.".into());
                }
                let topic = if field == "commentText" {
                    m["message_id"].as_i64()
                } else if m["is_topic_message"] == true {
                    m["message_thread_id"].as_i64()
                } else {
                    None
                };
                templates::send(
                    &self.api,
                    id,
                    &config,
                    field,
                    crate::rich_text::configured(&config, field, user, &chat),
                    part,
                    topic,
                )
                .await?;
            }
            "e" | "m" | "b" | "a" | "d" => {
                ensure!(
                    !repeat::poll::attached(&config, key),
                    "К опросу нельзя прикрепить текст, медиа или кнопки."
                );
                let mut payload = if matches!(op, "a" | "d")
                    && matches!(key, "bannedWords" | "bannedWords2")
                {
                    settings::word_prompt(group, &config, key, op, id == group)
                } else {
                    let prompt=match op {
                    "m" if template(key)=>Some("Пришлите фото, видео, GIF, документ, аудио или голосовое сообщение. Для удаления отправьте «-». Для отмены — /cancel.".into()),
                    "b" if template(key)=>Some("Отправьте кнопки в формате «Название - https://example.org». Каждый ряд с новой строки, кнопки в ряду разделите знаком « | ». Для очистки отправьте «-». Для отмены — /cancel.".into()),
                    "e"=>crate::bot_additions::prompt(key,&config).or_else(||crate::entry_limits::prompt(key,&config)).or_else(||crate::entry_policy::prompt(key)).or_else(||crate::named_roles::prompt(key)).or_else(||crate::subscriptions::prompt(key)).or_else(||repeat::prompt(key)).or_else(||crate::admission_menu::prompt(key)).or_else(||settings::prompt(key,&config)),
                    _=>None,
                };
                    let Some(prompt) = prompt else {
                        return Ok("Выберите параметр заново.".into());
                    };
                    json!({"text":prompt})
                };
                if op == "e" && key == "timezone" && id == uid && id > 0 {
                    payload["reply_markup"] = crate::zone_editor::keyboard(&config);
                }
                if id == group {
                    payload["reply_markup"] = json!({"force_reply":true,"input_field_placeholder":"Ответьте на это сообщение"});
                    if m["is_topic_message"] == true {
                        payload["message_thread_id"] = m["message_thread_id"].clone();
                    }
                }
                let sent = self.api.send(id, payload).await?;
                self.store.put(
                    &state,
                    &json!({"key":key,"op":op,"chat":group,"prompt":sent["message_id"]}),
                    now + 600,
                )?;
            }
            _ => return Ok("Кнопка устарела. Откройте меню заново.".into()),
        }
        Ok(String::new())
    }
}
