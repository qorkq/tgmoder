//! Member profile, local roles and quick sanctions share the bound card
//! mechanism with /warns. Edits always operate on a freshly resolved member.
use super::{Card, STALE};
use crate::{
    actions::label,
    app::{Context, admin, num, present, text},
    moderation::{escape, mention, timestamp},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::fmt::Write;

const ROLES: &[(&str, &str)] = &[
    ("moderator", "👷🏻 Модератор"),
    ("muter", "🙊 Ограничитель"),
    ("cleaner", "🛃 Очиститель"),
    ("helper", "⛑ Помощник"),
    ("free", "🔓 Свободный"),
];

impl Context<'_> {
    pub async fn info_card(&self, user: &Value, status: &str, dest: i64, edit: bool) -> Result<()> {
        let id = num(&user["id"]);
        let member = self.store.member(self.group(), id)?;
        let roles = self.store.roles(self.group(), id)?;
        let role = match status {
            "creator" => "Владелец".to_owned(),
            "administrator" => "Администратор".to_owned(),
            "restricted" => "Ограничен(а)".to_owned(),
            "kicked" => "Заблокирован(а)".to_owned(),
            "left" => "Вышел(ла)".to_owned(),
            _ if !roles.is_empty() => roles
                .iter()
                .map(|r| label(r))
                .collect::<Vec<_>>()
                .join(", "),
            _ => "Участник".to_owned(),
        };
        let fullname = format!("{} {}", text(&user["first_name"]), text(&user["last_name"]));
        let mut body = if dest > 0 {
            format!("👥 <b>{}</b>\n\n", escape(text(&self.chat["title"])))
        } else {
            String::new()
        };
        let _ = write!(
            body,
            "🆔 <b>ID:</b> <code>{id}</code> #id{id}\n👱 <b>Имя:</b> <a href=\"tg://user?id={id}\">{}</a>",
            escape(fullname.trim())
        );
        if let Some(username) = user["username"].as_str().filter(|s| !s.is_empty()) {
            let _ = write!(body, "\n🌐 <b>Имя пользователя:</b> @{}", escape(username));
        }
        let _ = write!(
            body,
            "\n👀 <b>Состояние:</b> {role}\n❕ <b>Предупреждения:</b> {}/{}",
            num(&member["warns"]),
            self.config["warnLimit"]
        );
        let custom = self.named_labels(id)?;
        if !custom.is_empty() {
            let _ = write!(
                body,
                "\n🧰 <b>Свои роли:</b> {}",
                escape(&custom.join(", "))
            );
        }
        if let Some(joined) = member["joined"].as_i64().filter(|t| *t > 0) {
            let _ = write!(
                body,
                "\n⤵️ <b>Вступил(а):</b> {}",
                timestamp(joined, num(&self.config["timezone"]))
            );
        }
        let deadlines = self.store.role_deadlines(self.group(), id)?;
        self.append_role_terms(&mut body, &deadlines);
        let mut card = Card::new(id, body, json!({"action":"info"}));
        if id != num(&self.bot["id"])
            && id != self.actor()
            && !matches!(status, "administrator" | "creator")
        {
            card.row(&[("❕ Предупреждения", "warnings"), ("➰ Роли", "roles")]);
            if matches!(text(&member["role"]), "" | "user" | "free")
                && matches!(status, "member" | "restricted")
            {
                card.row(&[("🔇 Ограничить", "askmute"), ("🚷 Заблокировать", "askban")]);
                let link = card.permission_link(self.bot);
                card.rows.push(vec![link]);
            }
        }
        card.publish(self, edit, dest, false).await
    }

    fn append_role_terms(&self, body: &mut String, deadlines: &Value) {
        for (role, until) in deadlines.as_object().into_iter().flatten() {
            let _ = write!(
                body,
                "\n🕒 {} до {}",
                label(role),
                timestamp(num(until), num(&self.config["timezone"]))
            );
        }
    }

    async fn roles_card(&self, user: &Value, dest: i64) -> Result<()> {
        let id = num(&user["id"]);
        let active = self.store.roles(self.group(), id)?;
        let mut body = format!(
            "<b>➰ Роли</b>\n\n👤 {}\n👥 {}\n\n👷🏻 <b>Модератор</b> ограничивает, исключает и блокирует участников, выдаёт предупреждения.\n🙊 <b>Ограничитель</b> выдаёт и снимает мут.\n🛃 <b>Очиститель</b> удаляет сообщения.\n⛑ <b>Помощник</b> входит в команду группы.\n🔓 <b>Свободный</b> может пропускать выбранные проверки.",
            mention(user),
            escape(text(&self.chat["title"]))
        );
        let deadlines = self.store.role_deadlines(self.group(), id)?;
        self.append_role_terms(&mut body, &deadlines);
        let mut card = Card::new(
            id,
            body,
            json!({"action":"roles","roles":active,"deadlines":deadlines}),
        );
        for (role, title) in ROLES {
            let flag = if active.iter().any(|r| r == role) {
                "✅"
            } else {
                "❌"
            };
            let op = format!("role.{role}");
            card.row(&[(title, &op), (flag, &op)]);
        }
        let extras = crate::named_roles::names(self.config);
        if self.founder() && !extras.is_empty() && !active.iter().any(|r| r == "cofounder") {
            let granted = self.store.named_grants(self.group(), id, self.now)?;
            card.state["operation"]["named"] = granted.clone();
            card.state["operation"]["definitions"] =
                json!(crate::named_roles::snapshot(self.config));
            for (key, name) in extras {
                let mark = if granted[key].is_number() {
                    "✅"
                } else {
                    "❌"
                };
                card.row(&[(&format!("{mark} {name}"), &format!("nr.{key}"))]);
            }
        }
        if active == ["free"] && self.allowed("free") {
            card.row(&[("⚙️ Настроить исключения", "free")]);
        }
        card.row(&[("🔙 Назад", "info")]);
        card.publish(self, true, dest, false).await
    }

    async fn choose_duration(&self, who: &Value, action: &str, dest: i64) -> Result<()> {
        let title = if action == "mute" {
            "🔇 Ограничить"
        } else {
            "🚷 Заблокировать"
        };
        let mut card = Card::new(
            num(&who["id"]),
            format!(
                "<b>{title}</b>\n\n👤 {}\n\nВыберите срок наказания.",
                mention(who)
            ),
            json!({"action":action}),
        );
        for pair in [
            [("1 мин", 60), ("5 мин", 300)],
            [("15 мин", 900), ("30 мин", 1800)],
            [("1 час", 3600), ("1 день", 86400)],
            [("7 дней", 604800), ("30 дней", 2592000)],
        ] {
            card.row(&[
                (pair[0].0, &format!("apply.{}", pair[0].1)),
                (pair[1].0, &format!("apply.{}", pair[1].1)),
            ]);
        }
        card.row(&[("Без срока", "apply.0")]);
        card.row(&[("🔙 Назад", "info")]);
        card.publish(self, true, dest, false).await
    }

    pub(super) async fn profile_action(
        &self,
        op: &str,
        state: &Value,
        member: &Value,
    ) -> Result<()> {
        let id = num(&state["target"]);
        let dest = num(&state["dest"]);
        let user = &member["user"];
        let local = self.store.member(self.group(), id)?;
        let action = text(&state["operation"]["action"]);
        ensure!(
            id != self.actor() && id != num(&self.bot["id"]) && user["id"] == id,
            "{STALE}"
        );
        ensure!(
            !matches!(text(&member["status"]), "creator" | "administrator"),
            "Нельзя изменить права администратора."
        );
        match op {
            "info" if self.allowed("info") => {
                self.info_card(user, text(&member["status"]), dest, true)
                    .await?
            }
            "warnings" if self.allowed("warns") => {
                self.warning_card(
                    user,
                    self.config["hideUsers"] == true && !admin(self.role),
                    true,
                )
                .await?
            }
            "roles" if self.allowed("info") => self.roles_card(user, dest).await?,
            _ if op == "free" || op.starts_with("free.") => {
                self.change_exemption(op, state, member).await?
            }
            _ if op.starts_with("nr.") => {
                let key = &op[3..];
                let grants = self.store.named_grants(self.group(), id, self.now)?;
                ensure!(
                    self.founder()
                        && self.allowed("role")
                        && present(member)
                        && user["is_bot"] != true
                        && local["role"] != "cofounder"
                        && state["operation"]["action"] == "roles"
                        && state["operation"]["named"] == grants
                        && state["operation"]["definitions"]
                            == crate::named_roles::snapshot(self.config)
                        && crate::named_roles::names(self.config)
                            .iter()
                            .any(|(k, _)| *k == key),
                    "{STALE}"
                );
                self.assign_named(user, key, grants[key].is_null().then_some(0))
                    .await?;
                self.roles_card(user, dest).await?;
            }
            _ if op.starts_with("role.") => {
                ensure!(
                    self.allowed("role")
                        && admin(self.role)
                        && present(member)
                        && user["is_bot"] != true
                        && !matches!(text(&local["role"]), "cofounder" | "manager"),
                    "Нельзя изменить роль этого участника."
                );
                let role = op.strip_prefix("role.").unwrap_or_default();
                ensure!(ROLES.iter().any(|(name, _)| *name == role), "{STALE}");
                let mut roles = self.store.roles(self.group(), id)?;
                ensure!(
                    state["operation"]["roles"] == json!(roles)
                        && state["operation"]["deadlines"]
                            == self.store.role_deadlines(self.group(), id)?,
                    "Кнопка устарела. Роли уже изменились."
                );
                if roles.iter().any(|r| r == role) {
                    roles.retain(|r| r != role);
                } else {
                    roles.push(role.to_string());
                }
                if local.is_null() {
                    self.store.observe(self.group(), user, self.now, "seen")?;
                }
                self.store.set_roles(self.group(), id, &roles)?;
                let names = roles
                    .iter()
                    .map(|r| label(r))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.event(
                    crate::audit::Event::Permissions,
                    &format!(
                        "Модератор {} изменил роли участника {id} · {}",
                        self.actor(),
                        if names.is_empty() {
                            "Участник"
                        } else {
                            &names
                        }
                    ),
                )
                .await;
                self.roles_card(user, dest).await?;
            }
            "askmute" | "askban" => {
                let kind = &op[3..];
                ensure!(
                    self.allowed(kind)
                        && present(member)
                        && matches!(text(&local["role"]), "" | "user" | "free"),
                    "Нельзя применить наказание к этому участнику."
                );
                self.choose_duration(user, kind, dest).await?;
            }
            _ if op.starts_with("apply.") => {
                ensure!(
                    matches!(action, "mute" | "ban") && self.allowed(action) && present(member),
                    "Нельзя применить это наказание."
                );
                self.require_authority(action).await?;
                let seconds = op[6..].parse::<i64>()?;
                let answer = self.punish(id, action, seconds, "").await?;
                self.notice_card(answer)?
                    .publish(self, true, dest, false)
                    .await?;
            }
            _ => bail!("Нельзя выполнить это действие с вашей ролью."),
        }
        Ok(())
    }
}
