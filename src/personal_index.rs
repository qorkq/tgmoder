//! /commands lists trigger names in private. The text of a saved response
//! is only shown by the existing editor after another permission check.
use super::{Context, Result, Value, bindings, json, responses, text};
use crate::moderation::escape;
use std::fmt::Write;

const PAGE: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Admin,
    Staff,
    All,
}

pub(super) fn access(cfg: &Value, plan: &[(&str, &str)]) -> Access {
    if plan.iter().any(|(kind, key)| {
        *kind == "custom"
            && cfg["adminOnly"]
                .as_array()
                .is_some_and(|list| list.iter().any(|n| n == *key))
    }) {
        Access::Admin
    } else if plan
        .iter()
        .any(|(kind, key)| cfg["responseOptions"][*kind][*key]["staff"] == true)
    {
        Access::Staff
    } else {
        Access::All
    }
}

fn icons(cfg: &Value, id: &str, name: &str) -> String {
    let Ok(plan) = bindings::chain(cfg, id, name) else {
        return "⚠️".into();
    };
    let who = match access(cfg, &plan) {
        Access::Admin => "🔑",
        Access::Staff => "🛡",
        Access::All => "🌐",
    };
    let private = |kind: &str, key: &str| cfg["responseOptions"][kind][key]["private"] == true;
    // Once a chain enters a private chat, its remaining replies stay there.
    let dest = if private(id, name) {
        "👤"
    } else if plan.iter().any(|&(kind, key)| private(kind, key)) {
        "👥 → 👤"
    } else {
        "👥"
    };
    format!("{who} {dest}")
}

pub(crate) fn index(group: i64, cfg: &Value, number: usize) -> Value {
    let sections = [
        (
            "custom",
            "Команды группы",
            "Добавьте первую команду через /personal.",
        ),
        (
            "replies",
            "Автоответы на фразы",
            "Настройте ответ на фразу через /reply.",
        ),
        ("aliases", "Псевдонимы", ""),
    ];
    let entries = sections
        .iter()
        .flat_map(|(id, _, _)| {
            cfg[*id]
                .as_object()
                .into_iter()
                .flat_map(|m| m.iter().enumerate())
                .filter(|(_, (_, v))| v.is_string())
                .map(|(n, (name, v))| (*id, n, name.as_str(), text(v)))
        })
        .collect::<Vec<_>>();
    let pages = entries.len().div_ceil(PAGE).max(1);
    let at = number.min(pages - 1);
    let entries = &entries[at * PAGE..entries.len().min((at + 1) * PAGE)];
    let mut body = String::new();
    let mut rows = Vec::<Vec<Value>>::new();
    let button = |title: &str, data: String| json!({"text":title,"callback_data":data});
    for (id, heading, empty) in sections {
        let visible = entries.iter().any(|(kind, ..)| *kind == id);
        if !visible && (id == "aliases" || pages > 1) {
            continue;
        }
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        let _ = writeln!(body, "<b>{heading}</b>");
        if !visible {
            let _ = write!(body, "\n<i>{empty}</i>");
        }
        let mut alias_editor = None;
        for &(kind, n, name, value) in entries.iter().filter(|(kind, ..)| *kind == id) {
            let name_line = name.split_whitespace().collect::<Vec<_>>().join(" ");
            let short = if name_line.chars().count() > 90 {
                format!("{}…", name_line.chars().take(89).collect::<String>())
            } else {
                name_line
            };
            if id == "aliases" {
                let _ = write!(
                    body,
                    "\n↪️ <code>/{}</code> → <code>/{}</code>",
                    escape(&short),
                    escape(value)
                );
                alias_editor.get_or_insert(n / PAGE);
                continue;
            }
            let prefix = if id == "custom" { "/" } else { "" };
            let _ = write!(
                body,
                "\n{} <code>{prefix}{}</code>",
                icons(cfg, kind, name),
                escape(&short)
            );
            if let Some(key) = responses::path(cfg, id, name) {
                let label = short.chars().take(46).collect::<String>();
                rows.push(vec![button(
                    &format!("⚙️ {prefix}{label}"),
                    format!("s:{group}:{key}"),
                )]);
            }
        }
        if let Some(page) = alias_editor {
            rows.push(vec![button(
                "↪️ Псевдонимы",
                format!("s:{group}:bind_aliases_list_{page}"),
            )]);
        }
    }
    if entries.iter().any(|(kind, ..)| *kind != "aliases") {
        body.push_str("\n\n<b>Кто может вызвать</b>\n🔑 Администраторы · 🛡 Команда · 🌐 Все\n\n<b>Где появится ответ</b>\n👥 В группе · 👤 В личном чате");
    }
    if pages > 1 {
        let mut nav = Vec::new();
        let _ = write!(body, "\n\nСтраница {} из {pages}", at + 1);
        if at > 0 {
            nav.push(button("⬅️", format!("catalog:{group}:{}", at - 1)));
        }
        if at + 1 < pages {
            nav.push(button("➡️", format!("catalog:{group}:{}", at + 1)));
        }
        rows.push(nav);
    }
    let mut out =
        json!({"text":body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true}});
    if !rows.is_empty() {
        out["reply_markup"] = json!({"inline_keyboard":rows});
    }
    out
}

impl Context<'_> {
    pub(super) async fn personal_index(&self, cfg: &Value) -> Result<()> {
        let mut payload = index(self.group(), cfg, 0);
        payload["protect_content"] = json!(true);
        if self.api.send(self.actor(), payload).await.is_err() {
            return self.ask_to_start().await;
        }
        self.send(
            "<i>Команды и автоответы отправил вам в личный чат.</i>",
            json!({"parse_mode":"HTML"}),
        )
        .await?;
        Ok(())
    }
}
