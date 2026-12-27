//! Warning numbers share the same expiry rules as personal warnings, but
//! Telegram sees the channel's real negative ID, never its fake sender user.
use super::*;
use std::fmt::Write as _;

const CHANGED: &str = "Список изменился. Запросите /warns заново.";

pub(super) fn keyboard(token: &str, stage: &str, has_warnings: bool) -> Value {
    let btn = |label: &str, op: &str| json!({"text":label,"callback_data":format!("sender:{token}:{op}")});
    if stage == "warning" {
        return json!([[btn("❌ Отмена", "revoke")]]);
    }
    if has_warnings {
        json!([
            [btn("-1", "less"), btn("+1", "more")],
            [btn("Сброс предупреждений", "reset")]
        ])
    } else {
        json!([[btn("+1", "more")]])
    }
}

impl App {
    pub(crate) fn sender_in_list(&self, group: i64, id: i64, now: i64) -> Result<Value> {
        let value = self.store.get(&identity(group, id), now)?;
        Ok(json!({"channel":true,"id":id,"title":compact(text(&value["item"]["title"]))}))
    }
}

impl Context<'_> {
    fn warning_totals(&self, id: i64) -> Result<Value> {
        self.store.expire_warnings(self.now)?;
        Ok(
            json!({"seq":self.store.warning_snapshot(self.group(),Some(id))?,
            "n":num(&self.store.member(self.group(),id)?["warns"])}),
        )
    }

    async fn sender_totals(&self, item: &Value, edit: bool) -> Result<()> {
        let id = num(&item["id"]);
        let totals = self.warning_totals(id)?;
        let limit = num(&self.config["warnLimit"]).max(1);
        let mut data = item.clone();
        data["name"] = json!("");
        data["previous"] = self
            .store
            .get(&restriction_key(self.group(), id), self.now)?["stamp"]
            .clone();
        let body = format!(
            "{}\n❗️ Предупреждения — <b>{}/{limit}</b>",
            label(item),
            totals["n"]
        );
        self.sender_card(
            json!({"stage":"warnings","item":data,"totals":totals}),
            &body,
            edit,
        )
        .await
    }

    pub(super) async fn warning_button(&self, key: &str, saved: &Value, op: &str) -> Result<()> {
        let item = &saved["item"];
        let id = num(&item["id"]);
        ensure!(
            id < 0 && id != self.group() && item["channel"] == true,
            "{STALE}"
        );
        self.require_authority(if op == "more" { "warn" } else { "unwarn" })
            .await?;
        let totals = self.warning_totals(id)?;
        match (text(&saved["stage"]), op) {
            ("warning", "revoke") => ensure!(num(&saved["seq"]) > 0, "{STALE}"),
            ("warnings", "more" | "less" | "reset") => {
                ensure!(saved["totals"] == totals, "{CHANGED}");
                ensure!(op == "more" || num(&totals["n"]) > 0, "{CHANGED}");
            }
            _ => bail!("{STALE}"),
        }
        ensure!(self.store.consume_preview(key, saved, self.now)?, "{STALE}");
        let seq = num(&totals["seq"]);
        let change = match op {
            "more" => {
                let mut next = json!({"command":"warn","item":item});
                next["item"]["previous"] = self
                    .store
                    .get(&restriction_key(self.group(), id), self.now)?["stamp"]
                    .clone();
                return self.sender_warning(&next, true).await;
            }
            "revoke" => {
                ensure!(
                    self.store
                        .cancel_warning(self.group(), id, num(&saved["seq"]))?,
                    "{CHANGED}"
                );
                "отменил предупреждение"
            }
            "less" => {
                ensure!(
                    self.store.cancel_warning(self.group(), id, seq)?,
                    "{CHANGED}"
                );
                "снял предупреждение"
            }
            "reset" => {
                ensure!(
                    self.store.clear_warnings(self.group(), Some(id), seq)? > 0,
                    "{CHANGED}"
                );
                "снял все предупреждения"
            }
            _ => bail!("{STALE}"),
        };
        self.event(
            Event::Manual,
            &format!("Модератор {} {change} у канала {id}", self.actor()),
        )
        .await;
        self.sender_totals(item, true).await
    }

    pub(super) async fn sender_warning(&self, plan: &Value, edit: bool) -> Result<()> {
        let item = &plan["item"];
        let id = num(&item["id"]);
        let group = self.group();
        let command = text(&plan["command"]);
        let automatic = plan["automatic"] == true;
        let silent = automatic && plan["silent"] == true;
        ensure!(
            id < 0 && id != group && item["channel"] == true,
            "{UNKNOWN}"
        );
        if !automatic {
            self.verify_channel_handle(item).await?;
        }
        if matches!(command, "warns" | "unwarn") {
            self.store.expire_warnings(self.now)?;
            if command == "unwarn" && self.store.remove_latest_warning(group, id)? {
                self.event(
                    Event::Manual,
                    &format!(
                        "Модератор {} снял предупреждение у канала {id}",
                        self.actor()
                    ),
                )
                .await;
            }
            return self.sender_totals(item, edit).await;
        }
        ensure!(
            matches!(command, "warn" | "delwarn") && !self.has_channel_role(id)?,
            "{PROTECTED}"
        );
        let totals = self.warning_totals(id)?;
        let limit = num(&self.config["warnLimit"]).max(1);
        let escalation = text(&self.config["warnAction"]);
        let duration = num(&self.config["warnDuration"]);
        let threshold =
            num(&totals["n"]) + 1 >= limit && matches!(escalation, "mute" | "kick" | "ban");
        let permanent = threshold && escalation == "ban" && duration == 0;
        if plan["threshold"].is_object() {
            ensure!(
                permanent
                    && !automatic
                    && plan["threshold"]["totals"] == totals
                    && plan["threshold"]["limit"] == limit
                    && item["previous"]
                        == self.store.get(&restriction_key(group, id), self.now)?["stamp"],
                "{CHANGED}"
            );
        } else if permanent && !automatic {
            self.sender_checks(item, "ban", true).await?;
            let mut decision = plan.clone();
            decision["stage"] = json!("apply");
            decision["threshold"] = json!({"totals":totals,"limit":limit});
            let mut body = format!(
                "❗️ <b>Последнее предупреждение</b>\n\n{}\n\nПосле этого предупреждения будет достигнут лимит {limit} и канал получит бессрочный бан.\n\n{NATIVE_WARNING}",
                label(item)
            );
            if command == "delwarn" {
                body.push_str("\nБот также удалит исходное сообщение.");
            }
            body.push_str("\n\nНа подтверждение есть две минуты.");
            return self.sender_card(decision, &body, edit).await;
        }
        let seconds = num(&plan["seconds"]);
        let until = if seconds > 0 { self.now + seconds } else { 0 };
        let why = text(&plan["reason"])
            .trim()
            .chars()
            .take(700)
            .collect::<String>();
        let actor = if automatic { id } else { self.actor() };
        let (seq, n) = self
            .store
            .add_warning(group, id, actor, self.now, until, &why)?;
        let mut body = format!(
            "{} получил предупреждение (<b>{n}/{limit}</b>).",
            label(item)
        );
        if until > 0 {
            let _ = write!(
                body,
                "\n• <b>До:</b> {}",
                timestamp(until, num(&self.config["timezone"]))
            );
        }
        if !why.is_empty() {
            let _ = write!(body, "\n• <b>Причина:</b> {}", escape(&why));
        }
        let mut applied = None;
        let mut incomplete = false;
        if threshold {
            let action = self
                .apply_sender(
                    item,
                    escalation,
                    duration,
                    &format!("Лимит предупреждений ({n}/{limit})"),
                    automatic,
                    None,
                )
                .await;
            match action {
                Ok(receipt) => {
                    self.store.reset_warnings(group, id, limit)?;
                    applied = Some(receipt);
                }
                Err(error) => {
                    incomplete = true;
                    eprintln!("Не удалось применить ограничение канала: {error}");
                    body.push_str("\n⚠️ Ограничение не применено. Предупреждения сохранены.");
                }
            }
        }
        let log = if automatic {
            Event::Automatic
        } else {
            Event::Manual
        };
        let source = if automatic {
            "Автомодерация".into()
        } else {
            format!("Модератор {actor}")
        };
        self.event(
            log,
            &format!("{source}\nПредупреждение каналу {id} · {n}/{limit}\n{why}"),
        )
        .await;
        if let Some(mid) = plan["delete"].as_i64().filter(|v| *v > 0)
            && self
                .api
                .call("deleteMessage", json!({"chat_id":group,"message_id":mid}))
                .await
                .is_err()
        {
            incomplete = true;
            body.push_str("\n⚠️ Удалить сообщение не удалось.");
        }
        if silent {
            return Ok(());
        }
        let mut data = if let Some(receipt) = applied {
            let _ = write!(
                body,
                "\n{}",
                super::actions::details(&receipt, num(&self.config["timezone"]))
            );
            json!({"stage":"undo","item":receipt})
        } else {
            json!({"stage":"warning","item":item,"seq":seq,"expires":until})
        };
        data["automatic"] = json!(automatic);
        data["incomplete"] = json!(incomplete);
        self.sender_card(data, &body, edit).await
    }
}
