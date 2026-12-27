//! Only remove command messages actually handled by this bot. Use the typed
//! prefix before alias expansion, and never treat a sticker as a slash command.
use super::{button, screen, tr};
use crate::app::{Context, admin, num, text};
use serde_json::{Value, json};
use tgmoderator::{bindings, commands, settings};

const STAFF: &str = "deleteAdminCommands";
const MEMBERS: &str = "deleteUserCommands";
const MODES: &[&str] = &["off", "slash", "other", "all"];

pub(crate) fn handles(field: &str) -> bool {
    matches!(
        field.split('.').next(),
        Some(STAFF | MEMBERS | "deleteCommands")
    )
}

fn mode<'a>(cfg: &'a Value, field: &str) -> &'a str {
    match cfg[field].as_str() {
        Some(action) if MODES.contains(&action) => action,
        _ if cfg["deleteCommands"] == true => "all",
        _ => "off",
    }
}

pub(crate) fn change(
    cfg: &Value,
    field: &str,
    input: Option<&str>,
) -> Result<(Value, String), String> {
    let (key, option) = field.split_once('.').unwrap_or_default();
    if input.is_some() || !matches!(key, STAFF | MEMBERS) || !MODES.contains(&option) {
        return Err("Откройте настройки удаления команд заново.".into());
    }
    let mut next = cfg.clone();
    for k in [STAFF, MEMBERS] {
        next[k] = json!(mode(cfg, k));
    }
    next[key] = json!(option);
    next["deleteCommands"] = json!(false);
    Ok((next, "delete_commands".into()))
}

pub(super) fn panel(chat: i64, cfg: &Value) -> Value {
    let en = cfg["lang"] == "en";
    let mut rows = Vec::new();
    let mut body = tr(
        en,
        "🤖 <b>Удаление команд</b>\n\nВыберите команды, которые я уберу после обработки. Можно оставить в чате <code>/rules</code> и скрыть <code>!rules</code>, <code>.rules</code> и <code>;rules</code>. Для # учитываются только свои команды группы. Ответы бота настраиваются отдельно.",
        "🤖 <b>Command cleanup</b>\n\nChoose which commands to remove after processing. For example, keep <code>/rules</code> and remove <code>!rules</code>, <code>.rules</code> and <code>;rules</code>. Only hashtags bound to custom commands count. Bot replies have separate timers.",
    ).to_owned();
    for (field, icon, title) in [
        (STAFF, "👮", tr(en, "Администраторы", "Administrators")),
        (MEMBERS, "👥", tr(en, "Участники", "Members")),
    ] {
        let active = mode(cfg, field);
        let options = [
            ("off", tr(en, "Не удалять", "Keep")),
            ("slash", "/"),
            ("other", "! ; . #"),
            ("all", tr(en, "Все", "All")),
        ];
        let label = options.iter().find(|(k, _)| *k == active).unwrap().1;
        body.push_str(&format!("\n\n{icon} <b>{title}</b> · {label}"));
        for pair in options.chunks(2) {
            rows.push(
                pair.iter()
                    .map(|(key, label)| {
                        let mut b = button(
                            &format!("{icon} {label}"),
                            format!("t:{chat}:{field}.{key}"),
                        );
                        if active == *key {
                            b["style"] = json!("success");
                            b["text"] = json!(format!("✓ {icon} {label}"));
                        }
                        b
                    })
                    .collect(),
            );
        }
    }
    rows.push(vec![button(
        tr(en, "‹ Назад", "‹ Back"),
        format!("s:{chat}:delete"),
    )]);
    screen(&body, rows)
}

fn matches_text(cfg: &Value, staff: bool, message: &Value) -> bool {
    if settings::is_forwarded(message) || message["edit_date"].is_number() {
        return false;
    }
    if cfg["deleteCommands"] == true && cfg[STAFF].is_null() && cfg[MEMBERS].is_null() {
        // Keep the behaviour of the former all-or-nothing switch until edited.
        return true;
    }
    let raw = text(&message["text"]).trim_start();
    let personal_tag = raw.starts_with('#') && bindings::expand(cfg, raw).starts_with('/');
    if !raw.starts_with(commands::PREFIXES) && !personal_tag {
        return false;
    }
    let slash = raw.starts_with('/');
    match mode(cfg, if staff { STAFF } else { MEMBERS }) {
        "slash" => slash,
        "other" => !slash,
        "all" => true,
        _ => false,
    }
}

impl Context<'_> {
    pub(crate) async fn clean_command(&self, name: &str) {
        let chat = self.group();
        let mid = num(&self.message["message_id"]);
        if chat >= 0
            || mid <= 0
            || self.message["chat"]["id"] != chat
            || (name == "report" && self.config["reportClean"] == true)
            || !matches_text(self.config, admin(self.role), self.message)
        {
            return;
        }
        // The command already succeeded. Cleanup errors must never imply that
        // the moderator should repeat the action.
        match self
            .api
            .call("deleteMessage", json!({"chat_id":chat,"message_id":mid}))
            .await
        {
            Ok(v) if v == true => {
                if let Err(e) = self.store.finish_deletions(chat, &[mid], None) {
                    eprintln!("Не удалось снять таймер удалённой команды: {e}");
                }
            }
            Err(e) => eprintln!("Не удалось убрать команду из группы {chat}: {e}"),
            _ => {}
        }
    }
}
