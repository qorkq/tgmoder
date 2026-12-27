//! Public staff listings and the member's own private profile.
use super::{Context, Result, Value, display_name, flag, json, num, text};
use crate::moderation::escape;
use std::fmt::Write;

const ROLES: &[(&str, &str)] = &[
    ("owner", "👑 Владелец"),
    ("cofounder", "🔑 Сооснователи"),
    ("admin", "⚙️ Администраторы"),
    ("moderator", "🛡 Модераторы"),
    ("manager", "💼 Менеджеры"),
    ("muter", "🔇 Могут выдать мут"),
    ("cleaner", "🧹 Удаляют сообщения"),
    ("helper", "💬 Помощники"),
];

fn display(p: &Value) -> String {
    let full = format!("{} {}", text(&p["first_name"]), text(&p["last_name"]));
    let name = if full.trim().is_empty() {
        display_name(p)
    } else {
        full
    };
    let compact = name.split_whitespace().collect::<Vec<_>>().join(" ");
    escape(&compact.chars().take(128).collect::<String>())
}

fn staff(people: &[Value], hide: bool) -> Vec<String> {
    const TITLE: &str = "<b>Команда чата</b>";
    let mut out = Vec::new();
    let mut body = TITLE.to_string();
    let mut links = 0;
    for &(key, title) in ROLES {
        let mut members = people
            .iter()
            .filter(|p| {
                p["role"] == key
                    && (num(&p["id"]) > 0 || p["channel"] == true && num(&p["id"]) < 0)
                    && !flag(&p["anonymous"])
                    && !flag(&p["is_bot"])
            })
            .collect::<Vec<_>>();
        if members.is_empty() {
            continue;
        }
        members.sort_by_cached_key(|p| (display(p).to_lowercase(), num(&p["id"])));
        let head = format!("\n\n<b>{title}</b>");
        if hide {
            let _ = write!(body, "{head} · {}", members.len());
            continue;
        }
        for (index, person) in members.into_iter().enumerate() {
            let line = if person["channel"] == true {
                format!("\n• 📢 {}", display(person))
            } else {
                format!(
                    "\n• <a href=\"tg://user?id={}\">{}</a>",
                    num(&person["id"]),
                    display(person)
                )
            };
            if links == 65 || body.len() + head.len() + line.len() > 3900 {
                out.push(body);
                body = TITLE.to_owned();
                links = 0;
            }
            if index == 0 || links == 0 {
                body.push_str(&head);
            }
            body.push_str(&line);
            links += 1;
        }
    }
    if body == TITLE {
        body.push_str("\n\nСейчас нет участников, которых можно показать в этом списке.");
    }
    out.push(body);
    out
}

impl Context<'_> {
    pub(crate) async fn sent_privately(&self) -> Result<()> {
        if self.message["chat"]["id"] == self.user["id"] {
            return Ok(());
        }
        let handle = text(&self.bot["username"]);
        self.send(
            &format!("<i><a href=\"https://t.me/{handle}\">Открыть ответ в личном чате</a></i>"),
            json!({"parse_mode":"HTML","link_preview_options":{"is_disabled":true}}),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn ask_to_start(&self) -> Result<()> {
        let url = format!("https://t.me/{}?start=private", text(&self.bot["username"]));
        self.send("Не получилось написать вам лично. Откройте чат со мной, нажмите «Старт» и повторите команду в группе.",
            json!({"reply_markup":{"inline_keyboard":[[{"text":"Открыть бота","url":url}]]}})).await?;
        Ok(())
    }

    pub(super) async fn send_staff(&self, people: &[Value]) -> Result<()> {
        let private = self.config["accessStaff"] == "private";
        for part in staff(people, self.hide_identities()) {
            let mut payload =
                json!({"parse_mode":"HTML","link_preview_options":{"is_disabled":true}});
            if private {
                payload["text"] = json!(part);
                if self.api.send(self.actor(), payload).await.is_err() {
                    return self.ask_to_start().await;
                }
            } else {
                self.send(&part, payload).await?;
            }
        }
        if private {
            self.sent_privately().await?;
        }
        Ok(())
    }

    pub(super) async fn my_profile(&self) -> Result<()> {
        let uid = self.actor();
        let member = self.store.member(self.group(), uid)?;
        let mut body = format!("<b>Ваш профиль</b>\n{}", display(self.user));
        if let Some(username) = self.user["username"].as_str().filter(|v| !v.is_empty()) {
            let _ = write!(body, " · @{}", escape(username));
        }
        let _ = write!(
            body,
            "\nВаш ID  <code>{uid}</code>\n\n<b>{}</b>\nID чата  <code>{}</code>\n\nСообщения  <b>{}</b>\nПредупреждения  <b>{}/{}</b>",
            escape(text(&self.chat["title"])),
            self.group(),
            num(&member["count"]),
            num(&member["warns"]),
            self.config["warnLimit"]
        );
        if self.api.send(uid,json!({"text":body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true}})).await.is_err(){
            return self.ask_to_start().await;
        }
        self.sent_privately().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_staff_lists_split_on_complete_links_and_do_not_disclose_anonymous_admins() {
        let mut people = (1..=280)
            .map(|id| json!({"role":"moderator","id":id,"name":"Сотрудник & <чата> 😀".repeat(4)}))
            .collect::<Vec<_>>();
        people.push(json!({"role":"admin","id":8000,"anonymous":true,"name":"Невидимый"}));
        people.push(json!({"role":"owner","id":300,"first_name":"Первый"}));
        let list = staff(&people, false);
        assert!(list.len() > 1);
        assert!(list[0].contains("👑 Владелец</b>\n• <a href=\"tg://user?id=300\">Первый</a>"));
        let all = list.join("");
        assert_eq!(all.matches("tg://user").count(), 281);
        assert!(!all.contains("Невидимый") && !all.contains("<чата>"));
        for part in &list {
            assert!(part.encode_utf16().count() <= 4096);
            assert_eq!(part.matches("<a ").count(), part.matches("</a>").count());
        }
        let hidden = staff(&people, true).join("");
        assert!(hidden.contains("280"));
        assert!(!hidden.contains("tg://") && !hidden.contains("Первый"));
    }
}
