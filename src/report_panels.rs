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
            let staff = l.pick("👥 Группа персонала", "👥 Staff group");
            let destination = match (config["reports"].as_bool(), config["reportTo"].as_str()) {
                (Some(false), _) | (_, Some("off")) => off,
                (_, Some("staff")) => staff,
                _ => owner,
            };
            let mut body = format!(
                "🆘 <b>@Admin</b>\n\n{}\n\n<i>{}</i>\n\n<b>{}</b> {destination}",
                l.pick("Команда @admin позволяет участникам группы привлечь внимание персонала к нарушениям правил.",
                       "Members can use @admin to draw the staff’s attention to rule violations."),
                l.pick("Команда не работает у администраторов с правом блокировать участников и у модераторов.",
                       "Administrators who can ban members and moderators cannot use this command."),
                l.pick("Уведомление:", "Notification:")
            );
            let mut rows = vec![
                vec![set(off, "reportTo.off"), set(owner, "reportTo.owner")],
                vec![set(staff, "reportTo.staff")],
            ];
            if destination == staff {
                let id = config["staffChat"].as_i64().filter(|id| *id < 0);
                if id.is_none() {
                    body.push_str(l.pick("\n\nУкажите группу персонала для получения жалоб.", "\n\nChoose a staff group to receive reports."));
                }
                let label = match id {
                    Some(id) => format!("✍🏻 {} · {id}",l.pick("Группа персонала","Staff group")),
                    None => l.pick("✍🏻 Установить группу персонала", "✍🏻 Set staff group").to_owned(),
                };
                rows.push(vec![button(&label,format!("e:{chat}:staffChat"))]);
            }
            rows.extend([
                toggle("🔔 Уведомить Владелец", "🔔 Notify owner", "notifyOwner"),
                toggle("🔔 Уведомить Администраторов", "🔔 Notify administrators", "notifyAdmins"),
                vec![go(l.pick("🛠 Расширенные настройки 🆕", "🛠 Advanced settings 🆕"),"admin_more")],
                back("main"),
            ]);
            Some(screen(&body,rows))
        }
        "admin_more" => Some(screen(l.pick(
            "🛠 <b>Расширенные настройки @Admin</b>\n\n↩️ <b>Только в ответ</b>\nОтправить жалобу можно только в ответ на сообщение нарушителя.\n\n📝 <b>Причина обязательна</b>\nПосле команды нужно указать причину жалобы.\n\n🗑👥 <b>Удалять при обработке отчёта</b>\nКогда сотрудник отметит жалобу как обработанную, бот удалит из группы команду и своё подтверждение.",
            "🛠 <b>Advanced @Admin settings</b>\n\n↩️ <b>Replies only</b>\nMembers must reply to the message they want to report.\n\n📝 <b>Reason required</b>\nThe command must be followed by a reason.\n\n🗑👥 <b>Delete when handled</b>\nWhen staff mark a report as handled, the bot removes the command and its confirmation from the group."
        ), vec![
            toggle("↩️ Только в ответ", "↩️ Replies only", "reportReply"),
            toggle("📝 Причина обязательна", "📝 Reason required", "reportReason"),
            toggle("🗑👥 Удалять при обработке отчёта", "🗑👥 Delete when handled", "reportClean"),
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
        assert_eq!(rows[2][0]["text"], "🔔 Уведомить Владелец ❌");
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
        assert_eq!(rows[4][0]["text"], "🔔 Уведомить Администраторов ✅");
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
