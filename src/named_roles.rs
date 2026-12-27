//! Delegated bot commands only. An editable role cannot grant Telegram rights,
//! settings access, other roles, or immunity from the group's content filters.
use crate::{
    app::{Context, num, text},
    moderation::{escape, mention, timestamp},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::fmt::Write;
use std::hash::{DefaultHasher, Hash, Hasher};
use tgmoderator::commands;

const LIMIT: usize = 20;
const STALE: &str = "Кнопка устарела. Снова откройте «Свои роли».";
const RIGHTS: &[(&str, &[&str])] = &[
    ("Сведения об участнике", &["info", "infopvt"]),
    ("Выдать предупреждение", &["warn"]),
    ("Снять предупреждение", &["unwarn"]),
    ("Список предупреждений", &["warns"]),
    ("Ограничить сообщения", &["mute"]),
    ("Снять ограничение", &["unmute"]),
    ("Заблокировать", &["ban"]),
    ("Разблокировать", &["unban"]),
    ("Исключить из группы", &["kick"]),
    ("Удалять сообщения", &["del"]),
    ("Удалять с копией в журнал", &["logdel"]),
    ("Ограничить реакции", &["rmute", "runmute"]),
    ("Удалять реакции", &["rdel", "rdelall"]),
    ("Закреплять сообщения", &["pin", "npin", "spin"]),
    ("Снимать закрепление", &["unpin"]),
    ("Статистика группы", &["trend", "graphic"]),
    ("Игры и жеребьёвка", &["game", "slot", "dice", "lotteria"]),
];

fn revision(key: &str, role: &Value) -> String {
    let mut hash = DefaultHasher::new();
    (key, role).hash(&mut hash);
    format!("{:016x}", hash.finish())
}

pub(crate) fn snapshot(cfg: &Value) -> String {
    revision("all", &cfg["namedRoles"])
}

fn definitions(cfg: &Value) -> impl Iterator<Item = (&str, &Value)> {
    cfg["namedRoles"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.iter())
        .filter(|(k, r)| {
            k.len() == 12 && k.bytes().all(|c| c.is_ascii_hexdigit()) && r["name"].is_string()
        })
        .map(|(k, r)| (k.as_str(), r))
}

pub(crate) fn names(cfg: &Value) -> Vec<(&str, &str)> {
    let mut names = definitions(cfg)
        .map(|(k, v)| (k, text(&v["name"])))
        .collect::<Vec<_>>();
    names.sort_by_key(|(_, name)| name.to_lowercase());
    names
}

fn name(raw: &str) -> Result<String, String> {
    let title = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(1..=30).contains(&title.chars().count())
        || !title.chars().any(char::is_alphabetic)
        || !title
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
    {
        return Err("Укажите название до 30 символов. Допустимы буквы, цифры, пробелы, дефис и знак подчёркивания.".into());
    }
    let lower = title.to_lowercase();
    let first = lower.split_whitespace().next().unwrap_or_default();
    if matches!(
        first,
        "admin"
            | "owner"
            | "user"
            | "cofounder"
            | "muter"
            | "free"
            | "moderator"
            | "cleaner"
            | "helper"
            | "manager"
            | "владелец"
            | "админ"
            | "администратор"
            | "сооснователь"
            | "модератор"
            | "очиститель"
            | "ограничитель"
            | "свободный"
            | "помощник"
            | "менеджер"
            | "участник"
    ) {
        return Err("Это название используется стандартной ролью.".into());
    }
    Ok(title)
}

fn page_for(cfg: &Value, key: &str) -> String {
    format!("roleset.{}", revision(key, &cfg["namedRoles"][key]))
}

fn resolve<'a>(cfg: &'a Value, path: &str) -> Option<&'a str> {
    definitions(cfg)
        .find(|(k, _)| page_for(cfg, k) == path)
        .map(|(k, _)| k)
}

pub(crate) fn handles(key: &str) -> bool {
    key.starts_with("roleset.")
}

pub(crate) fn prompt(key: &str) -> Option<String> {
    (key == "roleset.new" || (handles(key) && key.ends_with(".name"))).then(|| {
        "Пришлите название роли, например «Редактор». До 30 символов. Для отмены — /cancel.".into()
    })
}

pub(crate) fn change(
    cfg: &Value,
    key: &str,
    input: Option<&str>,
) -> Result<(Value, String), String> {
    let mut out = cfg.clone();
    if key == "roleset.new" || key.ends_with(".name") {
        let title = name(input.ok_or(STALE)?)?;
        let id = if key == "roleset.new" {
            if definitions(cfg).count() >= LIMIT {
                return Err("Можно создать до 20 ролей.".into());
            }
            format!("{:012x}", rand::random::<u64>() >> 16)
        } else {
            resolve(cfg, key.strip_suffix(".name").ok_or(STALE)?)
                .ok_or(STALE)?
                .to_string()
        };
        if names(cfg)
            .iter()
            .any(|(k, v)| *k != id && v.to_lowercase() == title.to_lowercase())
        {
            return Err("Такая роль уже есть.".into());
        }
        out["namedRoles"][&id]["name"] = json!(title);
        let page = page_for(&out, &id);
        return Ok((out, page));
    }
    let (parent, op) = key.rsplit_once('.').ok_or(STALE)?;
    let id = resolve(cfg, parent).ok_or(STALE)?;
    if input.is_some() {
        return Err(STALE.into());
    }
    if op == "delete" {
        out["namedRoles"].as_object_mut().ok_or(STALE)?.remove(id);
        return Ok((out, "named".into()));
    }
    let (_, actions) = op
        .strip_prefix('r')
        .and_then(|v| v.parse::<usize>().ok())
        .and_then(|n| RIGHTS.get(n))
        .ok_or(STALE)?;
    // Save the command itself, never a UI row number.
    let right = actions[0];
    out["namedRoles"][id]["rights"][right] = json!(cfg["namedRoles"][id]["rights"][right] != true);
    let page = page_for(&out, id);
    Ok((out, page))
}

pub(crate) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    let btn = |label: &str, op: &str, key: &str| json!({"text":label,"callback_data":format!("{op}:{group}:{key}")});
    let screen = |text: &str, rows: Vec<Value>| json!({"text":text,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}});
    let back = |to: &str| json!([btn("🔙 Назад", "s", to)]);
    if page == "named" {
        let mut rows = vec![];
        let names = names(cfg);
        if names.len() < LIMIT {
            rows.push(json!([btn("➕ Создать роль", "e", "roleset.new")]));
        }
        for (id, name) in names {
            rows.push(json!([btn(name, "s", &page_for(cfg, id))]));
        }
        rows.push(json!([btn("📖 Стандартные роли", "s", "roles")]));
        rows.push(back("permissions"));
        return Some(screen(
            "🧰 <b>Свои роли</b>\n\nВладелец и сооснователи могут создать до 20 ролей и назначить их через /info → «Роли». Права действуют только внутри бота. Фильтры группы продолжают работать.\n\nПример выдачи на два часа — <code>/role 123456 Редактор 2ч</code>. Снять роль можно командой <code>/unrole 123456 Редактор</code>.",
            rows,
        ));
    }
    if !handles(page) {
        return None;
    }
    let base = page.strip_suffix(".confirm").unwrap_or(page);
    let Some(id) = resolve(cfg, base) else {
        return Some(screen(STALE, vec![back("named")]));
    };
    let def = &cfg["namedRoles"][id];
    let label = escape(text(&def["name"]));
    if page != base {
        let mut drop = btn("🗑 Удалить роль", "t", &format!("{base}.delete"));
        drop["style"] = json!("danger");
        return Some(screen(
            &format!("Удалить роль <b>{label}</b>? Участники сразу потеряют права этой роли."),
            vec![json!([drop]), back(base)],
        ));
    }
    let mut rows = vec![];
    let mut buttons = vec![];
    let mut active = vec![];
    for (n, (title, actions)) in RIGHTS.iter().enumerate() {
        let enabled = def["rights"][actions[0]] == true;
        let mut entry = btn(title, "t", &format!("{base}.r{n}"));
        if enabled {
            entry["style"] = json!("success");
            active.extend(actions.iter().map(|name| format!("/{name}")));
        }
        buttons.push(entry);
    }
    for pair in buttons.chunks(2) {
        rows.push(json!(pair));
    }
    let list = if active.is_empty() {
        "Права пока не выбраны.".into()
    } else {
        active.join(", ")
    };
    let body = format!(
        "🧰 <b>{label}</b>\n\n{list}\n\nЗелёным отмечены разрешённые действия. Изменения сразу применяются ко всем участникам с этой ролью. Настройки «Только для администраторов» имеют приоритет."
    );
    rows.push(json!([
        btn("✏️ Переименовать", "e", &format!("{base}.name")),
        btn("🗑 Удалить", "s", &format!("{base}.confirm"))
    ]));
    rows.push(back("named"));
    Some(screen(&body, rows))
}

pub(crate) fn permits(ctx: &Context<'_>, command: &str) -> bool {
    if ctx.actor() <= 0 || !ctx.config["namedRoles"].is_object() {
        return false;
    }
    let Some((_, actions)) = RIGHTS.iter().find(|(_, names)| names.contains(&command)) else {
        return false;
    };
    let Ok(grants) = ctx.store.named_grants(ctx.group(), ctx.actor(), ctx.now) else {
        return false;
    };
    definitions(ctx.config)
        .any(|(id, role)| grants[id].is_number() && role["rights"][actions[0]] == true)
}

impl Context<'_> {
    pub(crate) fn founder(&self) -> bool {
        self.actor() > 0
            && (self.role == "owner"
                || self
                    .store
                    .member(self.group(), self.actor())
                    .is_ok_and(|v| v["role"] == "cofounder"))
    }

    pub(crate) fn named_labels(&self, uid: i64) -> Result<Vec<String>> {
        let grants = self.store.named_grants(self.group(), uid, self.now)?;
        let mut labels = vec![];
        for (id, title) in names(self.config) {
            if let Some(at) = grants[id].as_i64() {
                let mut label = title.to_owned();
                if at > 0
                    && let Some(date) = chrono::DateTime::from_timestamp(at, 0)
                {
                    let _ = write!(label, " до {} UTC", date.format("%d.%m.%Y %H:%M"));
                }
                labels.push(label);
            }
        }
        Ok(labels)
    }

    pub(crate) async fn assign_named(
        &self,
        user: &Value,
        id: &str,
        until: Option<i64>,
    ) -> Result<()> {
        let uid = num(&user["id"]);
        ensure!(
            self.founder() && uid > 0 && uid != self.actor() && user["is_bot"] != true,
            "Настройка доступна только владельцу и сооснователям."
        );
        let title = text(&self.config["namedRoles"][id]["name"]);
        ensure!(!title.is_empty(), "{STALE}");
        if until.is_some() {
            self.store.observe(self.group(), user, self.now, "seen")?;
        }
        self.store.set_named_grant(self.group(), uid, id, until)?;
        let action = if until.is_some() {
            "назначена"
        } else {
            "снята"
        };
        let at = until
            .filter(|at| *at > 0)
            .and_then(|at| chrono::DateTime::from_timestamp(at, 0))
            .map(|date| format!(" до {} UTC", date.format("%d.%m.%Y %H:%M")))
            .unwrap_or_default();
        self.event(
            crate::audit::Event::Permissions,
            &format!(
                "Для участника {uid} {action} роль «{title}»{at}. Действие выполнил {}",
                self.actor()
            ),
        )
        .await;
        Ok(())
    }

    pub(crate) async fn named_command(
        &self,
        cmd: &Value,
        user: &Value,
        target_role: &str,
        present: bool,
    ) -> Result<bool> {
        let remove = cmd["name"] == "unrole";
        if !remove && cmd["name"] != "role" {
            return Ok(false);
        }
        let raw = text(&cmd["reason"])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let options = names(self.config);
        let found = options
            .iter()
            .filter_map(|(id, title)| {
                let tail = raw.strip_prefix(&title.to_lowercase())?;
                (tail.is_empty() || tail.starts_with(' ')).then_some((*id, *title, tail.trim()))
            })
            .max_by_key(|(_, title, _)| title.len());
        let Some((id, title, tail)) = found else {
            if !remove {
                return Ok(false);
            }
            self.send(
                "Укажите существующую роль. Например, /unrole 123456 Редактор.",
                json!({}),
            )
            .await?;
            return Ok(true);
        };
        let uid = num(&user["id"]);
        let previous = self.store.named_grants(self.group(), uid, self.now)?;
        let invalid = if !self.founder() {
            Some("Назначать свои роли могут владелец и сооснователи.")
        } else if uid == self.actor()
            || user["is_bot"] == true
            || matches!(target_role, "admin" | "owner" | "cofounder")
        {
            Some("Нельзя менять свои роли, роли ботов и администраторов.")
        } else if !present && !remove {
            Some("Пользователь не состоит в группе.")
        } else if remove && !previous[id].is_number() {
            Some("У участника нет этой роли.")
        } else if remove && !tail.is_empty() {
            Some("Укажите только название роли для снятия.")
        } else {
            None
        };
        if let Some(error) = invalid {
            self.send(error, json!({})).await?;
            return Ok(true);
        }
        let until = if remove {
            None
        } else if tail.is_empty() || tail == "0" {
            Some(0)
        } else if let Some(seconds) = commands::duration_seconds(tail).filter(|s| *s > 0) {
            Some(self.now + seconds)
        } else {
            self.send(
                "Проверьте срок. Например, /role 123456 Редактор 2ч.",
                json!({}),
            )
            .await?;
            return Ok(true);
        };
        self.assign_named(user, id, until).await?;
        let action = if remove {
            "Снята"
        } else {
            "Назначена"
        };
        let deadline = until
            .filter(|t| *t > 0)
            .map(|t| {
                format!(
                    "\n🕒 <b>До:</b> {}",
                    timestamp(t, num(&self.config["timezone"]))
                )
            })
            .unwrap_or_default();
        self.send(
            &format!(
                "➰ <b>{action} роль «{}»</b>\n\n👤 {}{deadline}",
                escape(title),
                mention(user)
            ),
            json!({"parse_mode":"HTML"}),
        )
        .await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roles_are_bounded_and_names_are_unique_after_normalization() {
        let mut cfg = json!({});
        for bad in [
            "",
            "  ",
            "user",
            "123",
            "modErator",
            "админ группы",
            "Имя /ban",
            "Название длиной больше тридцати символов",
        ] {
            assert!(change(&cfg, "roleset.new", Some(bad)).is_err(), "{bad}");
        }
        let (one, page) = change(&cfg, "roleset.new", Some("  Старший  редактор ")).unwrap();
        assert_eq!(names(&one)[0].1, "Старший редактор");
        assert!(change(&one, "roleset.new", Some("СТАРШИЙ редактор")).is_err());
        let (two, new_page) = change(&one, &format!("{page}.r4"), None).unwrap();
        assert_ne!(page, new_page);
        assert!(change(&two, &format!("{page}.delete"), None).is_err());
        assert!(change(&two, &format!("{new_page}.r999"), None).is_err());
        let (renamed, _) = change(&two, &format!("{new_page}.name"), Some("Редактор")).unwrap();
        assert_eq!(names(&one)[0].0, names(&renamed)[0].0);
        cfg = renamed;
        for i in 1..LIMIT {
            cfg = change(&cfg, "roleset.new", Some(&format!("Роль {i}")))
                .unwrap()
                .0;
        }
        assert!(change(&cfg, "roleset.new", Some("Лишняя")).is_err());
        let group = -1001234567890123;
        let mut pages = vec!["named".to_owned()];
        for (id, _) in names(&cfg) {
            let page = page_for(&cfg, id);
            pages.push(format!("{page}.confirm"));
            pages.push(page);
        }
        for page in pages {
            let screen = render(group, &cfg, &page).unwrap();
            for row in screen["reply_markup"]["inline_keyboard"]
                .as_array()
                .unwrap()
            {
                for b in row.as_array().unwrap() {
                    let data = text(&b["callback_data"]);
                    assert!((1..=64).contains(&data.len()), "{data}");
                }
            }
        }
    }
}
