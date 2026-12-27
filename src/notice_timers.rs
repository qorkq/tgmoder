//! Timed removal of the bot's own penalty replies. A separate setting controls
//! member messages. Timers never apply to a private chat or an approval prompt.
use super::{TTL, button, screen, tr};
use crate::app::{Context, num};
use serde_json::Value;

fn delay(cfg: &Value, auto: bool) -> i64 {
    num(&cfg[if auto {
        "autoNoticeAfter"
    } else {
        "manualNoticeAfter"
    }])
    .clamp(0, TTL)
}

fn status(cfg: &Value, auto: bool, en: bool) -> String {
    let hidden = cfg[if auto { "silent" } else { "manualSilent" }] == true;
    if hidden {
        return tr(en, "Не отправлять", "Do not send").to_owned();
    }
    let n = delay(cfg, auto);
    if n == 0 {
        return tr(en, "Оставлять в чате", "Keep in chat").to_owned();
    }
    let time = if n % 3600 == 0 {
        format!("{} {}", n / 3600, tr(en, "ч", "h"))
    } else if n % 60 == 0 {
        format!("{} {}", n / 60, tr(en, "мин", "min"))
    } else {
        format!("{} {}", n, tr(en, "с", "s"))
    };
    format!("{} {time}", tr(en, "Удалять через", "Delete after"))
}

pub(super) fn panel(chat: i64, cfg: &Value, page: &str) -> Value {
    let en = cfg["lang"] == "en";
    let go = |label: &str, to: &str| button(label, format!("s:{chat}:{to}"));
    let back = |to: &str| vec![go(tr(en, "🔙 Назад", "🔙 Back"), to)];
    let manual = tr(en, "👮 Ручные наказания", "👮 Manual penalties");
    let automatic = tr(en, "🤖 Автоматические наказания", "🤖 Automatic penalties");
    let mut body = format!(
        "🧭 <b>{}</b>\n\n{manual}\n└ {}\n\n{automatic}\n└ {}",
        tr(en, "Уведомления о наказаниях", "Penalty notices"),
        status(cfg, false, en),
        status(cfg, true, en)
    );
    let mut rows = vec![];
    if page == "delete_silent" {
        body.push_str(tr(en,"\n\nВыберите, как долго оставлять ответы бота в группе. Мут, бан и предупреждение продолжают действовать после удаления ответа. Журнал событий настраивается отдельно.",
            "\n\nChoose how long the bot's replies stay in the group. Deleting a notice does not lift a restriction or remove a warning. Event logs have separate controls."));
        rows.push(vec![go(manual, "delete_manual")]);
        rows.push(vec![go(automatic, "delete_automatic")]);
        rows.push(back("delete"));
    } else {
        let auto = page == "delete_automatic";
        let key = if auto {
            "autoNoticeAfter"
        } else {
            "manualNoticeAfter"
        };
        let flag = if auto { "silent" } else { "manualSilent" };
        let hidden = cfg[flag] == true;
        let option = |label: &str, active: bool, field: String| {
            let label = if active {
                format!("✅ {label}")
            } else {
                label.to_owned()
            };
            button(&label, format!("t:{chat}:{field}"))
        };
        let preset = |label: &str, n: i64| {
            option(
                label,
                !hidden && delay(cfg, auto) == n,
                format!("{key}.{n}"),
            )
        };
        body.push_str(&format!(
            "\n\n<b>{}</b>",
            if auto { automatic } else { manual }
        ));
        body.push_str(tr(en,
            "\nТаймер действует только на новые ответы. Выбор «Оставлять в чате» отменяет ожидающие таймеры этого раздела. Время можно задать от секунды до 48 часов.",
            "\nOnly new replies get this timer. Selecting “Keep in chat” cancels pending timers in this section. Choose between one second and 48 hours."));
        if auto {
            body.push_str(tr(en,"\n\nОтдельная настройка фильтра важнее общей. Кнопку повторной проверки подписки таймер не удаляет.",
                "\n\nA filter's own setting takes priority. Subscription recheck buttons are not deleted by this timer."));
        }
        let hidden_label = if hidden {
            tr(en, "📢 Включить ответы", "📢 Enable replies")
        } else {
            tr(en, "🔕 Не отправлять", "🔕 Do not send")
        };
        rows.push(vec![option(hidden_label, false, flag.to_owned())]);
        rows.push(vec![preset(tr(en, "Оставлять в чате", "Keep in chat"), 0)]);
        rows.push(vec![
            preset(tr(en, "5 с", "5 s"), 5),
            preset(tr(en, "15 с", "15 s"), 15),
            preset(tr(en, "30 с", "30 s"), 30),
        ]);
        rows.push(vec![
            preset(tr(en, "1 мин", "1 min"), 60),
            preset(tr(en, "5 мин", "5 min"), 300),
            preset(tr(en, "1 ч", "1 h"), 3600),
        ]);
        rows.push(vec![button(
            tr(en, "✍️ Установить время", "✍️ Custom delay"),
            format!("e:{chat}:{key}"),
        )]);
        rows.push(back("delete_silent"));
    }
    screen(&body, rows)
}

impl Context<'_> {
    pub(crate) fn hide_manual_reply(&self, dest: i64) -> bool {
        dest == self.group() && dest < 0 && self.config["manualSilent"] == true
    }

    pub(crate) fn track_penalty_reply(&self, dest: i64, sent: &Value, automatic: bool) {
        if dest >= 0 || dest != self.group() || sent["chat"]["id"] != dest {
            return;
        }
        let mid = num(&sent["message_id"]);
        let seconds = delay(self.config, automatic).min(TTL - 10);
        let date = sent["date"].as_i64().filter(|v| *v > 0).unwrap_or(self.now);
        if mid <= 0 || seconds == 0 || date <= 0 {
            return;
        }
        // Never convert a successful sanction into a reported failure because
        // its notice could not be scheduled. The action must not be replayed.
        if let Err(e) = self.store.track_notice(dest, mid, date, seconds, automatic) {
            eprintln!("Не удалось назначить таймер уведомления: {e}");
        }
    }
}
