//! Report recipients and the independent mentions in the moderated group.
use super::{Lang, button, screen};
use serde_json::Value;

pub(super) fn render(chat: i64, config: &Value, page: &str) -> Option<Value> {
    let l = Lang(config["lang"] == "en");
    let go = |label: &str, page: &str| button(label, format!("s:{chat}:{page}"));
    let back = |parent: &str| vec![go(l.pick("🔙 Назад", "🔙 Back"), parent)];
    let set = |label: &str, key: &str| button(label, format!("t:{chat}:{key}"));
    let toggle = |ru: &str, en: &str, key: &str| {
        let mark = if config[key] == true { "✅" } else { "❌" };
        vec![set(&format!("{} {mark}", l.pick(ru, en)), key)]
    };
    match page {
        "admin" => {
            let off = l.pick("✖️ Никто", "✖️ Nobody");
            let owner = l.pick("👑 Владелец", "👑 Owner");
            let staff = l.pick("👥 Чат модераторов", "👥 Staff chat");
            let destination = match (config["reports"].as_bool(), config["reportTo"].as_str()) {
                (Some(false), _) | (_, Some("off")) => off,
                (_, Some("staff")) => staff,
                _ => owner,
            };
            let mut body = format!("{}\n\n<b>{}</b> {destination}",
                l.pick("<b>Жалобы</b>\n\nЧтобы позвать модераторов, участник может ответить на сообщение командой /report или написать @admin с пояснением.\n\nВыберите получателя жалоб. Отдельно можно включить упоминания в самой группе.",
                       "<b>Reports</b>\n\nMembers can reply with /report or mention @admin and describe the problem.\n\nChoose where reports go. You can also mention staff in the group."),
                l.pick("Кому отправлять", "Send reports to")
            );
            let mut rows = vec![
                vec![set(off, "reportTo.off"), set(owner, "reportTo.owner")],
                vec![set(staff, "reportTo.staff")],
            ];
            if destination == staff {
                let id = config["staffChat"].as_i64().filter(|id| *id < 0);
                if id.is_none() {
                    body.push_str(l.pick("\n\nДобавьте меня в отдельный чат модераторов и пришлите его ID. Узнать ID можно командой /chatid.", "\n\nChoose a staff group to receive reports."));
                }
                let label = match id {
                    Some(id) => format!("✍🏻 {} · {id}",l.pick("Чат модераторов","Staff chat")),
                    None => l.pick("✍️ Выбрать чат модераторов", "✍️ Choose staff chat").to_owned(),
                };
                rows.push(vec![button(&label,format!("e:{chat}:staffChat"))]);
            }
            rows.extend([
                toggle("🔔 Упоминать владельца", "🔔 Mention the owner", "notifyOwner"),
                toggle("🔔 Упоминать администраторов", "🔔 Mention administrators", "notifyAdmins"),
                vec![go(l.pick("⚙️ Как подавать жалобы", "⚙️ Report options"),"admin_more")],
                back("main"),
            ]);
            Some(screen(&body,rows))
        }
        "admin_more" => Some(screen(l.pick(
            "<b>Как подавать жалобы</b>\n\nЕсли включить оба требования, участнику нужно ответить на сообщение и объяснить причину. Например, <code>/report реклама</code>.\n\nПри включённой очистке я удалю команду и свой ответ из группы, когда модератор закроет жалобу.",
            "<b>Report options</b>\n\nWith both requirements enabled, members must reply to a message and explain the issue, for example <code>/report spam</code>.\n\nIf cleanup is on, I’ll remove the command and my receipt from the group once a moderator resolves the report."
        ), vec![
            toggle("↩️ Только в ответ", "↩️ Replies only", "reportReply"),
            toggle("📝 Причина обязательна", "📝 Reason required", "reportReason"),
            toggle("🗑 Убирать закрытые жалобы", "🗑👥 Delete when handled", "reportClean"),
            back("admin"),
        ])),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_recipient_and_mentions_are_independent() {
        let screen = render(-123, &json!({}), "admin").unwrap();
        assert!(screen["text"].as_str().unwrap().ends_with("👑 Владелец"));
        let rows = screen["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap();
        assert_eq!(rows.len(), 6);
        for (i, j, key) in [
            (0, 0, "reportTo.off"),
            (0, 1, "reportTo.owner"),
            (1, 0, "reportTo.staff"),
            (2, 0, "notifyOwner"),
            (3, 0, "notifyAdmins"),
        ] {
            assert_eq!(rows[i][j]["callback_data"], format!("t:-123:{key}"));
        }
        assert_eq!(rows[2][0]["text"], "🔔 Упоминать владельца ❌");
        assert_eq!(rows[4][0]["callback_data"], "s:-123:admin_more");
        assert_eq!(rows[5][0]["callback_data"], "s:-123:main");
        let staff = render(
            -123,
            &json!({"reportTo":"staff","staffChat":-100456,"notifyAdmins":true}),
            "admin",
        )
        .unwrap();
        let rows = &staff["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[2][0]["callback_data"], "e:-123:staffChat");
        assert_eq!(rows[4][0]["text"], "🔔 Упоминать администраторов ✅");
        let off = render(-123, &json!({"reports":false,"reportTo":"owner"}), "admin").unwrap();
        assert!(off["text"].as_str().unwrap().ends_with("✖️ Никто"));
        assert!(render(-123, &json!({}), "other").is_none());
    }

    #[test]
    fn advanced_options_show_saved_state_in_both_languages() {
        for lang in ["ru", "en"] {
            let cfg =
                json!({"lang":lang,"reportReply":true,"reportReason":false,"reportClean":true});
            let menu = render(-456, &cfg, "admin_more").unwrap();
            let rows = menu["reply_markup"]["inline_keyboard"].as_array().unwrap();
            assert_eq!(rows.len(), 4);
            for (i, key) in ["reportReply", "reportReason", "reportClean"]
                .iter()
                .enumerate()
            {
                let b = &rows[i][0];
                assert_eq!(b["callback_data"], format!("t:-456:{key}"));
                assert!(
                    b["text"]
                        .as_str()
                        .unwrap()
                        .ends_with(if i == 1 { '❌' } else { '✅' })
                );
            }
            assert_eq!(rows[3][0]["callback_data"], "s:-456:admin");
        }
    }
}
