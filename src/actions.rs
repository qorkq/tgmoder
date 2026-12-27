//! Group commands and the private, paginated list of inactive members.
use crate::app::Context;
use anyhow::Result;
use chrono::DateTime;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

const DAY: i64 = 86_400;
const PAGE: usize = 6;
const MAX_DAYS: i64 = 36_500;

fn num(v: &Value) -> i64 {
    v.as_i64().unwrap_or_default()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn flag(v: &Value) -> bool {
    v == true || v == 1
}

pub(crate) fn label(role: &str) -> &'static str {
    match role {
        "owner" => "Владелец",
        "admin" => "Администратор",
        "cofounder" => "Сооснователь",
        "moderator" => "Модератор",
        "manager" => "Менеджер",
        "cleaner" => "Чистильщик",
        "muter" => "Мутер",
        "helper" => "Помощник",
        "free" => "Свободный",
        _ => "Участник",
    }
}

fn on_staff(role: &str) -> bool {
    !matches!(role, "" | "user" | "free")
}

fn display_name(person: &Value) -> String {
    let username = text(&person["username"]);
    if !username.is_empty() {
        return format!("@{username}");
    }
    let full = format!(
        "{} {}",
        text(&person["first_name"]),
        text(&person["last_name"])
    );
    let name = [text(&person["name"]), full.trim(), "Участник"]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("Участник");
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn message_url(chat: &Value, id: i64) -> Option<String> {
    let username = text(&chat["username"]);
    if !username.is_empty() {
        return Some(format!("https://t.me/{username}/{id}"));
    }
    if chat["type"] != "supergroup" {
        return None;
    }
    let chat_id = num(&chat["id"]).to_string();
    let bare_id = chat_id.strip_prefix("-100").filter(|s| !s.is_empty())?;
    Some(format!("https://t.me/c/{bare_id}/{id}"))
}

// Split long reports on line boundaries where possible. Count UTF-16 units so
// even the worst case (emoji-only names) fits inside a Telegram message.
fn chunks(mut content: &str) -> Vec<&str> {
    let mut result = Vec::new();
    while !content.is_empty() {
        let (mut length, mut line_end, mut end) = (0, 0, content.len());
        for (i, ch) in content.char_indices() {
            length += ch.len_utf16();
            if length > 4000 {
                end = if line_end > 0 { line_end } else { i };
                break;
            }
            if ch == '\n' {
                line_end = i + 1
            }
        }
        let (part, rest) = content.split_at(end);
        result.push(part);
        content = rest;
    }
    result
}

fn profile(person: &Value, role: &str, member: &Value, limit: i64, hide: bool) -> String {
    let mut output = if hide {
        "👤 Данные скрыты".to_owned()
    } else {
        format!("👤 {}\nID — {}", display_name(person), num(&person["id"]))
    };
    let _ = write!(output, "\nРоль — {}", label(role));
    if !hide {
        for (field, title) in [
            ("joined", "Дата вступления"),
            ("last", "Последняя активность"),
        ] {
            let time = num(&member[field]);
            if time > 0
                && let Some(date) = DateTime::from_timestamp(time, 0)
            {
                let _ = write!(output, "\n{title} — {}", date.format("%d.%m.%Y"));
            }
        }
    }
    let _ = write!(
        output,
        "\nСообщений — {}\nПредупреждений — {}/{limit}",
        num(&member["count"]),
        num(&member["warns"])
    );
    output
}

struct Target {
    id: i64,
    person: Value,
    member: Value,
    role: String,
    present: bool,
    status: String,
}

fn assignable(
    cmd: &str,
    role_arg: &str,
    actor: &str,
    target: &Target,
    actor_id: i64,
) -> std::result::Result<String, &'static str> {
    let old = target.role.as_str();
    if matches!(old, "owner" | "admin") || target.id == actor_id || flag(&target.person["is_bot"]) {
        return Err("Нельзя изменить роль себе, боту или администратору Telegram.");
    }
    let next = match cmd {
        "mod" => "moderator".into(),
        "free" => "free".into(),
        "unmod" | "unfree" => "user".into(),
        _ => role_arg.trim().to_ascii_lowercase(),
    };
    if !matches!(
        next.as_str(),
        "cofounder" | "moderator" | "manager" | "cleaner" | "muter" | "helper" | "free" | "user"
    ) {
        return Err(
            "Укажите роль после /role ID или в ответ на сообщение.\nДоступны cofounder, moderator, manager, cleaner, muter, helper, free, user.",
        );
    }
    if (old == "cofounder" || next == "cofounder") && actor != "owner" {
        return Err("Только владелец может назначать и снимать сооснователей.");
    }
    if (cmd == "unfree" && old != "free")
        || (cmd == "unmod" && old != "moderator")
        || (matches!(cmd, "mod" | "free") && on_staff(old) && old != next)
    {
        return Err("Команда не соответствует текущей роли. Для её смены используйте /role.");
    }
    if !target.present && next != "user" {
        return Err("Пользователь не состоит в группе.");
    }
    if old == next {
        return Err("У участника уже есть эта роль.");
    }
    Ok(next)
}

fn last_seen(member: &Value) -> i64 {
    num(&member["last"]).max(num(&member["joined"]))
}

fn inactive(member: &Value, now: i64, days: i64) -> bool {
    let seen = last_seen(member);
    flag(&member["active"])
        && !flag(&member["is_bot"])
        && matches!(text(&member["role"]), "" | "user")
        && seen > 0
        && seen <= now - days * DAY
}

fn inactive_data(data: &str, group: i64) -> Option<(i64, i64, &str)> {
    let mut parts = data.split(':');
    if parts.next()? != "inactive" || parts.next()?.parse::<i64>().ok()? != group || group >= 0 {
        return None;
    }
    let days = parts.next()?.parse().ok()?;
    let id = parts.next()?.parse().ok()?;
    let action = parts.next()?;
    if parts.next().is_some()
        || !(1..=MAX_DAYS).contains(&days)
        || !matches!(action, "kick" | "ban" | "page")
        || id < 0
        || (id == 0 && action != "page")
    {
        return None;
    }
    Some((days, id, action))
}

fn render_inactives(chat: &Value, members: &[Value], now: i64, days: i64, page: usize) -> Value {
    let pages = members.len().div_ceil(PAGE).max(1);
    let page = page.min(pages - 1);
    let start = page * PAGE;
    let prefix = format!("inactive:{}:{days}:", num(&chat["id"]));
    let mut output = format!(
        "💤 {}\nБез сообщений за {days} дн. — {}",
        text(&chat["title"]),
        members.len()
    );
    let mut rows = vec![];
    for (i, member) in members.iter().enumerate().skip(start).take(PAGE) {
        let n = i + 1;
        let id = num(&member["id"]);
        let _ = write!(
            output,
            "\n{n}. {} ({id}) — {} дн.",
            display_name(member),
            (now - last_seen(member)) / DAY
        );
        rows.push(json!([
            {"text":format!("{n} · Исключить"),"callback_data":format!("{prefix}{id}:kick")},
            {"text":format!("{n} · Забанить"),"callback_data":format!("{prefix}{id}:ban")}
        ]));
    }
    let mut nav = vec![];
    if page > 0 {
        nav.push(json!({"text":"← Назад","callback_data":format!("{prefix}{}:page", page - 1)}));
    }
    if page + 1 < pages {
        nav.push(json!({"text":"Далее →","callback_data":format!("{prefix}{}:page", page + 1)}));
    }
    if !nav.is_empty() {
        let _ = write!(output, "\nСтраница {} из {pages}", page + 1);
        rows.push(Value::Array(nav));
    }
    json!({"text":output,"reply_markup":{"inline_keyboard":rows}})
}

fn report(events: &[Value], now: i64, chart: bool) -> String {
    let history: Vec<_> = (0..30)
        .filter_map(|n| {
            let date = DateTime::from_timestamp(now - n * DAY, 0)?;
            let key = date.format("%Y-%m-%d").to_string();
            let event = events
                .iter()
                .find(|e| e["day"] == key)
                .unwrap_or(&Value::Null);
            Some((date, num(&event["joins"]), num(&event["leaves"])))
        })
        .collect();
    if chart {
        let peak = history
            .iter()
            .take(14)
            .map(|d| d.1)
            .max()
            .unwrap_or(0)
            .max(1) as u64;
        let mut output = "📊 Вступления за 14 дней · UTC\n<pre>".to_owned();
        for (date, joins, _) in history.iter().take(14).rev() {
            let len = (12 * (*joins).max(0) as u64).div_ceil(peak) as usize;
            let _ = writeln!(
                output,
                "{} {} {joins}",
                date.format("%d.%m"),
                "█".repeat(len)
            );
        }
        output.push_str("</pre>");
        return output;
    }
    let mut output = "📈 Динамика группы · UTC".to_owned();
    for (days, name) in [(1, "Сегодня"), (7, "За 7 дн."), (30, "За 30 дн.")] {
        let joins: i64 = history.iter().take(days).map(|d| d.1).sum();
        let leaves: i64 = history.iter().take(days).map(|d| d.2).sum();
        let _ = write!(
            output,
            "\n{name} — вошли {joins}, вышли {leaves}, прирост {:+}",
            joins - leaves
        );
    }
    output.push_str("\n\nУчтены события, которые получил бот.");
    output
}

impl Context<'_> {
    async fn action_reply(&self, message: &str) -> Result<()> {
        self.send(message, json!({})).await?;
        Ok(())
    }

    async fn operation_error(&self, name: &str, missing: bool) -> Result<()> {
        let body = if missing {
            format!(
                "<b>Пользователь не найден</b>\nКоманда /{name} должна использоваться с указанием пользователя username/id/упоминание или ответа на одно из его сообщений."
            )
        } else {
            format!(
                "<b><u>Операция ({name}) не выполнена</u></b>\nПричиной может быть то, что бот не является администратором группы или никогда не видел этого пользователя: перешлите одно из его сообщений в группу."
            )
        };
        let mut extra = json!({"parse_mode":"HTML"});
        if self.actor() > 0 && self.group() < 0 {
            extra["ephemeral_message_parameters"] = json!({"receiver_user_id":self.actor()});
            if self.send(&body, extra).await.is_ok() {
                return Ok(());
            }
            if self
                .api
                .send(self.actor(), json!({"text":body,"parse_mode":"HTML"}))
                .await
                .is_ok()
            {
                return Ok(());
            }
        }
        self.send(&body, json!({"parse_mode":"HTML"})).await?;
        Ok(())
    }

    fn hide_identities(&self) -> bool {
        flag(&self.config["hideUsers"]) && !matches!(self.role, "owner" | "admin" | "cofounder")
    }

    async fn private_report(&self, content: &str, markup: Option<&Value>) -> Result<()> {
        let pieces = chunks(content);
        for (i, part) in pieces.iter().enumerate() {
            let mut payload = json!({"chat_id":self.user["id"], "text":part});
            if i + 1 == pieces.len()
                && let Some(buttons) = markup
            {
                payload["reply_markup"] = buttons.clone();
            }
            if self.api.call("sendMessage", payload).await.is_err() {
                let url = format!("https://t.me/{}?start=private", text(&self.bot["username"]));
                self.send("Не удалось отправить отчёт. Откройте личный чат со мной, нажмите «Старт» и повторите команду.",
                    json!({"reply_markup":{"inline_keyboard":[[{"text":"Открыть бота", "url":url}]]}})).await?;
                return Ok(());
            }
        }
        if self.message["chat"]["id"] != self.user["id"] {
            self.action_reply("📩 Отправлено в личные сообщения.")
                .await?;
        }
        Ok(())
    }

    async fn action_target(&self, cmd: &Value) -> Result<Option<Target>> {
        let chat = num(&self.chat["id"]);
        let reply = &self.message["reply_to_message"];
        let name = text(&cmd["name"]);
        let target = text(&cmd["target"]);
        let mut handle = None;
        if name == "rdel" && (reply.is_null() || target.is_empty()) {
            self.action_reply("Ответьте на сообщение с реакцией командой /rdel и укажите автора реакции по ID или имени.").await?;
            return Ok(None);
        }
        let id = if !reply.is_null() && name != "rdel" {
            if !reply["sender_chat"].is_null() || reply["from"].is_null() {
                self.action_reply(
                    "Не удаётся определить автора этого сообщения. Укажите ID без ответа.",
                )
                .await?;
                return Ok(None);
            }
            num(&reply["from"]["id"])
        } else if matches!(
            name,
            "del" | "logdel" | "delwarn" | "delmute" | "delban" | "delkick"
        ) {
            self.action_reply("Ответьте на сообщение участника.")
                .await?;
            return Ok(None);
        } else if let Some(username) = target.strip_prefix('@') {
            handle = Some(username);
            num(&self
                .store
                .by_username(chat, &username.to_ascii_lowercase())?["id"])
        } else if matches!(name, "info" | "infopvt" | "warns") && text(&cmd["args"]).is_empty() {
            num(&self.user["id"])
        } else {
            target.parse().unwrap_or(0)
        };
        if id <= 0 {
            self.operation_error(name, target.is_empty()).await?;
            return Ok(None);
        }
        let Ok(live) = self
            .api
            .call("getChatMember", json!({"chat_id":chat, "user_id":id}))
            .await
        else {
            self.operation_error(name, false).await?;
            return Ok(None);
        };
        let person = &live["user"];
        if num(&person["id"]) != id
            || handle.is_some_and(|h| !text(&person["username"]).eq_ignore_ascii_case(h))
        {
            self.action_reply("Имя пользователя изменилось. Ответьте на сообщение или укажите ID.")
                .await?;
            return Ok(None);
        }
        let member = self.store.member(chat, id)?;
        let status = text(&live["status"]);
        let role = match status {
            "creator" => "owner",
            "administrator" => "admin",
            _ => member["role"].as_str().unwrap_or("user"),
        }
        .to_owned();
        let present = matches!(status, "member" | "creator" | "administrator")
            || (status == "restricted" && flag(&live["is_member"]));
        Ok(Some(Target {
            id,
            person: person.clone(),
            member,
            role,
            present,
            status: status.to_owned(),
        }))
    }

    async fn change_member_role(&self, cmd: &Value, target: &Target) -> Result<()> {
        if cmd["name"] == "free"
            && target.role == "free"
            && target.present
            && target.id != self.actor()
            && target.person["is_bot"] != true
        {
            return self.free_card(&target.person, self.group(), false).await;
        }
        let new_role = match assignable(
            text(&cmd["name"]),
            text(&cmd["reason"]),
            self.role,
            target,
            num(&self.user["id"]),
        ) {
            Ok(role) => role,
            Err(reason) => return self.action_reply(reason).await,
        };
        let group = num(&self.chat["id"]);
        if target.member.is_null() {
            self.store
                .observe(group, &target.person, self.now, "seen")?;
        }
        self.store.set_role(group, target.id, &new_role)?;
        let result = format!(
            "👤 {} ({}) — {}",
            display_name(&target.person),
            target.id,
            label(&new_role)
        );
        self.log(&format!(
            "{result}\nНазначил {} ({})",
            display_name(self.user),
            self.user["id"]
        ))
        .await;
        if new_role == "free" {
            return self.free_card(&target.person, group, false).await;
        }
        self.action_reply(&result).await
    }

    async fn moderate_member(&self, cmd: &Value, target: &Target) -> Result<()> {
        let id = target.id;
        let name = text(&cmd["name"]);
        if on_staff(&target.role) || id == num(&self.bot["id"]) || id == num(&self.user["id"]) {
            return self
                .action_reply("Это действие недоступно для себя, бота или команды группы.")
                .await;
        }
        if matches!(name, "rmute" | "runmute" | "rdel" | "rdelall") {
            return self.reaction_command(&target.person, cmd).await;
        }
        let chat = num(&self.chat["id"]);
        let msg = &self.message["reply_to_message"]["message_id"];
        let deletion = json!({"chat_id":chat, "message_id":msg});
        if matches!(name, "del" | "logdel") {
            if name == "logdel" {
                let log = &self.config["logChat"];
                if !destination(log) || num(log) == chat {
                    return self
                        .action_reply("Сначала настройте канал событий в /settings.")
                        .await;
                }
                let copy = json!({"chat_id":log, "from_chat_id":chat, "message_id":msg});
                if self.api.call("copyMessage", copy).await.is_err() {
                    return self.action_reply("Не удалось отправить копию в канал событий. Сообщение сохранено в группе.").await;
                }
            }
            self.api.call("deleteMessage", deletion).await?;
            self.log(&format!(
                "🗑 {} удалил сообщение {msg} от {} ({id})",
                display_name(self.user),
                display_name(&target.person)
            ))
            .await;
            return Ok(());
        }
        let action = name.strip_prefix("del").unwrap_or(name);
        let mut result = match self
            .punish(id, action, num(&cmd["seconds"]), text(&cmd["reason"]))
            .await
        {
            Ok(result) => result,
            Err(error)
                if error.to_string().contains("Telegram")
                    || error.to_string().contains("Нет доступа к чату") =>
            {
                return self.operation_error(name, false).await;
            }
            Err(error) => return Err(error),
        };
        if name != action && self.api.call("deleteMessage", deletion).await.is_err() {
            result.body.push_str("\n⚠️ Удалить сообщение не удалось.");
        }
        self.send_notice(result, false).await
    }

    async fn pinned_command(&self, name: &str, args: &str) -> Result<()> {
        let chat = num(&self.chat["id"]);
        if name == "pin" {
            let message_id =
                if let Some(id) = self.message["reply_to_message"]["message_id"].as_i64() {
                    id
                } else if !args.is_empty() {
                    num(&self.send(args, json!({})).await?["message_id"])
                } else {
                    return self
                        .action_reply("Ответьте на сообщение или напишите текст после /pin.")
                        .await;
                };
            self.api
                .call(
                    "pinChatMessage",
                    json!({"chat_id":chat, "message_id":message_id}),
                )
                .await?;
            return Ok(());
        }
        let info = self.api.call("getChat", json!({"chat_id":chat})).await?;
        let pinned = &info["pinned_message"];
        let Some(id) = pinned["message_id"].as_i64() else {
            return self
                .action_reply("В группе нет закреплённых сообщений.")
                .await;
        };
        let mut body = json!({"chat_id":chat, "message_id":id});
        match name {
            "pinned" => {
                let link =
                    message_url(self.chat, id).unwrap_or_else(|| "Закреплённое сообщение".into());
                self.send(
                    &format!("📌 {link}"),
                    json!({"reply_parameters":{"message_id":id}}),
                )
                .await?;
            }
            "editpin" => {
                if args.is_empty() {
                    return self
                        .action_reply("Напишите новый текст после /editpin.")
                        .await;
                }
                if pinned["from"]["id"] != self.bot["id"] {
                    return self
                        .action_reply("Я могу редактировать только свои сообщения.")
                        .await;
                }
                if pinned["text"].is_string() {
                    body["text"] = json!(args);
                    self.api.call("editMessageText", body).await?;
                } else {
                    body["caption"] = json!(args);
                    self.api.call("editMessageCaption", body).await?;
                }
            }
            "delpin" => {
                self.api.call("deleteMessage", body).await?;
            }
            _ => {
                self.api.call("unpinChatMessage", body.clone()).await?;
                if name == "repin" {
                    body["disable_notification"] = json!(false);
                    if self.api.call("pinChatMessage", body).await.is_err() {
                        self.send(
                            "Сообщение откреплено, но повторно закрепить его не удалось.",
                            json!({"reply_parameters":{"message_id":id}}),
                        )
                        .await?;
                    }
                }
            }
        }
        Ok(())
    }

    async fn live_admins(&self) -> Result<Vec<Value>> {
        let result = self
            .api
            .call("getChatAdministrators", json!({"chat_id":self.chat["id"]}))
            .await?;
        Ok(result.as_array().cloned().unwrap_or_default())
    }

    async fn roster_command(&self, name: &str, args: &str) -> Result<()> {
        let roles = args.eq_ignore_ascii_case("roles");
        if name == "list" && !args.is_empty() && !roles {
            return self
                .action_reply("Используйте /list или /list roles.")
                .await;
        }
        let admins = self.live_admins().await?;
        if name == "reload" {
            // Refresh names for @username lookups. Telegram itself remains the
            // authority for admin rights, so demotions take effect immediately.
            for entry in &admins {
                if entry["user"]["is_bot"] != true {
                    self.store
                        .remember_group(self.group(), num(&entry["user"]["id"]))?;
                }
                self.store
                    .observe(num(&self.chat["id"]), &entry["user"], self.now, "seen")?;
            }
            return self
                .action_reply(&format!(
                    "✅ Список администраторов обновлён. Права проверены у {}.",
                    admins.len()
                ))
                .await;
        }
        let mut people = self.store.list(num(&self.chat["id"]))?;
        merge_admins(&mut people, &admins);
        people.retain(|p| flag(&p["active"]) && !flag(&p["is_bot"]));
        if name == "staff" {
            people.retain(|p| on_staff(text(&p["role"])));
            let mut output = "👮 Команда группы".to_owned();
            if self.hide_identities() {
                let mut counts = BTreeMap::new();
                for person in &people {
                    *counts.entry(label(text(&person["role"]))).or_insert(0) += 1;
                }
                for (title, count) in counts {
                    let _ = write!(output, "\n{title} — {count}");
                }
            } else {
                for p in &people {
                    let _ = write!(
                        output,
                        "\n{} — {}",
                        label(text(&p["role"])),
                        display_name(p)
                    );
                }
            }
            if people.is_empty() {
                output.push_str("\nВ списке команды пока никого нет.")
            }
            if self.config["accessStaff"] == "private" {
                return self.private_report(&output, None).await;
            }
            for part in chunks(&output) {
                self.action_reply(part).await?;
            }
            return Ok(());
        }
        if roles {
            people.retain(|p| !matches!(text(&p["role"]), "" | "user"));
        }
        people.sort_by_key(|p| std::cmp::Reverse(num(&p["count"])));
        let title = if roles {
            "Особые роли"
        } else {
            "Участники и число сообщений"
        };
        let mut output = format!("👥 {}\n{title}\n", text(&self.chat["title"]));
        for (i, p) in people.iter().enumerate() {
            let field = if roles {
                label(text(&p["role"])).to_owned()
            } else {
                num(&p["count"]).to_string()
            };
            let _ = write!(
                output,
                "\n{}. {} ({}) — {field}",
                i + 1,
                display_name(p),
                p["id"]
            );
        }
        if people.is_empty() {
            output.push_str("\nСписок пока пуст.")
        }
        self.private_report(&output, None).await
    }

    async fn inactive_page(&self, days: i64, page: usize, edit: bool) -> Result<()> {
        let admins: HashSet<_> = self
            .live_admins()
            .await?
            .iter()
            .map(|a| num(&a["user"]["id"]))
            .collect();
        let mut members = self.store.list(num(&self.chat["id"]))?;
        members.retain(|m| {
            m["id"] != self.user["id"]
                && m["id"] != self.bot["id"]
                && !admins.contains(&num(&m["id"]))
                && inactive(m, self.now, days)
        });
        members.sort_by_key(|m| (last_seen(m), num(&m["id"])));
        let mut body = render_inactives(self.chat, &members, self.now, days, page);
        if edit {
            body["chat_id"] = self.user["id"].clone();
            body["message_id"] = self.message["message_id"].clone();
            self.api.call("editMessageText", body).await?;
            Ok(())
        } else {
            self.private_report(text(&body["text"]), Some(&body["reply_markup"]))
                .await
        }
    }

    pub async fn inactive_callback(&self, data: &str) -> Result<()> {
        let group = num(&self.chat["id"]);
        let Some((days, id, action)) = inactive_data(data, group) else {
            return self
                .action_reply("Кнопка устарела. Вызовите /inactives заново.")
                .await;
        };
        if self.message["chat"]["type"] != "private"
            || self.message["chat"]["id"] != self.user["id"]
            || !self.allowed("inactives")
        {
            return self
                .action_reply("Кнопка недоступна. Вызовите /inactives в группе заново.")
                .await;
        }
        if action == "page" {
            return self.inactive_page(days, id as usize, true).await;
        }
        let current = self.store.member(group, id)?;
        if !inactive(&current, self.now, days)
            || id == num(&self.user["id"])
            || id == num(&self.bot["id"])
        {
            return self
                .action_reply("Этот участник больше не входит в список неактивных.")
                .await;
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":group, "user_id":id}))
            .await?;
        if live["user"]["id"] != id
            || flag(&live["user"]["is_bot"])
            || !(live["status"] == "member"
                || (live["status"] == "restricted" && flag(&live["is_member"])))
        {
            return self
                .action_reply("Участник вышел из группы или защищён от исключения.")
                .await;
        }
        self.require_authority("inactives").await?;
        let result = self
            .punish(id, action, 0, &format!("Нет сообщений за {days} дн."))
            .await?;
        self.send_notice(result, false).await?;
        // Never repeat a moderation action if Telegram cannot refresh the old keyboard.
        let _ = self.inactive_page(days, 0, true).await;
        Ok(())
    }

    pub async fn command(&self, cmd: &Value) -> Result<bool> {
        let name = text(&cmd["name"]);
        let args = text(&cmd["args"]);
        let group = num(&self.chat["id"]);
        let reply = &self.message["reply_to_message"];
        let title = text(&self.chat["title"]);
        let limit = self.config["warnLimit"].as_i64().unwrap_or(3);
        if !matches!(
            name,
            "ban"
                | "kick"
                | "mute"
                | "unban"
                | "unmute"
                | "warn"
                | "unwarn"
                | "delwarn"
                | "delmute"
                | "delban"
                | "delkick"
                | "rmute"
                | "runmute"
                | "rdel"
                | "rdelall"
                | "role"
                | "mod"
                | "unmod"
                | "free"
                | "unfree"
                | "pin"
                | "editpin"
                | "delpin"
                | "repin"
                | "pinned"
                | "unpin"
                | "reload"
                | "info"
                | "infopvt"
                | "me"
                | "warns"
                | "del"
                | "logdel"
                | "staff"
                | "send"
                | "intervention"
                | "geturl"
                | "inactives"
                | "list"
                | "graphic"
                | "trend"
        ) {
            return Ok(false);
        }
        if !self.allowed(name) {
            self.action_reply("У вас нет прав на эту команду.").await?;
            return Ok(true);
        }
        self.require_authority(name).await?;
        match name {
            "pin" | "editpin" | "delpin" | "repin" | "pinned" | "unpin" => {
                self.pinned_command(name, args).await?
            }
            "reload" | "staff" | "list" => self.roster_command(name, args).await?,
            "me" => {
                let member = self.store.member(group, num(&self.user["id"]))?;
                let mine = profile(self.user, self.role, &member, limit, false);
                let rules = self.config["rules"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Не заданы.");
                let words = self.config["bannedWords"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                let words = if words.is_empty() { "Нет." } else { &words };
                self.private_report(
                    &format!(
                        "👥 {title}\n{mine}\n\n📜 Правила\n{rules}\n\n🚫 Запрещённые слова\n{words}"
                    ),
                    None,
                )
                .await?;
            }
            "send" if args.is_empty() => {
                self.action_reply("Напишите текст после /send. Можно использовать HTML.")
                    .await?
            }
            "send" => {
                let mut extra = json!({"parse_mode":"HTML"});
                if let Some(id) = reply["message_id"].as_i64() {
                    extra["reply_parameters"] = json!({"message_id":id});
                }
                self.send(args, extra).await?;
            }
            "intervention" => {
                let staff = &self.config["staffChat"];
                if !destination(staff) || num(staff) == group {
                    self.action_reply("Сначала подключите чат команды в /settings.")
                        .await?;
                    return Ok(true);
                }
                let id = reply["message_id"]
                    .as_i64()
                    .unwrap_or_else(|| num(&self.message["message_id"]));
                let mut body = format!(
                    "🆘 Нужна помощь в группе «{title}»\n{} ({})",
                    display_name(self.user),
                    self.user["id"]
                );
                if let Some(link) = message_url(self.chat, id) {
                    let _ = write!(body, "\n{link}");
                }
                if !args.is_empty() {
                    let _ = write!(body, "\n{args}");
                }
                for part in chunks(&body) {
                    self.api
                        .call("sendMessage", json!({"chat_id":staff,"text":part}))
                        .await?;
                }
                self.action_reply("✅ Запрос передан команде.").await?;
            }
            "geturl" => {
                let link = match reply["message_id"].as_i64() {
                    None => "Ответьте на сообщение, ссылку на которое хотите получить.".into(),
                    Some(id) => message_url(self.chat, id).unwrap_or_else(|| {
                        "Ссылки на сообщения доступны только в супергруппах.".into()
                    }),
                };
                self.action_reply(&link).await?;
            }
            "trend" | "graphic" => {
                let chart = name == "graphic";
                let body = report(&self.store.trend(group, self.now)?, self.now, chart);
                let extra = if chart {
                    json!({"parse_mode":"HTML"})
                } else {
                    json!({})
                };
                self.send(&body, extra).await?;
            }
            "inactives" => {
                let days = if args.is_empty() {
                    30
                } else {
                    args.parse().unwrap_or(0)
                };
                if (1..=MAX_DAYS).contains(&days) {
                    self.inactive_page(days, 0, false).await?;
                } else {
                    self.action_reply(
                        "Укажите целое число дней от 1 до 36500. Например, /inactives 30.",
                    )
                    .await?;
                }
            }
            _ if cmd["invalidDuration"] == true => {
                self.action_reply(
                    "Проверьте срок. Укажите от 30 секунд до 365 дней, например 15м или 2ч 30м.",
                )
                .await?;
            }
            _ => {
                let Some(target) = self.action_target(cmd).await? else {
                    return Ok(true);
                };
                match name {
                    "role" | "mod" | "unmod" | "free" | "unfree" => {
                        self.change_member_role(cmd, &target).await?
                    }
                    "warns" => {
                        self.warning_card(&target.person, self.hide_identities(), false)
                            .await?;
                    }
                    "info" | "infopvt" => {
                        if self.hide_identities() {
                            let info =
                                profile(&target.person, &target.role, &target.member, limit, true);
                            if name == "infopvt" {
                                self.private_report(&format!("👥 {title}\n{info}"), None)
                                    .await?;
                            } else {
                                self.action_reply(&info).await?;
                            }
                        } else {
                            let dest = if name == "infopvt" {
                                self.actor()
                            } else {
                                self.group()
                            };
                            if let Err(e) = self
                                .info_card(&target.person, &target.status, dest, false)
                                .await
                            {
                                if dest != self.actor() {
                                    return Err(e);
                                }
                                let url = format!(
                                    "https://t.me/{}?start=private",
                                    text(&self.bot["username"])
                                );
                                self.send("Откройте личный чат со мной и повторите команду.",json!({"reply_markup":{"inline_keyboard":[[{"text":"Открыть бота","url":url}]]}})).await?;
                            } else if dest == self.actor() {
                                self.action_reply("📩 Отправлено в личные сообщения.")
                                    .await?;
                            }
                        }
                    }
                    _ => self.moderate_member(cmd, &target).await?,
                }
            }
        }
        Ok(true)
    }
}

fn destination(value: &Value) -> bool {
    num(value) < 0
        || value
            .as_str()
            .is_some_and(|s| s.starts_with('@') || s.parse::<i64>().is_ok_and(|v| v < 0))
}

fn merge_admins(members: &mut Vec<Value>, admins: &[Value]) {
    for entry in admins {
        let user = &entry["user"];
        let id = num(&user["id"]);
        if id <= 0 {
            continue;
        }
        let index = members
            .iter()
            .position(|m| m["id"] == id)
            .unwrap_or_else(|| {
                members.push(json!({"id":id}));
                members.len() - 1
            });
        let member = &mut members[index];
        member["role"] = if entry["status"] == "creator" {
            json!("owner")
        } else {
            json!("admin")
        };
        member["active"] = json!(true);
        member["is_bot"] = user["is_bot"].clone();
        member["name"] = json!(display_name(user));
        member["username"] = user["username"].clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(role: &str) -> Target {
        Target {
            id: 7,
            person: json!({"id":7}),
            member: Value::Null,
            role: role.to_owned(),
            present: true,
            status: "member".to_string(),
        }
    }

    #[test]
    fn role_updates_cannot_replace_real_admins_or_grant_telegram_rights() {
        for name in ["owner", "admin", "constructor", "", "root"] {
            assert!(assignable("role", name, "owner", &target("user"), 8).is_err());
        }
        for old in ["admin", "owner"] {
            assert!(assignable("role", "user", "owner", &target(old), 8).is_err());
        }
        assert!(assignable("mod", "", "owner", &target("user"), 7).is_err());
        assert!(assignable("role", "cofounder", "admin", &target("user"), 8).is_err());
        assert!(assignable("role", "user", "admin", &target("cofounder"), 8).is_err());
        assert_eq!(
            assignable("role", "cofounder", "owner", &target("user"), 8),
            Ok("cofounder".into())
        );
        assert!(assignable("unfree", "", "admin", &target("moderator"), 8).is_err());
        assert_eq!(
            assignable("mod", "", "admin", &target("user"), 8),
            Ok("moderator".into())
        );
        assert_eq!(
            assignable("unmod", "", "admin", &target("moderator"), 8),
            Ok("user".into())
        );
        assert_eq!(
            assignable("free", "", "admin", &target("user"), 8),
            Ok("free".into())
        );
        assert_eq!(
            assignable("unfree", "", "admin", &target("free"), 8),
            Ok("user".into())
        );
    }

    #[test]
    fn utf16_limits_preserve_multibyte_names_and_unbroken_lines() {
        let message = format!("🔒 Профиль\n{}\n{}", "💬".repeat(2345), "Я".repeat(9999));
        let parts = chunks(&message);
        assert!(
            parts
                .iter()
                .all(|p| !p.is_empty() && p.encode_utf16().count() <= 4000)
        );
        assert_eq!(parts.concat(), message);
        assert_eq!(parts[0], "🔒 Профиль\n");
    }

    #[test]
    fn links_distinguish_public_private_and_basic_groups() {
        assert_eq!(
            message_url(&json!({"username":"group"}), 13).as_deref(),
            Some("https://t.me/group/13")
        );
        assert_eq!(
            message_url(&json!({"type":"supergroup","id":-10012345}), 13).as_deref(),
            Some("https://t.me/c/12345/13")
        );
        assert_eq!(message_url(&json!({"type":"group","id":-12345}), 13), None);
    }

    #[test]
    fn stale_activity_and_old_joins_are_not_ground_for_removal() {
        let now = 100 * DAY;
        let mut m = json!({"active":true,"joined":DAY,"role":"user","last":70*DAY});
        assert!(inactive(&m, now, 30));
        for key in ["last", "joined"] {
            let mut recent = m.clone();
            recent[key] = json!(now - 1);
            assert!(!inactive(&recent, now, 30));
        }
        for role in ["helper", "moderator", "free", "admin", "owner"] {
            m["role"] = json!(role);
            assert!(!inactive(&m, now, 30));
        }
        m["role"] = json!("user");
        m["active"] = json!(false);
        assert!(!inactive(&m, now, 30));
        assert!(!inactive(&Value::Null, now, 30));
    }

    #[test]
    fn private_actions_are_bound_to_the_group_and_sane_limits() {
        assert_eq!(
            inactive_data("inactive:-1001:30:52:kick", -1001),
            Some((30, 52, "kick"))
        );
        assert_eq!(
            inactive_data("inactive:-1001:30:0:page", -1001),
            Some((30, 0, "page"))
        );
        for data in [
            "inactive:-1002:30:52:kick",
            "inactive:-1001:0:1:ban",
            "inactive:-1001:30:0:ban",
            "inactive:-1001:99999:1:ban",
            "inactive:-1001:3:42:admin",
            "inactive:-1001:3:42:ban:yes",
        ] {
            assert_eq!(inactive_data(data, -1001), None, "{data}");
        }
    }

    #[test]
    fn private_pagination_is_bounded_and_all_callbacks_fit() {
        let chat = json!({"id":-1001234567890_i64, "title":"Группа"});
        let members: Vec<Value> = (0..15)
            .map(|i| json!({"id":123456789012345_i64 + i, "joined":1}))
            .collect();
        let data = render_inactives(&chat, &members, 2_000_000_000, 36500, usize::MAX);
        assert!(text(&data["text"]).contains("Страница 3 из 3"));
        assert!(text(&data["text"]).contains("123456789012359"));
        for row in data["reply_markup"]["inline_keyboard"].as_array().unwrap() {
            for button in row.as_array().unwrap() {
                let data = text(&button["callback_data"]);
                assert!(data.len() <= 64);
                assert!(inactive_data(data, -1001234567890).is_some());
            }
        }
    }

    #[test]
    fn roster_includes_unseen_admins_without_duplicate_entries() {
        let mut members = vec![json!({"id":2,"count":23,"active":false,"role":"free"})];
        let admins = vec![
            json!({"user":{"id":2,"username":"new"},"status":"creator"}),
            json!({"user":{"id":3,"first_name":"Админ"},"status":"administrator"}),
        ];
        merge_admins(&mut members, &admins);
        assert_eq!(members.len(), 2);
        assert_eq!(members[0]["role"], "owner");
        assert_eq!(members[0]["count"], 23);
        assert!(flag(&members[0]["active"]));
        assert_eq!(members[1]["role"], "admin");
    }

    #[test]
    fn profile_omits_personal_fields_and_keeps_warnings() {
        let user = json!({"id":12345,"username":"secret"});
        let report = profile(&user, "user", &json!({"warns":2, "joined":86400}), 3, true);
        for hidden in ["12345", "secret", "1970"] {
            assert!(!report.contains(hidden));
        }
        assert!(report.contains("2/3"));
    }

    #[test]
    fn stats_include_zero_days_and_the_right_time_windows() {
        let events = vec![
            json!({"day":"2026-12-27","joins":5,"leaves":1}),
            json!({"day":"2026-12-16","joins":2,"leaves":4}),
        ];
        let now = DateTime::parse_from_rfc3339("2026-12-27T01:00:00Z")
            .unwrap()
            .timestamp();
        let output = report(&events, now, false);
        assert!(output.contains("Сегодня — вошли 5, вышли 1, прирост +4"));
        assert!(output.contains("За 30 дн. — вошли 7, вышли 5, прирост +2"));
        let graph = report(&events, now, true);
        assert!(graph.contains("27.12 ████████████ 5"));
        assert!(graph.contains("26.12  0"));
    }
}
