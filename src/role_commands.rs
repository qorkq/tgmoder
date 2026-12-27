//! Commands that add or remove a single local role leave other grants intact.
//! /role ID <built-in> replaces the standard roles. /role ID user clears all.
use super::{Context, Result, Target, display_name, flag, label, num, text};
use crate::moderation::{escape, mention, timestamp};
use serde_json::{Value, json};
use tgmoderator::commands;

struct Edit<'a> {
    desired: Vec<String>,
    role: String,
    revoke: bool,
    seconds: i64,
    note: &'a str,
    inspect: bool,
}

const DURATION: &str =
    "Проверьте срок назначения. Например, /mod 123456 2ч. Для бессрочного назначения укажите 0.";

fn plan<'a>(
    cmd: &str,
    args: &'a str,
    actor: &str,
    target: &Target,
    actor_id: i64,
    current: &[String],
) -> std::result::Result<Edit<'a>, &'static str> {
    if matches!(target.role.as_str(), "owner" | "admin")
        || target.id == actor_id
        || flag(&target.person["is_bot"])
    {
        return Err("Нельзя изменить роль себе, боту или администратору Telegram.");
    }
    let (role, revoke, tail) = if cmd == "role" {
        let (role, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let role = role.to_ascii_lowercase();
        if !matches!(
            role.as_str(),
            "cofounder"
                | "moderator"
                | "manager"
                | "muter"
                | "cleaner"
                | "helper"
                | "free"
                | "user"
        ) {
            return Err(
                "Укажите роль после /role ID или в ответ на сообщение.\nДоступны cofounder, moderator, manager, cleaner, muter, helper, free, user.",
            );
        }
        let clear = role == "user";
        (role, clear, rest.trim())
    } else {
        let (role, revoke) = commands::role_shortcut(cmd).ok_or("Неизвестная роль.")?;
        (role.to_string(), revoke, args.trim())
    };
    if (role == "cofounder"
        || target.role == "cofounder"
        || current.iter().any(|r| r == "cofounder"))
        && actor != "owner"
    {
        return Err("Только владелец может назначать и снимать сооснователей.");
    }
    let mut desired = current.to_vec();
    let exists = desired.contains(&role);
    if revoke {
        if !tail.is_empty() {
            return Err("Для снятия роли укажите только участника.");
        }
        if role == "user" {
            desired.clear();
        } else if !exists {
            return Err("У участника нет этой роли.");
        } else {
            desired.retain(|r| r != &role);
        }
        return Ok(Edit {
            desired,
            role,
            revoke,
            seconds: 0,
            note: "",
            inspect: false,
        });
    }
    if !target.present {
        return Err("Пользователь не состоит в группе.");
    }
    if cmd == "role" {
        desired = vec![role.clone()];
    } else if !exists {
        desired.push(role.clone());
    }
    if desired.len() > 1 && desired.iter().any(|r| r == "cofounder") {
        return Err(
            "Сооснователь не может совмещать роли. Для замены всех ролей используйте /role.",
        );
    }
    let inspect = cmd == "free" && target.role == "free" && tail.is_empty();
    if exists && tail.is_empty() && cmd != "role" && !inspect {
        return Err("У участника уже есть эта роль. Чтобы изменить срок, укажите его явно.");
    }
    let (seconds, note) = if tail.is_empty() || tail == "0" {
        (0, "")
    } else if let Some((n, note)) = commands::duration(tail).filter(|(n, _)| *n > 0) {
        (i64::from(n), note)
    } else {
        (commands::duration_seconds(tail).ok_or(DURATION)?, "")
    };
    Ok(Edit {
        desired,
        role,
        revoke,
        seconds,
        note,
        inspect,
    })
}

impl Context<'_> {
    pub(super) fn roster_roles(&self, member: &Value) -> Result<String> {
        let id = num(&member["id"]);
        let primary = text(&member["role"]);
        let mut names = vec![];
        if matches!(primary, "admin" | "owner") {
            names.push(label(primary).into());
        }
        let deadlines = self.store.role_deadlines(self.group(), id)?;
        for role in self.store.roles(self.group(), id)? {
            let mut title = label(&role).to_owned();
            if let Some(at) = deadlines[&role]
                .as_i64()
                .and_then(|v| chrono::DateTime::from_timestamp(v, 0))
            {
                title.push_str(&format!(" до {} UTC", at.format("%d.%m.%Y %H:%M")));
            }
            names.push(title);
        }
        names.extend(self.named_labels(id)?);
        if names.is_empty() {
            names.push(label(primary).to_owned());
        }
        Ok(names.join(", "))
    }

    pub(super) async fn change_member_role(&self, cmd: &Value, target: &Target) -> Result<()> {
        let group = self.group();
        if self
            .named_command(cmd, &target.person, &target.role, target.present)
            .await?
        {
            return Ok(());
        }
        let current = self.store.roles(group, target.id)?;
        let edit = match plan(
            text(&cmd["name"]),
            text(&cmd["reason"]),
            self.role,
            target,
            self.actor(),
            &current,
        ) {
            Ok(edit) => edit,
            Err(e) => return self.action_reply(e).await,
        };
        if edit.role == "user" && !self.named_labels(target.id)?.is_empty() && !self.founder() {
            return self
                .action_reply(
                    "Снять все роли этого участника может владелец или сооснователь группы.",
                )
                .await;
        }
        if edit.inspect {
            return self.free_card(&target.person, group, false).await;
        }
        if target.member.is_null() {
            self.store
                .observe(group, &target.person, self.now, "seen")?;
        }
        let until = if edit.seconds > 0 {
            self.now + edit.seconds
        } else {
            0
        };
        self.store.edit_roles(
            group,
            target.id,
            &edit.desired,
            (!edit.revoke || edit.role == "user").then_some((edit.role.as_str(), until)),
        )?;
        let title = if edit.role == "user" {
            "Сняты все роли".to_string()
        } else if edit.revoke {
            format!("Снята роль «{}»", label(&edit.role))
        } else {
            format!("Назначена роль «{}»", label(&edit.role))
        };
        let deadline = if until > 0 {
            format!(
                "\n🕒 <b>До:</b> {}",
                timestamp(until, num(&self.config["timezone"]))
            )
        } else {
            String::new()
        };
        let note = edit.note.chars().take(400).collect::<String>();
        let reason = if note.is_empty() {
            String::new()
        } else {
            format!("\n• <b>Причина:</b> {}", escape(&note))
        };
        self.event(
            crate::audit::Event::Permissions,
            &format!(
                "{title} · {} ({})\nИзменил {} ({}){}{}",
                display_name(&target.person),
                target.id,
                display_name(self.user),
                self.actor(),
                if until > 0 {
                    format!("\nСрок в секундах — {}", edit.seconds)
                } else {
                    String::new()
                },
                if note.is_empty() {
                    String::new()
                } else {
                    format!("\n{note}")
                }
            ),
        )
        .await;
        if edit.desired == ["free"] && edit.role == "free" && !edit.revoke {
            return self.free_card(&target.person, group, false).await;
        }
        self.send(
            &format!(
                "➰ <b>{title}</b>\n\n👤 {}{deadline}{reason}",
                mention(&target.person)
            ),
            json!({"parse_mode":"HTML"}),
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn assignable(
        cmd: &str,
        arg: &str,
        actor: &str,
        target: &Target,
        id: i64,
    ) -> std::result::Result<String, &'static str> {
        let current = if target.role == "user" {
            vec![]
        } else {
            vec![target.role.clone()]
        };
        let edit = plan(cmd, arg, actor, target, id, &current)?;
        Ok(edit
            .desired
            .first()
            .cloned()
            .unwrap_or_else(|| "user".into()))
    }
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
    fn exclusive_owner_grant_and_precise_revocation() {
        let t = target("moderator");
        let current = ["moderator".to_string(), "helper".to_string()];
        let change = plan("unhelper", "", "admin", &t, 8, &current).unwrap();
        assert_eq!(change.desired, ["moderator"]);
        for name in ["cofounder", "uncofounder"] {
            assert!(plan(name, "", "admin", &t, 8, &current).is_err());
        }
        assert!(plan("cofounder", "", "owner", &t, 8, &current).is_err());
        assert_eq!(
            plan("role", "cofounder 2ч", "owner", &t, 8, &current)
                .unwrap()
                .seconds,
            7200
        );
        assert!(plan("muter", "5с", "admin", &t, 8, &current).is_err());
        assert!(plan("unmod", "1ч", "admin", &t, 8, &current).is_err());
        assert!(plan("muter", "invalid", "admin", &t, 8, &current).is_err());
        assert!(plan("role", "user 1ч", "owner", &t, 8, &current).is_err());
    }
}
