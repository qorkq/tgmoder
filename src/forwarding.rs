//! The sender of the current message is never its forwarding origin.
//! Only use origin metadata supplied by Telegram, never display names.
use super::{ACTIONS, Item, Lang, Menu, screen};
use serde_json::{Value, json};

const SOURCES: &[Item] = &[
    ("channel", "📢 Из каналов", "📢 From channels"),
    ("group", "👥 Из групп", "👥 From groups"),
    ("user", "👤 От пользователей", "👤 From users"),
    ("bot", "🤖 От ботов", "🤖 From bots"),
];

fn user_kind(user: &Value) -> &'static str {
    if user["is_bot"] == true {
        "bot"
    } else {
        "user"
    }
}

fn chat_kind(chat: &Value) -> &'static str {
    match chat["type"].as_str() {
        Some("channel") => "channel",
        Some("group" | "supergroup") => "group",
        _ => "",
    }
}

/// None means an ordinary message. An unrecognized forward still uses the
/// group's general setting, including when Telegram adds a new origin type.
pub(crate) fn origin(msg: &Value) -> Option<&'static str> {
    let source = &msg["forward_origin"];
    Some(match source["type"].as_str() {
        Some("channel") => "channel",
        Some("chat") => chat_kind(&source["sender_chat"]),
        Some("user") => user_kind(&source["sender_user"]),
        Some("hidden_user") => "user",
        _ if msg["forward_from_chat"].is_object() => chat_kind(&msg["forward_from_chat"]),
        _ if msg["forward_from"].is_object() => user_kind(&msg["forward_from"]),
        _ if msg["forward_sender_name"].is_string() => "user",
        _ if !source.is_null() || !msg["forward_date"].is_null() => "",
        _ => return None,
    })
}

/// Forwarded commands must never inherit the permissions of the person
/// forwarding them. This includes legacy and anonymous senders.
pub fn is_forwarded(m: &Value) -> bool {
    origin(m).is_some()
}

/// An ID from the original forward, never the current sender, a quoted
/// message, the channel's mutable username or a link in the text.
pub fn channel_source(message: &Value) -> Option<&Value> {
    let origin = &message["forward_origin"];
    let source = match origin["type"].as_str() {
        Some("channel") => &origin["chat"],
        Some("chat") => &origin["sender_chat"],
        None if origin.is_null() => &message["forward_from_chat"],
        _ => return None,
    };
    let id = source["id"].as_i64()?;
    (source["type"] == "channel" && (-9_007_199_254_740_991..0).contains(&id)).then_some(source)
}

pub(crate) fn trusted(cfg: &Value, message: &Value) -> bool {
    if cfg["sharedTelegram"] == true
        && let Some(origin) = channel_source(message)
        && crate::link_policy::SHARED
            .iter()
            .any(|&(id, _)| origin["id"] == id)
    {
        return true;
    }
    let Some(channels) = cfg["trustedForwards"].as_object() else {
        return false;
    };
    channel_source(message)
        .and_then(|c| c["id"].as_i64())
        .is_some_and(|id| {
            channels
                .get(&id.to_string())
                .is_some_and(|record| record.is_object() && record["revision"].is_string())
        })
}

pub(crate) fn policy<'a>(cfg: &'a Value, kind: &str) -> (&'a str, bool) {
    let policy = &cfg["forwardRules"][kind];
    let action = policy["action"]
        .as_str()
        .or_else(|| cfg["forward"].as_str())
        .unwrap_or("off");
    let delete = match action {
        "off" => false,
        "delete" => true,
        _ => policy["delete"]
            .as_bool()
            .unwrap_or(cfg["keepMessages"] != true),
    };
    (action, delete)
}

fn title(kind: &str, l: Lang) -> Option<&'static str> {
    SOURCES
        .iter()
        .find(|s| s.0 == kind)
        .map(|s| l.pick(s.1, s.2))
}

pub(super) fn penalty_info(kind: &str, l: Lang) -> Option<(String, String)> {
    Some((title(kind, l)?.into(), format!("forward:{kind}")))
}

fn custom(cfg: &Value, kind: &str) -> bool {
    cfg["forwardRules"][kind].is_object() || cfg["penalties"][format!("forward:{kind}")].is_object()
}

pub(super) fn has_overrides(cfg: &Value) -> bool {
    SOURCES.iter().any(|item| custom(cfg, item.0))
}

impl Menu<'_> {
    pub(super) fn forwarding(&self, page: &str) -> Option<Value> {
        let l = self.lang;
        let cfg = self.config;
        if page == "action_forward" {
            let general = cfg["forward"].as_str().unwrap_or("off");
            let mut rows = self.choices("forward", ACTIONS, &json!(general));
            for &(kind, ru, en) in SOURCES {
                let action = policy(cfg, kind).0;
                let mark = if custom(cfg, kind) { " •" } else { "" };
                let item = ACTIONS
                    .iter()
                    .find(|item| item.0 == action)
                    .unwrap_or(&ACTIONS[0]);
                let label = format!("{} · {}{mark}", l.pick(ru, en), l.pick(item.1, item.2));
                rows.push(vec![self.go(&label, &format!("forward:{kind}"))]);
            }
            rows.push(self.footer("spam"));
            let text = format!("{}\n\n{}\n\n<b>{}</b>", self.header(l.pick("📨 Пересылки","📨 Forwarding")),
                l.pick("Выберите общее действие или настройте каждый источник отдельно. Точкой отмечены источники со своими настройками.",
                "Choose a default action or configure each source separately. A dot marks a source with custom settings."),
                l.pick("Общее действие", "Default action"));
            return Some(screen(&text, rows));
        }
        let kind = page.strip_prefix("forward:")?;
        let header = self.header(title(kind, l)?);
        let key = format!("forward:{kind}");
        let (active, remove) = policy(cfg, kind);
        let mut rows = self.choices(&key, ACTIONS, &json!(active));
        if !matches!(active, "off" | "delete") {
            let mark = if remove { "✅" } else { "❌" };
            rows.push(vec![self.btn(
                "t",
                &format!("{mark} {}", l.pick("Удалять сообщение", "Delete message")),
                &format!("{key}.remove"),
            )]);
        }
        rows.push(vec![self.btn(
            "t",
            l.pick("↺ Вернуть общие настройки", "↺ Restore defaults"),
            &format!("{key}.reset"),
        )]);
        rows.push(self.footer("action_forward"));
        let inherited = if cfg["forwardRules"][kind]["action"].is_null() {
            l.pick(
                "Действует общее правило для пересылок.",
                "The default forwarding action applies.",
            )
        } else {
            l.pick(
                "Для этого источника задано отдельное действие.",
                "This source has its own action.",
            )
        };
        let hint = if kind == "user" {
            l.pick(
                "\n\nСюда же относятся пересылки со скрытым именем автора.",
                "\n\nThis includes forwards with a hidden sender.",
            )
        } else {
            ""
        };
        Some(screen(&format!("{header}\n\n{inherited}{hint}"), rows))
    }
}

pub(super) fn change(cfg: &Value, key: &str) -> Option<(Value, String)> {
    let (kind, action) = key.strip_prefix("forward:")?.split_once('.')?;
    title(kind, Lang(false))?;
    let scope = format!("forward:{kind}");
    let mut out = cfg.clone();
    if !cfg.is_object()
        || ![
            &cfg["forwardRules"],
            &cfg["forwardRules"][kind],
            &cfg["penalties"],
        ]
        .iter()
        .all(|v| v.is_null() || v.is_object())
    {
        return None;
    }
    match action {
        "reset" => {
            out["forwardRules"][kind] = Value::Null;
            out["penalties"][&scope] = Value::Null;
        }
        "remove" if !matches!(policy(cfg, kind).0, "off" | "delete") => {
            out["forwardRules"][kind]["delete"] = json!(!policy(cfg, kind).1);
        }
        _ if ACTIONS.iter().any(|item| item.0 == action) => {
            out["forwardRules"][kind]["action"] = json!(action);
        }
        _ => return None,
    }
    Some((out, scope))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::evaluate, settings};

    fn hit(cfg: &Value, message: Value) -> Value {
        evaluate(&json!({"message":message, "config":cfg}))
    }

    #[test]
    fn source_is_taken_from_telegram_origin_even_when_the_sender_looks_like_a_bot() {
        let cfg = json!({"forward":"delete","forwardRules":{
            "user":{"action":"off"}, "group":{"action":"kick"},
            "channel":{"action":"warn","delete":false}, "bot":{"action":"mute"}
        }});
        for (source, action) in [
            (
                json!({"type":"user","sender_user":{"is_bot":true}}),
                json!("mute"),
            ),
            (
                json!({"type":"user","sender_user":{"is_bot":false}}),
                Value::Null,
            ),
            (
                json!({"type":"hidden_user","sender_user_name":"NewsBot"}),
                Value::Null,
            ),
            (json!({"type":"channel"}), json!("warn")),
            (
                json!({"type":"chat","sender_chat":{"type":"channel"}}),
                json!("warn"),
            ),
            (
                json!({"type":"chat","sender_chat":{"type":"group"}}),
                json!("kick"),
            ),
            (
                json!({"type":"chat","sender_chat":{"type":"supergroup"}}),
                json!("kick"),
            ),
            (json!({"type":"chat","sender_chat":{}}), json!("delete")),
            (json!({"type":"other"}), json!("delete")),
        ] {
            let found = hit(
                &cfg,
                json!({"forward_origin":source,"from":{"is_bot":true},"text":"текст"}),
            );
            assert_eq!(found["action"], action, "{source}");
            if action == "warn" {
                assert_eq!(found["delete"], false);
            }
        }
        assert!(hit(&cfg, json!({"from":{"is_bot":true},"via_bot":{"id":15}})).is_null());
        assert_eq!(hit(&cfg, json!({"forward_date":120}))["action"], "delete");
        assert_eq!(
            hit(&cfg, json!({"forward_from":{"is_bot":true}}))["action"],
            "mute"
        );
        assert_eq!(
            hit(&cfg, json!({"forward_from_chat":{"type":"channel"}}))["action"],
            "warn"
        );
        assert!(hit(&cfg, json!({"forward_sender_name":"name"})).is_null());
    }

    #[test]
    fn a_reset_restores_inheritance_and_a_stronger_rule_uses_its_own_duration() {
        let original = json!({"forward":"warn","keepMessages":true,"penalties":{
            "forward":{"warn":180,"reason":"Общая"},"links":{"ban":3600}},"links":"ban"});
        let mut cfg = original.clone();
        for (key, input) in [
            ("forward:channel.mute", None),
            ("forward:channel.remove", None),
            ("period:forward:channel:mute", Some("10м")),
            ("period:forward:channel:reason", Some("Реклама")),
            ("period:forward:channel:silent", None),
        ] {
            cfg = settings::change(&cfg, key, input).unwrap().0;
        }
        let mut msg = json!({"forward_origin":{"type":"channel"}});
        let channel = hit(&cfg, msg.clone());
        assert_eq!(
            channel,
            json!({"action":"mute","delete":true,"rule":"forward","seconds":600,"silent":true,"reason":"Реклама"})
        );
        msg["text"] = json!("https://example.org");
        let link = hit(&cfg, msg.clone());
        assert_eq!(link["seconds"], 3600);
        assert_eq!(link["rule"], "links");
        assert_eq!(link["silent"], false);
        assert_eq!(link["delete"], true);
        msg["text"] = json!("новость");
        let (reset, page) = settings::change(&cfg, "forward:channel.reset", None).unwrap();
        assert_eq!(page, "forward:channel");
        assert_eq!(hit(&reset, msg.clone()), hit(&original, msg.clone()));
        assert_eq!(hit(&reset, msg)["seconds"], 180);
        assert!(!has_overrides(&reset));
        for key in [
            "forward:unknown.reset",
            "forward:user.owner",
            "forward:group.remove",
            "period:forward:other:silent",
        ] {
            assert!(settings::change(&json!({}), key, None).is_err(), "{key}");
        }
    }
}
