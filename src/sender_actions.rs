//! Single-channel commands, confirmation and revocation of a specific receipt.
use super::*;
use std::fmt::Write as _;

const CONFIRM: &str = "Заблокировать канал";
const STOP: &str = "Отмена";

pub(super) fn details(state: &Value, offset: i64) -> String {
    let action = text(&state["action"]);
    let headline = match (action, state["native"] == true) {
        ("ban", true) => "⛔️ Бан канала в Telegram",
        ("ban", false) => "⛔️ Временный бан канала",
        ("mute", _) => "🔇 Мут канала",
        ("unban", _) => "✅ Бан канала снят",
        _ => "🔊 Мут канала снят",
    };
    let mut body = format!("<b>{headline}</b>\n{}", label(state));
    let restricted = matches!(action, "mute" | "ban");
    crate::moderation::notice_details(
        &mut body,
        restricted.then(|| num(&state["until"])),
        offset,
        text(&state["reason"]),
    );
    if restricted && state["native"] != true {
        body.push_str(
            "\n\nПока действует ограничение, я удаляю сообщения от имени этого канала в группе.",
        );
    }
    body
}

fn buttons(nonce: &str, stage: &str, kind: &str) -> Value {
    if stage == "apply" {
        json!([[{"text":CONFIRM,"callback_data":format!("sender:{nonce}:apply"),"style":"danger"},
             {"text":STOP,"callback_data":format!("sender:{nonce}:cancel")}]])
    } else {
        let undo = if kind == "ban" {
            "🔓 Снять бан"
        } else {
            "🔊 Снять мут"
        };
        json!([[{"text":undo,"callback_data":format!("sender:{nonce}:undo")}]])
    }
}

impl Context<'_> {
    pub(super) async fn sender_card(&self, mut data: Value, body: &str, edit: bool) -> Result<()> {
        let token = format!("{:032x}", rand::random::<u128>());
        let stage = text(&data["stage"]);
        let confirm = stage == "apply";
        let warning = matches!(stage, "warning" | "warnings");
        let live = confirm || stage == "undo" || warning;
        let rows = if warning {
            super::warnings::keyboard(&token, stage, num(&data["totals"]["n"]) > 0)
        } else if live {
            buttons(&token, stage, text(&data["item"]["action"]))
        } else {
            json!([])
        };
        let mut payload = json!({"text":body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true},
            "reply_markup":{"inline_keyboard":rows}});
        let (dest, mid) = if edit {
            let m = self.message;
            payload["chat_id"] = m["chat"]["id"].clone();
            payload["message_id"] = m["message_id"].clone();
            self.api.call("editMessageText", payload).await?;
            (num(&m["chat"]["id"]), num(&m["message_id"]))
        } else {
            let penalty = matches!(stage, "undo" | "done" | "warning");
            let automatic = data["automatic"] == true;
            let dest = self.message["chat"]["id"]
                .as_i64()
                .unwrap_or_else(|| self.group());
            if penalty && !automatic && self.hide_manual_reply(dest) && data["incomplete"] != true {
                return Ok(());
            }
            let sent = self.send(body, payload).await?;
            if penalty {
                self.track_penalty_reply(dest, &sent, automatic);
            }
            (num(&sent["chat"]["id"]), num(&sent["message_id"]))
        };
        if live && mid > 0 && (dest == self.group() || (dest > 0 && dest == self.actor())) {
            data["group"] = json!(self.group());
            data["dest"] = json!(dest);
            data["mid"] = json!(mid);
            data["actor"] = json!(self.actor());
            let mut deadline = self.now + if confirm { 120 } else { 30 * 86400 };
            if !confirm && num(&data["item"]["until"]) > 0 {
                deadline = deadline.min(num(&data["item"]["until"]));
            }
            if num(&data["expires"]) > 0 {
                deadline = deadline.min(num(&data["expires"]));
            }
            self.store
                .put(&format!("sender-btn:{token}"), &data, deadline)?;
        }
        Ok(())
    }

    pub(crate) async fn sender_receipt(
        &self,
        state: &Value,
        edit: bool,
        warning: &str,
    ) -> Result<()> {
        let undo = matches!(text(&state["action"]), "ban" | "mute");
        let mut body = details(state, num(&self.config["timezone"]));
        if undo && self.message["chat"]["type"] == "private" {
            body = format!("👥 <b>{}</b>\n\n{body}", escape(text(&self.chat["title"])));
            let _ = write!(
                body,
                "\n• <b>Назначено:</b> {}",
                timestamp(num(&state["issued"]), num(&self.config["timezone"]))
            );
            if state["native"] == true {
                body.push_str("\n\nЭто последняя запись бота. Telegram не сообщает о ручном снятии бана канала.");
            }
        }
        body.push_str(warning);
        self.sender_card(
            json!({"stage":if undo{"undo"}else{"done"},"item":state,
                "automatic":state["moderator"]==state["id"], "incomplete":!warning.is_empty()}),
            &body,
            edit,
        )
        .await
    }

    async fn finish_sender(&self, plan: &Value, edit: bool) -> Result<()> {
        let command = text(&plan["command"]);
        let kind = command.strip_prefix("del").unwrap_or(command);
        let receipt = self
            .apply_sender(
                &plan["item"],
                kind,
                num(&plan["seconds"]),
                text(&plan["reason"]),
                false,
                None,
            )
            .await?;
        let mut warning = "";
        if let Some(mid) = plan["delete"].as_i64().filter(|v| *v > 0)
            && self
                .api
                .call(
                    "deleteMessage",
                    json!({"chat_id":self.group(),"message_id":mid}),
                )
                .await
                .is_err()
        {
            warning = "\n⚠️ Удалить сообщение не удалось.";
        }
        self.sender_receipt(&receipt, edit, warning).await
    }

    pub(crate) async fn sender_command(&self, cmd: &Value) -> Result<bool> {
        let name = text(&cmd["name"]);
        if !matches!(
            name,
            "ban"
                | "unban"
                | "kick"
                | "mute"
                | "unmute"
                | "warn"
                | "delwarn"
                | "warns"
                | "unwarn"
                | "delban"
                | "delkick"
                | "delmute"
                | "del"
                | "logdel"
        ) {
            return Ok(false);
        }
        let reply = &self.message["reply_to_message"];
        let group = self.group();
        let delete = matches!(
            name,
            "del" | "logdel" | "delban" | "delkick" | "delmute" | "delwarn"
        );
        let item = if reply.is_object() {
            let Some(id) = sender(reply, group) else {
                return Ok(false);
            };
            let mut target = observe(self.store, group, &reply["sender_chat"], self.now)?;
            target["previous"] =
                self.store.get(&restriction_key(group, id), self.now)?["stamp"].clone();
            target
        } else {
            if delete {
                return Ok(false);
            }
            let Some(target) = self.known_sender(text(&cmd["target"]))? else {
                return Ok(false);
            };
            target
        };
        let id = num(&item["id"]);
        ensure!(
            self.actor() > 0
                && self.message["sender_chat"].is_null()
                && self.message["forward_origin"].is_null()
                && self.message["forward_date"].is_null()
                && self.message["via_bot"].is_null()
                && self.message["text"].is_string(),
            "Для ограничения канала отправьте команду от своего имени."
        );
        let mid = num(&reply["message_id"]);
        ensure!(!delete || mid > 0, "{UNKNOWN}");
        if matches!(name, "del" | "logdel") {
            ensure!(!self.has_channel_role(id)?, "{PROTECTED}");
            if name == "logdel" {
                self.copy_log(reply, false).await?;
            }
            self.api
                .call("deleteMessage", json!({"chat_id":group,"message_id":mid}))
                .await?;
            self.event(
                Event::Deletion,
                &format!(
                    "Модератор {} удалил сообщение {mid} от имени канала {id}",
                    self.actor()
                ),
            )
            .await;
            return Ok(true);
        }
        let kind = name.strip_prefix("del").unwrap_or(name);
        let seconds = num(&cmd["seconds"]);
        let why = text(&cmd["reason"])
            .trim()
            .chars()
            .take(700)
            .collect::<String>();
        let plan = json!({"stage":"apply","item":item,"command":name,"seconds":seconds,"reason":why,"delete":if delete{mid}else{0}});
        if matches!(kind, "warn" | "unwarn" | "warns") {
            self.sender_warning(&plan, false).await?;
        } else if kind == "ban" && seconds == 0 {
            self.sender_checks(&item, kind, true).await?;
            let mut body = format!(
                "🚷 <b>Заблокировать канал?</b>\n\n{}\n\n{NATIVE_WARNING}",
                label(&item)
            );
            if delete {
                body.push_str("\nБот также удалит исходное сообщение.");
            }
            crate::moderation::notice_details(&mut body, None, 0, &why);
            body.push_str("\n\nНа подтверждение есть две минуты.");
            self.sender_card(plan, &body, false).await?;
        } else {
            self.finish_sender(&plan, false).await?;
        }
        Ok(true)
    }
}

impl App {
    pub(crate) async fn sender_callback(&self, q: &Value, now: i64) -> Result<String> {
        let Some((token, op)) = text(&q["data"])
            .strip_prefix("sender:")
            .and_then(|v| v.split_once(':'))
        else {
            bail!("{STALE}")
        };
        ensure!(
            token.len() == 32 && token.bytes().all(|v| v.is_ascii_hexdigit()),
            "{STALE}"
        );
        let key = format!("sender-btn:{token}");
        let saved = self.store.get(&key, now)?;
        let m = &q["message"];
        let group = num(&saved["group"]);
        let actor = num(&q["from"]["id"]);
        ensure!(
            group < 0
                && actor > 0
                && m["from"]["id"] == self.bot["id"]
                && saved["dest"] == m["chat"]["id"]
                && saved["mid"] == m["message_id"]
                && ((saved["dest"] == group
                    && matches!(text(&m["chat"]["type"]), "supergroup" | "group"))
                    || (saved["dest"] == actor
                        && saved["actor"] == actor
                        && m["chat"]["type"] == "private")),
            "{STALE}"
        );
        let mut plan = saved.clone();
        match (text(&saved["stage"]), op) {
            ("apply", "cancel" | "apply") if saved["actor"] == actor => {
                if op == "cancel" {
                    ensure!(self.store.consume_preview(&key, &saved, now)?, "{STALE}");
                    self.edit(m,json!({"text":"Блокировка канала отменена.","reply_markup":{"inline_keyboard":[]}})).await?;
                    return Ok(String::new());
                }
                ensure!(
                    (matches!(text(&saved["command"]), "ban" | "delban") && saved["seconds"] == 0)
                        || (matches!(text(&saved["command"]), "warn" | "delwarn")
                            && saved["threshold"].is_object()),
                    "{STALE}"
                );
            }
            ("warning" | "warnings", _) => {}
            ("undo", "undo") => {
                let ticket = &saved["item"];
                let id = num(&ticket["id"]);
                ensure!(
                    qualified(ticket, group, id)
                        && self.store.get(&restriction_key(group, id), now)? == *ticket,
                    "{STALE}"
                );
                let cmd = match text(&ticket["action"]) {
                    "ban" => "unban",
                    "mute" => "unmute",
                    _ => bail!("{STALE}"),
                };
                plan = json!({"command":cmd,"item":{"id":id,"channel":true,"title":ticket["title"],
                    "username":ticket["username"],"previous":ticket["stamp"]}});
            }
            _ => bail!("{STALE}"),
        }
        let role = self.role(group, actor).await?;
        let cfg = self.config(group)?;
        let chat = json!({"id":group,"type":"supergroup"});
        let ctx = self.context(&chat, &q["from"], m, &cfg, &role, now);
        if matches!(text(&saved["stage"]), "warning" | "warnings") {
            ctx.warning_button(&key, &saved, op).await?;
        } else {
            ctx.require_authority(text(&plan["command"])).await?;
            ensure!(self.store.consume_preview(&key, &saved, now)?, "{STALE}");
            if saved["threshold"].is_object() {
                ctx.sender_warning(&plan, true).await?;
            } else {
                ctx.finish_sender(&plan, true).await?;
            }
        }
        Ok(String::new())
    }
}
