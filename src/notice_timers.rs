//! Each kind of outgoing group reply has its own lifetime. Preview messages,
//! private replies, pending challenges and user messages have separate paths.
use super::{TTL, button, screen, tr};
use crate::app::{Context, num};
use serde_json::Value;
use tgmoderator::settings::{human_duration, suggested_timer};

struct Timer {
    key: &'static str,
    page: &'static str,
    ru: &'static str,
    en: &'static str,
    hide: Option<&'static str>,
}

const TIMERS: &[Timer] = &[
    Timer {
        key: "welcomeNoticeAfter",
        page: "delete_welcome",
        ru: "Приветствия",
        en: "Welcome messages",
        hide: None,
    },
    Timer {
        key: "goodbyeNoticeAfter",
        page: "delete_goodbye",
        ru: "Прощания",
        en: "Farewell messages",
        hide: None,
    },
    Timer {
        key: "rulesNoticeAfter",
        page: "delete_rules",
        ru: "Правила",
        en: "Group rules",
        hide: None,
    },
    Timer {
        key: "customNoticeAfter",
        page: "delete_custom",
        ru: "Свои команды",
        en: "Custom commands",
        hide: None,
    },
    Timer {
        key: "autoNoticeAfter",
        page: "delete_automatic",
        ru: "Срабатывания фильтров",
        en: "Automatic penalties",
        hide: Some("silent"),
    },
    Timer {
        key: "manualNoticeAfter",
        page: "delete_manual",
        ru: "Ручные наказания",
        en: "Manual penalties",
        hide: Some("manualSilent"),
    },
];

impl Timer {
    fn hidden(&self, cfg: &Value) -> bool {
        self.hide.is_some_and(|field| cfg[field] == true)
    }

    fn status(&self, cfg: &Value, en: bool) -> String {
        if self.hidden(cfg) {
            return tr(en, "ответы отключены", "replies off").to_owned();
        }
        let seconds = num(&cfg[self.key]).clamp(0, TTL);
        if seconds == 0 {
            return tr(en, "без таймера", "keep").to_owned();
        }
        human_duration(seconds, en)
    }
}

pub(super) fn panel(chat: i64, cfg: &Value, page: &str) -> Option<Value> {
    let en = cfg["lang"] == "en";
    let go = |label: &str, to: &str| button(label, format!("s:{chat}:{to}"));
    let back = |to: &str| vec![go(tr(en, "🔙 Назад", "🔙 Back"), to)];
    let mut rows = vec![];
    if matches!(page, "delete_silent" | "delete_notices") {
        let body = tr(
            en,
            "🕗 <b>Таймеры ответов бота</b>\n\nНажмите на название, чтобы задать свой срок. Кнопка справа включает таймер на указанное время или отключает его, если он уже работает.\n\nЛичные сообщения, проверки при входе и журнал событий сохранятся.",
            "🕗 <b>Bot reply timers</b>\n\nTap a name to set a custom delay. The button on the right starts the timer with the suggested delay or turns off an active timer.\n\nPrivate messages, join challenges and event logs are unaffected.",
        );
        for timer in TIMERS {
            let label = tr(en, timer.ru, timer.en);
            let key = timer.key;
            let seconds = num(&cfg[key]);
            let quick = if timer.hidden(cfg) {
                go(tr(en, "🔕 Скрыты", "🔕 Hidden"), timer.page)
            } else {
                let caption = if seconds > 0 {
                    format!("✅ {}", timer.status(cfg, en))
                } else {
                    format!("＋ {}", human_duration(suggested_timer(key)?, en))
                };
                button(&caption, format!("t:{chat}:{key}.switch{seconds}"))
            };
            rows.push(vec![go(label, timer.page), quick]);
        }
        rows.push(back("delete"));
        return Some(screen(body, rows));
    }
    let timer = TIMERS.iter().find(|t| t.page == page)?;
    let key = timer.key;
    let hidden = timer.hidden(cfg);
    let mut body = format!(
        "🕗 <b>{}</b> · {}\n\n{}",
        tr(en, timer.ru, timer.en),
        timer.status(cfg, en),
        tr(
            en,
            "Новый срок действует на следующие ответы. «Оставлять в чате» отменяет и те таймеры в этом разделе, которые уже запущены. Закреплённые сообщения останутся в группе.",
            "A new delay applies to future replies. “Keep in chat” also cancels pending timers in this section. Pinned messages stay in the group."
        )
    );
    let note = match page {
        "delete_automatic" => tr(
            en,
            "Каждый фильтр может отдельно скрывать или показывать ответы. Кнопка повторной проверки подписки останется доступна. Удаление ответа не снимает наказание.",
            "Individual filters can override visibility. Subscription recheck buttons remain available. Deleting the reply does not lift a penalty.",
        ),
        "delete_manual" => tr(
            en,
            "Даже если убрать ответ из чата, мут, бан или предупреждение останутся в силе.",
            "A mute, ban or warning stays in effect after the reply disappears.",
        ),
        "delete_rules" => tr(
            en,
            "Таймер убирает из группы ответ на /rules. Сами правила можно запросить снова.",
            "Only the group reply to /rules expires. Members can request the rules again.",
        ),
        "delete_custom" => tr(
            en,
            "У команды может быть несколько ответов. Бот уберёт каждый из них, включая вложения. Автоответы на обычные фразы останутся.",
            "Each reply in a custom command sequence expires, including attachments. Replies triggered by phrases are unaffected.",
        ),
        _ => tr(
            en,
            "Если к сообщению прикреплено фото или видео, бот уберёт и вложение, и текст.",
            "When the post includes a photo or video, both the attachment and the text expire.",
        ),
    };
    body.push_str("\n\n");
    body.push_str(note);
    let option = |label: &str, active: bool, field: String| {
        let label = if active {
            format!("✅ {label}")
        } else {
            label.to_owned()
        };
        button(&label, format!("t:{chat}:{field}"))
    };
    let preset =
        |label: &str, n: i64| option(label, !hidden && num(&cfg[key]) == n, format!("{key}.{n}"));
    if let Some(flag) = timer.hide {
        let label = if hidden {
            tr(en, "📢 Включить ответы", "📢 Enable replies")
        } else {
            tr(en, "🔕 Не отправлять", "🔕 Do not send")
        };
        rows.push(vec![option(label, false, flag.to_owned())]);
    }
    rows.push(vec![preset(tr(en, "Оставлять в чате", "Keep in chat"), 0)]);
    for seconds in [[5, 15, 30], [60, 120, 300], [600, 1800, 3600]] {
        rows.push(
            seconds
                .into_iter()
                .map(|n| preset(&human_duration(n, en), n))
                .collect(),
        );
    }
    rows.push(vec![button(
        tr(en, "✍️ Установить время", "✍️ Custom delay"),
        format!("e:{chat}:{key}"),
    )]);
    if let Some(scope) = match page {
        "delete_automatic" => Some("automatic"),
        "delete_manual" => Some("manual"),
        _ => None,
    } {
        rows.push(vec![button(
            tr(en, "🧪 Посмотреть пример ответа", "🧪 Preview a reply"),
            format!("s:{chat}:ex:mute:{scope}"),
        )]);
    }
    rows.push(back("delete_notices"));
    Some(screen(&body, rows))
}

impl Context<'_> {
    pub(crate) fn hide_manual_reply(&self, dest: i64) -> bool {
        dest == self.group() && dest < 0 && self.config["manualSilent"] == true
    }

    pub(crate) fn track_penalty_reply(&self, dest: i64, sent: &Value, automatic: bool) {
        let key = if automatic {
            "autoNoticeAfter"
        } else {
            "manualNoticeAfter"
        };
        self.track_reply(dest, sent, key);
    }

    pub(crate) fn track_reply(&self, dest: i64, sent: &Value, key: &str) {
        if dest >= 0 || dest != self.group() || sent["chat"]["id"] != dest {
            return;
        }
        let mid = num(&sent["message_id"]);
        let seconds = num(&self.config[key]).clamp(0, TTL - 10);
        let date = sent["date"].as_i64().filter(|v| *v > 0).unwrap_or(self.now);
        if mid <= 0 || seconds == 0 || date <= 0 {
            return;
        }
        // Never replay a successful post or sanction due to a failed timer.
        if let Err(e) = self.store.track_notice(dest, mid, date, seconds, key) {
            eprintln!("Не удалось назначить таймер ответа: {e}");
        }
    }
}
