//! Private lists use current group rights on every click. Rows only open a
//! card. The subsequent undo action is bound to the exact sanction receipt.
use crate::{
    app::{App, Context, admin, num, text},
    moderation::{Notice, escape, mention, name, restriction_key, timestamp},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::fmt::Write;

const STALE: &str = "Кнопка устарела. Запросите список заново.";

pub(crate) fn handles(command: &str) -> bool {
    matches!(
        command,
        "chatid" | "mutelist" | "banlist" | "ammoniti" | "top10" | "views" | "addviews"
    )
}

fn days(arg: &str) -> Option<i64> {
    Some(match arg.trim().to_lowercase().as_str() {
        "" | "all" | "все" | "0" => 0,
        "day" | "день" | "сегодня" | "1" => 1,
        "week" | "неделя" | "7" => 7,
        "month" | "месяц" | "30" => 30,
        _ => return None,
    })
}

fn btn(title: &str, group: i64, command: &str, op: &str) -> Value {
    json!({"text":title,"callback_data":format!("roster:{group}:{command}.{op}")})
}

fn page(body: String, rows: Vec<Vec<Value>>) -> Value {
    let mut result =
        json!({"text":body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true}});
    if !rows.is_empty() {
        result["reply_markup"] = json!({"inline_keyboard":rows});
    }
    result
}

fn short_html(value: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut size = 0;
    for c in value.chars() {
        size += c.len_utf16();
        if size > limit {
            out.push('…');
            break;
        }
        out.push(c);
    }
    escape(&out)
}

fn until(state: &Value, offset: i64) -> String {
    match num(&state["until"]) {
        0 => "без срока".into(),
        at => format!("до {}", timestamp(at, offset)),
    }
}

impl Context<'_> {
    fn private_details(&self) -> bool {
        self.config["hideUsers"] != true || admin(self.role)
    }

    fn restrictions(&self, command: &str, offset: i64) -> Result<Value> {
        let group = self.group();
        let (action, title) = if command == "mutelist" {
            ("mute", "🔇 Ограничения")
        } else {
            ("ban", "🚷 Блокировки")
        };
        let entries = self.store.sanctions(group, action, self.now, offset)?;
        let mut body = format!(
            "<b>{title}</b> · {}\n\nНазначены ботом в этой группе.",
            escape(text(&self.chat["title"]))
        );
        let mut rows = Vec::new();
        if entries.is_empty() {
            body.push_str("\nДействующих записей на этой странице нет.");
        }
        for (i, entry) in entries.iter().take(7).enumerate() {
            let id = num(&entry["id"]);
            let index = i as i64 + 1 + offset;
            let mut person = self.store.member(group, id)?;
            if person.is_null() {
                person = json!({"id":id});
            }
            let is_channel = entry["channel"] == true && id < 0;
            let label = if self.private_details() && is_channel {
                crate::sender_chats::label(entry)
            } else if self.private_details() {
                mention(&person)
            } else {
                "Участник".to_string()
            };
            let _ = write!(
                body,
                "\n\n{index}. {label} · {}",
                until(entry, num(&self.config["timezone"]))
            );
            if self.private_details() {
                let reason = text(&entry["reason"])
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !reason.is_empty() {
                    let _ = write!(
                        body,
                        "\n{}",
                        escape(&reason.chars().take(96).collect::<String>())
                    );
                }
                rows.push(vec![btn(
                    &format!(
                        "{index}. {}",
                        if is_channel {
                            format!("📢 {}", text(&entry["title"]))
                        } else {
                            name(&person)
                        }
                        .chars()
                        .take(42)
                        .collect::<String>()
                    ),
                    group,
                    command,
                    &format!("show.{id}"),
                )]);
            }
        }
        let mut nav = Vec::new();
        if offset > 0 {
            nav.push(btn(
                "⬅️",
                group,
                command,
                &format!("page.{}", (offset - 7).max(0)),
            ));
        }
        if entries.len() > 7 {
            nav.push(btn("➡️", group, command, &format!("page.{}", offset + 7)));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        Ok(page(body, rows))
    }

    fn activity_page(&self, command: &str, period: i64, offset: i64) -> Result<Value> {
        let entries = self.store.ranking(
            self.group(),
            self.now,
            period,
            offset,
            command == "addviews",
        )?;
        Ok(self.activity_text(command, period, offset, &entries))
    }

    fn activity_text(&self, command: &str, period: i64, offset: i64, entries: &[Value]) -> Value {
        let group = self.group();
        let by_invites = command == "addviews";
        let total = entries.first().map_or(0, |m| num(&m["total"]));
        let window = match period {
            1 => "сегодня, UTC",
            7 => "за 7 дней, UTC",
            30 => "за 30 дней, UTC",
            _ => "за всё время",
        };
        let title = match command {
            "top10" => "🏆 10 самых активных",
            "addviews" => "👥 Активные участники и приглашения",
            _ => "📊 Активные участники",
        };
        let mut body = format!(
            "<b>{title}</b> · {}\n{window}",
            short_html(
                text(&self.chat["title"]),
                if command == "top10" { 96 } else { 256 }
            )
        );
        if by_invites {
            body.push_str("\nПриглашения указаны за всё время.");
        }
        body.push('\n');
        if entries.is_empty() {
            body.push_str("\nЗа этот период сообщений нет.");
        }
        for (i, m) in entries.iter().enumerate() {
            let pos = offset + i as i64 + 1;
            let title = short_html(&name(m), if command == "top10" { 44 } else { 64 });
            let _ = write!(
                body,
                "\n{pos}. <a href=\"tg://user?id={}\">{title}</a> · 💬 {}",
                m["id"], m["count"]
            );
            if by_invites {
                let _ = write!(body, " · 👥 {}", m["invited"]);
            }
        }
        let mut rows = Vec::new();
        if command != "top10" {
            let nav = |label: &str, d: i64, start: i64| {
                btn(label, group, command, &format!("{d}.{start}"))
            };
            let mut arrows = Vec::new();
            if offset > 0 {
                arrows.push(nav("⬅️", period, (offset - 10).max(0)));
            }
            if offset + 10 < total {
                arrows.push(nav("➡️", period, offset + 10));
            }
            if !arrows.is_empty() {
                rows.push(arrows);
            }
            rows.push(
                [
                    (1, "День"),
                    (7, "7 дней"),
                    (30, "30 дней"),
                    (0, "Всё время"),
                ]
                .into_iter()
                .filter(|(d, _)| *d != period || offset > 0)
                .map(|(d, l)| nav(l, d, 0))
                .collect(),
            );
            let (other, label) = if by_invites {
                ("views", "💬 По сообщениям")
            } else {
                ("addviews", "👥 По приглашениям")
            };
            rows.push(vec![btn(label, group, other, &format!("{period}.0"))]);
        }
        page(body, rows)
    }

    async fn top_ten(&self, period: i64) -> Result<()> {
        let entries = self
            .store
            .ranking(self.group(), self.now, period, 0, false)?;
        let mut p = self.activity_text("top10", period, 0, &entries);
        let private = self.config["hideUsers"] == true;
        let now = self.now;
        let en = self.config["lang"] == "en";
        let target = if private { self.actor() } else { self.group() };
        if private {
            p["protect_content"] = json!(true);
        }
        if !entries.is_empty()
            && let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || {
                crate::membership_chart::draw_ranking(&entries, period, now, en)
            })
            .await
        {
            let mut photo = p.clone();
            photo["chat_id"] = json!(target);
            if !private && self.message["is_topic_message"] == true {
                photo["message_thread_id"] = self.message["message_thread_id"].clone();
            }
            match self.api.photo(photo, bytes).await {
                Ok(_) => {
                    if private {
                        self.sent_privately().await?;
                    }
                    return Ok(());
                }
                Err(e)
                    if crate::api::rejected(&e, "sendPhoto", 400)
                        || crate::api::rejected(&e, "sendPhoto", 403) => {}
                Err(e) => return Err(e),
            }
        }
        if private {
            self.private_roster(p).await
        } else {
            self.send(
                text(&p["text"]),
                json!({"parse_mode":"HTML","link_preview_options":{"is_disabled":true}}),
            )
            .await?;
            Ok(())
        }
    }

    async fn private_roster(&self, payload: Value) -> Result<()> {
        if self.api.send(self.actor(), payload).await.is_ok() {
            self.send("📩 Отправлено в личные сообщения.", json!({}))
                .await?;
        } else {
            let url = format!("https://t.me/{}?start=private", text(&self.bot["username"]));
            self.send(
                "Откройте личный чат со мной, нажмите «Старт» и повторите команду.",
                json!({"reply_markup":{"inline_keyboard":[[{"text":"Открыть бота","url":url}]]}}),
            )
            .await?;
        }
        Ok(())
    }

    async fn restriction_card(&self, cmd: &str, id: i64) -> Result<()> {
        ensure!(self.private_details() && id != 0, "{STALE}");
        let group = self.group();
        let key = restriction_key(group, id);
        let receipt = self.store.get(&key, self.now)?;
        let (action, title) = if cmd == "mutelist" {
            ("mute", "🔇 Ограничение")
        } else {
            ("ban", "🚷 Блокировка")
        };
        ensure!(
            receipt["action"] == action
                && receipt["group"] == group
                && receipt["id"] == id
                && (receipt["until"] == 0 || num(&receipt["until"]) > self.now),
            "{STALE}"
        );
        if id < 0 {
            ensure!(receipt["channel"] == true, "{STALE}");
            return self.sender_receipt(&receipt, false, "").await;
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        ensure!(
            live["user"]["id"] == id && self.store.get(&key, self.now)? == receipt,
            "{STALE}"
        );
        if !crate::mute::matches_live(&live, &receipt) {
            self.store.remove(&key)?;
            bail!("Участник уже освобождён или его права изменились. Обновите список.");
        }
        let offset = num(&self.config["timezone"]);
        let mut body = format!(
            "<b>{title}</b> · {}\n\n{}\n{}",
            escape(text(&self.chat["title"])),
            mention(&live["user"]),
            until(&receipt, offset)
        );
        if let Some(at) = receipt["issued"].as_i64() {
            let _ = write!(body, "\n<b>Назначено:</b> {}", timestamp(at, offset));
        }
        if let Some(uid) = receipt["moderator"].as_i64() {
            if uid == id {
                body.push_str("\nАвтомодерация");
            } else if uid > 0 {
                let _ = write!(body, "\n<b>Модератор:</b> <code>{uid}</code>");
            }
        }
        let reason = text(&receipt["reason"]);
        if !reason.is_empty() {
            let _ = write!(body, "\n<b>Причина:</b> {}", escape(reason));
        }
        self.send_notice(
            Notice {
                body,
                incomplete: false,
                target: id,
                state: receipt,
            },
            false,
        )
        .await
    }
}

impl App {
    pub(crate) async fn roster_command(&self, ctx: &Context<'_>, cmd: &Value) -> Result<()> {
        let command = text(&cmd["name"]);
        let group = ctx.group();
        if !ctx.allowed(command) {
            ctx.send("У вас нет прав на эту команду.", json!({}))
                .await?;
            return Ok(());
        }
        if matches!(command, "views" | "addviews") && text(&cmd["args"]).trim().is_empty() {
            return ctx.request_counter().await;
        }
        if command == "chatid" {
            let mut body = format!("ID этой группы: <code>{group}</code>");
            if ctx.message["is_topic_message"] == true
                && let Some(id) = ctx.message["message_thread_id"].as_i64()
            {
                let _ = write!(body, "\n<b>ID темы:</b> <code>{id}</code>");
            }
            ctx.send(&body, json!({"parse_mode":"HTML"})).await?;
            return Ok(());
        }
        let payload = match command {
            "mutelist" | "banlist" => ctx.restrictions(command, 0)?,
            "ammoniti" => {
                let chat = self.panel_chat(group, ctx.actor()).await?;
                let current = self.config(group)?;
                if current["hideUsers"] != true {
                    let mut page =
                        self.warning_page(group, &current, "warning_public.0", ctx.now)?;
                    if ctx.message["is_topic_message"] == true {
                        page["message_thread_id"] = ctx.message["message_thread_id"].clone();
                    }
                    self.api.send(group, page).await?;
                    return Ok(());
                }
                let mut p = self.warning_page(group, &current, "warning_list", ctx.now)?;
                p["protect_content"] = json!(true);
                p["text"] = json!(format!(
                    "👥 {}\n\n{}",
                    escape(text(&chat["title"])),
                    text(&p["text"])
                ));
                p
            }
            "top10" | "views" | "addviews" => {
                let Some(period) = days(text(&cmd["args"])) else {
                    ctx.send(
                        "Укажите 1, 7 или 30 дней. Без числа бот покажет статистику за всё время.",
                        json!({}),
                    )
                    .await?;
                    return Ok(());
                };
                if command == "top10" {
                    return ctx.top_ten(period).await;
                }
                ctx.activity_page(command, period, 0)?
            }
            _ => bail!("{STALE}"),
        };
        ctx.private_roster(payload).await
    }

    pub(crate) async fn roster_callback(
        &self,
        q: &Value,
        group: i64,
        key: &str,
        now: i64,
    ) -> Result<String> {
        let actor = num(&q["from"]["id"]);
        let m = &q["message"];
        ensure!(
            group < 0 && m["chat"]["id"] == actor && m["chat"]["type"] == "private",
            "{STALE}"
        );
        let mut parts = key.split('.');
        let (command, op, arg) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        ensure!(
            parts.next().is_none()
                && matches!(
                    command,
                    "mutelist" | "banlist" | "views" | "addviews" | "listroles"
                ),
            "{STALE}"
        );
        let n = arg
            .parse::<i64>()
            .ok()
            .filter(|v| *v >= 0 || (op == "show" && matches!(command, "banlist" | "mutelist")))
            .ok_or_else(|| anyhow::anyhow!(STALE))?;
        let role = self.role(group, actor).await?;
        let config = self.config(group)?;
        let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
        ensure!(chat["id"] == group, "{STALE}");
        let ctx = self.context(&chat, &q["from"], m, &config, &role, now);
        ensure!(
            ctx.allowed(command),
            "Нельзя открыть этот список с вашей ролью."
        );
        let payload = match (command, op) {
            ("listroles", "page") if n <= 10_000_000 => ctx.assigned_page(n)?,
            ("mutelist" | "banlist", "show") => {
                ctx.restriction_card(command, n).await?;
                return Ok(String::new());
            }
            ("mutelist" | "banlist", "page") if n <= 10_000_000 => ctx.restrictions(command, n)?,
            ("views" | "addviews", _) if n <= 10_000_000 => {
                ctx.activity_page(command, days(op).ok_or_else(|| anyhow::anyhow!(STALE))?, n)?
            }
            _ => bail!("{STALE}"),
        };
        self.edit(m, payload).await?;
        Ok(String::new())
    }

    // Reconcile changes made in Telegram itself. Delivery may lag behind a more
    // recent sanction, so an out-of-order update alone cannot delete a receipt.
    pub(crate) async fn reconcile_restriction(
        &self,
        group: i64,
        id: i64,
        new: &Value,
        now: i64,
    ) -> Result<()> {
        let key = restriction_key(group, id);
        let ticket = self.store.get(&key, now)?;
        if ticket.is_null()
            || crate::mute::matches_live(new, &ticket)
            || (num(&ticket["until"]) > 0 && num(&ticket["until"]) <= now)
        {
            return Ok(());
        }
        if let Ok(live) = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await
            && live["user"]["id"] == id
            && !crate::mute::matches_live(&live, &ticket)
            && self.store.get(&key, now)? == ticket
        {
            self.store.remove(&key)?;
        }
        Ok(())
    }
}
