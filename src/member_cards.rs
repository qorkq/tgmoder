//! Interactive moderation messages. A random identifier binds each keyboard
//! to one chat, message, target and set of operations. Replacing a keyboard
//! invalidates the old identifier, even if a client kept its callback data.
use crate::{
    app::{App, Context, num, text},
    moderation::{Notice, mention, warning_summary},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

#[path = "exemptions.rs"]
pub(crate) mod exemptions;
#[path = "profile.rs"]
mod profile;
#[path = "receipt_sample.rs"]
mod sample;

const STALE: &str = "Кнопка устарела. Запросите сведения об участнике заново.";

struct Card {
    token: String,
    state: Value,
    rows: Vec<Vec<Value>>,
    body: String,
}

impl Card {
    fn new(id: i64, body: String, operation: Value) -> Self {
        Self {
            token: format!("{:032x}", rand::random::<u128>()),
            state: json!({"target":id,"operation":operation,"allowed":[]}),
            rows: Vec::new(),
            body,
        }
    }

    fn row(&mut self, actions: &[(&str, &str)]) {
        self.rows.push(
            actions
                .iter()
                .map(|(label, op)| {
                    self.state["allowed"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(op));
                    json!({"text":label,"callback_data":format!("member:{}:{op}",self.token)})
                })
                .collect(),
        );
    }

    fn permission_link(&mut self, bot: &Value) -> Value {
        self.state["permissions"] = json!(true);
        json!({"text":"🕹 Разрешения","url":format!("https://t.me/{}?start=perms_{}",text(&bot["username"]),self.token)})
    }

    async fn publish(
        mut self,
        ctx: &Context<'_>,
        edit: bool,
        dest: i64,
        automatic: bool,
    ) -> Result<()> {
        let mut payload = json!({"text":self.body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true},
            "reply_markup":{"inline_keyboard":self.rows}});
        let mid = if edit {
            let mid = num(&ctx.message["message_id"]);
            ensure!(ctx.message["chat"]["id"] == dest && mid > 0, "{STALE}");
            payload["chat_id"] = json!(dest);
            payload["message_id"] = json!(mid);
            ctx.api.call("editMessageText", payload).await?;
            mid
        } else {
            if dest == ctx.group() {
                if automatic && ctx.config["defaultTopic"].is_i64() {
                    payload["message_thread_id"] = ctx.config["defaultTopic"].clone();
                } else if ctx.message["is_topic_message"] == true
                    && ctx.message["message_thread_id"].is_number()
                {
                    payload["message_thread_id"] = ctx.message["message_thread_id"].clone();
                }
            }
            if self.state["penalty"] == true
                && !automatic
                && ctx.hide_manual_reply(dest)
                && self.state["incomplete"] != true
            {
                return Ok(());
            }
            let sent = ctx.api.send(dest, payload).await?;
            if self.state["penalty"] == true && !self.state["subscription"].is_object() {
                ctx.track_penalty_reply(dest, &sent, automatic);
            }
            num(&sent["message_id"])
        };
        if !self.rows.is_empty() && mid > 0 {
            self.state["group"] = json!(ctx.group());
            self.state["dest"] = json!(dest);
            self.state["message"] = json!(mid);
            ctx.store.put(
                &format!("member:{}", self.token),
                &self.state,
                ctx.now + 30 * 86400,
            )?;
        }
        Ok(())
    }
}

impl Context<'_> {
    fn notice_card(&self, notice: Notice) -> Result<Card> {
        let mut card = Card::new(notice.target, notice.body, notice.state);
        card.state["penalty"] = json!(true);
        card.state["incomplete"] = json!(notice.incomplete);
        let action = text(&card.state["operation"]["action"]).to_owned();
        if matches!(action.as_str(), "mute" | "ban") {
            card.state["original"] = json!(card.body);
        }
        match action.as_str() {
            "warn" => card.row(&[("Отменить предупреждение", "cancel")]),
            "ban" => card.row(&[("🔓 Снять бан", "unban")]),
            "mute" => {
                card.row(&[("🔊 Снять мут", "unmute")]);
                let link = card.permission_link(self.bot);
                card.rows[0].insert(0, link);
            }
            "warns" => self.warning_controls(&mut card)?,
            _ => {}
        }
        Ok(card)
    }

    pub(crate) async fn subscription_notice(
        &self,
        notice: Notice,
        joined: Option<bool>,
    ) -> Result<()> {
        let mut card = self.notice_card(notice)?;
        card.state["subscription"] = crate::subscriptions::policy(self.config);
        card.state["joined"] = json!(joined);
        let all = crate::subscriptions::ids(self.config);
        let links = self.public_subscriptions().await;
        if self.config["subscriptionAny"] == true {
            card.body.push_str(
                "\n\nПодпишитесь хотя бы на один из указанных чатов и пройдите проверку.",
            );
        } else {
            card.body.push_str(
                "\n\nПодпишитесь на обязательные каналы и группы, затем пройдите проверку.",
            );
        }
        if links.len() < all.len() {
            card.body
                .push_str(" Ссылки на закрытые чаты можно получить у администратора.");
        }
        card.rows
            .extend(links.into_iter().filter_map(|row| row.as_array().cloned()));
        card.row(&[("✅ Проверить подписку", "subcheck")]);
        card.publish(self, false, self.group(), true).await
    }

    pub async fn send_notice(&self, notice: Notice, automatic: bool) -> Result<()> {
        let dest = if automatic {
            self.group()
        } else {
            self.message["chat"]["id"]
                .as_i64()
                .unwrap_or_else(|| self.group())
        };
        self.notice_card(notice)?
            .publish(self, false, dest, automatic)
            .await
    }

    fn warning_controls(&self, card: &mut Card) -> Result<()> {
        let id = num(&card.state["target"]);
        let snapshot = self.store.warning_snapshot(self.group(), Some(id))?;
        card.state["snapshot"] = json!(snapshot);
        if snapshot > 0 {
            card.row(&[("-1", "less"), ("+1", "more")]);
            card.row(&[("Снять все предупреждения", "reset")]);
        } else {
            card.row(&[("+1", "more")]);
        }
        Ok(())
    }

    pub async fn warning_card(&self, user: &Value, hide: bool, edit: bool) -> Result<()> {
        let id = num(&user["id"]);
        let member = self.store.member(self.group(), id)?;
        let who = if hide {
            "Участник".into()
        } else {
            mention(user)
        };
        let body = warning_summary(&who, num(&member["warns"]), num(&self.config["warnLimit"]));
        let mut card = Card::new(id, body, json!({"action":"warns"}));
        card.state["hide"] = json!(hide);
        self.warning_controls(&mut card)?;
        let dest = self.message["chat"]["id"]
            .as_i64()
            .unwrap_or_else(|| self.group());
        card.publish(self, edit, dest, false).await
    }

    async fn undo_sanction(&self, state: &Value, action: &str, live: &Value) -> Result<()> {
        let id = num(&state["target"]);
        let applied = &state["operation"];
        let muted = action == "unmute";
        ensure!(crate::mute::matches_live(live, applied), "{STALE}");
        let notice = self
            .punish_checked(id, action, 0, "", Some(applied))
            .await?;
        let label = if muted {
            "Мут снят"
        } else {
            "Бан снят"
        };
        let body = format!("{}\n\n✅ <b>{label}</b>", text(&state["original"]));
        let dest = num(&state["dest"]);
        Card::new(id, body, Value::Null)
            .publish(self, true, dest, false)
            .await?;
        if !muted {
            self.send_notice(notice, false).await?;
        }
        Ok(())
    }
}

impl App {
    pub async fn member_callback(&self, q: &Value, now: i64) -> Result<String> {
        let data = text(&q["data"]).strip_prefix("member:").unwrap_or_default();
        let (token, op) = data.split_once(':').unwrap_or_default();
        let key = format!("member:{token}");
        let state = self.store.get(&key, now)?;
        let m = &q["message"];
        let actor = num(&q["from"]["id"]);
        let group = num(&state["group"]);
        let id = num(&state["target"]);
        let dest = num(&m["chat"]["id"]);
        ensure!(
            group < 0
                && id > 0
                && state["dest"] == dest
                && (dest == group || dest == actor)
                && m["message_id"] == state["message"]
                && state["allowed"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|s| s == op)),
            "{STALE}"
        );
        let role = self.role(group, actor).await?;
        let config = self.config(group)?;
        let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
        ensure!(chat["id"] == group, "{STALE}");
        let ctx = self.context(&chat, &q["from"], m, &config, &role, now);
        if op == "subcheck" {
            ensure!(
                actor == id
                    && dest == group
                    && config["subscriptionSelf"] == true
                    && config["subscription"] == "mute"
                    && state["operation"]["action"] == "mute"
                    && state["operation"]["moderator"] == actor
                    && state["subscription"] == crate::subscriptions::policy(&config)
                    && self
                        .store
                        .get(&format!("captcha:{group}:{id}"), 0)?
                        .is_null(),
                "{STALE}"
            );
            match ctx.subscribed(false).await {
                Some(true) => {}
                Some(false) => return Ok(
                    "Подписка пока не подтверждена. Вступите в нужные чаты и попробуйте ещё раз."
                        .into(),
                ),
                None => {
                    return Ok("Telegram не подтвердил подписку. Повторите проверку позже.".into());
                }
            }
            // The identical ticket and Telegram permission set are checked again
            // inside punish_checked before reverting this specific restriction.
            ctx.punish_checked(
                id,
                "unmute",
                0,
                "Подписка подтверждена",
                Some(&state["operation"]),
            )
            .await?;
            self.store.remove_state(&key, &state)?;
            if let Some(verified) = state["joined"].as_bool() {
                ctx.resume_join(verified).await?;
            }
            let _=self.edit(m,json!({"text":format!("{}\n\n<b>Подписка подтверждена. Ограничение снято.</b>",text(&state["original"])),"parse_mode":"HTML"})).await;
            return Ok("Подписка подтверждена.".into());
        }
        if matches!(op, "info" | "roles" | "warnings" | "askmute" | "askban")
            || op == "free"
            || op.starts_with("free.")
            || op.starts_with("role.")
            || op.starts_with("nr.")
            || op.starts_with("apply.")
        {
            let live = self
                .api
                .call("getChatMember", json!({"chat_id":group,"user_id":id}))
                .await?;
            ctx.profile_action(op, &state, &live).await?;
            self.store.remove(&key)?;
            return Ok(String::new());
        }
        let command = match op {
            "more" => "warn",
            "less" | "reset" | "cancel" => "unwarn",
            "unban" | "unmute" => op,
            _ => bail!("{STALE}"),
        };
        ensure!(
            ctx.allowed(command),
            "Нельзя выполнить это действие с вашей ролью."
        );
        ctx.require_authority(command).await?;
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        let local = self.store.member(group, id)?;
        ensure!(
            live["user"]["id"] == id
                && id != actor
                && id != num(&self.bot["id"])
                && !matches!(text(&live["status"]), "creator" | "administrator")
                && matches!(text(&local["role"]), "" | "user" | "free"),
            "Нельзя применить действие к сотруднику группы."
        );
        if matches!(op, "unmute" | "unban") {
            ctx.undo_sanction(&state, op, &live).await?;
        } else {
            let snapshot = num(&state["snapshot"]);
            let mut notice = None;
            if op != "cancel" && snapshot != self.store.warning_snapshot(group, Some(id))? {
                ctx.warning_card(&live["user"], state["hide"] == true, true)
                    .await?;
                self.store.remove(&key)?;
                return Ok(
                    "Список предупреждений обновился. Проверьте его и повторите действие.".into(),
                );
            }
            match op {
                "cancel" => {
                    ensure!(
                        self.store
                            .cancel_warning(group, id, num(&state["operation"]["seq"]))?,
                        "Кнопка устарела. Предупреждение уже снято."
                    );
                    ctx.log(&format!(
                        "Модератор {actor} отменил предупреждение участнику {id}"
                    ))
                    .await;
                }
                "more" | "less" => {
                    let result = ctx.punish(id, command, 0, "").await?;
                    if !matches!(text(&result.state["action"]), "warn" | "warns")
                        || result.incomplete
                    {
                        notice = Some(result);
                    }
                }
                "reset" => {
                    let count = self.store.clear_warnings(group, Some(id), snapshot)?;
                    ctx.log(&format!(
                        "Модератор {actor} сбросил предупреждения участника {id} · {count}"
                    ))
                    .await;
                }
                _ => bail!("{STALE}"),
            }
            if let Some(result) = notice {
                ctx.notice_card(result)?
                    .publish(&ctx, true, dest, false)
                    .await?;
            } else {
                ctx.warning_card(&live["user"], state["hide"] == true, true)
                    .await?;
            }
        }
        self.store.remove(&key)?;
        Ok(String::new())
    }
}
