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

/// Telegram reports the chat that contains an external reply separately from
/// the author. A user's post in another supergroup is a group quote. Private
/// replies only carry the origin. A different topic is local to this group.
#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
    pub kind: &'static str,
    pub chat: Option<&'a Value>,
}

fn chat_source(chat: &Value) -> Option<Source<'_>> {
    let kind = chat_kind(chat);
    (!kind.is_empty()).then_some(Source {
        kind,
        chat: Some(chat),
    })
}

fn original(source: &Value) -> Option<Source<'_>> {
    let kind = match source["type"].as_str()? {
        "channel" => {
            return Some(Source {
                kind: "channel",
                chat: Some(&source["chat"]),
            });
        }
        "chat" => return chat_source(&source["sender_chat"]),
        "user" => user_kind(&source["sender_user"]),
        "hidden_user" => "user",
        _ => return None,
    };
    Some(Source { kind, chat: None })
}

const UNKNOWN: Source<'static> = Source {
    kind: "",
    chat: None,
};

pub(crate) fn quote_source(msg: &Value) -> Option<Source<'_>> {
    let reply = &msg["external_reply"];
    if !reply.is_object()
        || reply["chat"]["id"]
            .as_i64()
            .is_some_and(|id| msg["chat"]["id"] == id)
    {
        return None;
    }
    Some(
        chat_source(&reply["chat"])
            .or_else(|| original(&reply["origin"]))
            .unwrap_or(UNKNOWN),
    )
}

/// Missing or future metadata still counts as a forward but never grants
/// an exception based on a fallback field of a different origin.
pub(crate) fn origin(msg: &Value) -> Option<Source<'_>> {
    if !msg["forward_origin"].is_null() {
        return Some(original(&msg["forward_origin"]).unwrap_or(UNKNOWN));
    }
    if msg["forward_from_chat"].is_object() {
        return Some(chat_source(&msg["forward_from_chat"]).unwrap_or(UNKNOWN));
    }
    let kind = if msg["forward_from"].is_object() {
        user_kind(&msg["forward_from"])
    } else if msg["forward_sender_name"].is_string() {
        "user"
    } else if !msg["forward_date"].is_null() {
        ""
    } else {
        return None;
    };
    Some(Source { kind, chat: None })
}

pub fn is_forwarded(m: &Value) -> bool {
    origin(m).is_some()
}

pub fn source_chat(message: &Value) -> Option<&Value> {
    origin(message)?.verified_chat()
}

pub fn channel_source(message: &Value) -> Option<&Value> {
    source_chat(message).filter(|c| c["type"] == "channel")
}

impl<'a> Source<'a> {
    fn verified_chat(self) -> Option<&'a Value> {
        let c = self.chat?;
        let id = c["id"].as_i64()?;
        (self.kind == chat_kind(c) && (-9_007_199_254_740_991..0).contains(&id)).then_some(c)
    }

    pub(crate) fn trusted(self, cfg: &Value, rule: &str) -> bool {
        let Some(c) = self.verified_chat() else {
            return false;
        };
        if cfg["sharedTelegram"] == true
            && self.kind == "channel"
            && crate::link_policy::SHARED
                .iter()
                .any(|&(id, _)| c["id"] == id)
        {
            return true;
        }
        let list = if rule == "quote" {
            "trustedQuotes"
        } else {
            "trustedForwards"
        };
        let record = &cfg[list][c["id"].to_string()];
        // Before per-source exceptions were introduced only channels could be
        // added. Never apply one of those records to a different chat type.
        record["revision"].is_string() && record["kind"].as_str().unwrap_or("channel") == self.kind
    }
}

fn table(rule: &str) -> &'static str {
    if rule == "quote" {
        "quoteRules"
    } else {
        "forwardRules"
    }
}

pub(crate) fn policy<'a>(cfg: &'a Value, rule: &str, kind: &str) -> (&'a str, bool) {
    let policy = &cfg[table(rule)][kind];
    let action = policy["action"]
        .as_str()
        .or_else(|| cfg[rule].as_str())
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

pub(super) fn penalty_info(rule: &str, kind: &str, l: Lang) -> Option<(String, String)> {
    let name = title(kind, l)?;
    let parent = match rule {
        "forward" => l.pick("Пересылки", "Forwards"),
        "quote" => l.pick("Цитаты", "Quotes"),
        _ => return None,
    };
    Some((format!("{parent} · {name}"), format!("{rule}:{kind}")))
}

fn custom(cfg: &Value, rule: &str, kind: &str) -> bool {
    cfg[table(rule)][kind].is_object() || cfg["penalties"][format!("{rule}:{kind}")].is_object()
}

pub(super) fn has_overrides(cfg: &Value, rule: &str) -> bool {
    matches!(rule, "forward" | "quote") && SOURCES.iter().any(|item| custom(cfg, rule, item.0))
}

impl Menu<'_> {
    pub(super) fn forwarding(&self, page: &str) -> Option<Value> {
        let l = self.lang;
        let cfg = self.config;
        if let Some(rule @ ("quote" | "forward")) = page.strip_prefix("action_") {
            let quotes = rule == "quote";
            let general = cfg[rule].as_str().unwrap_or("off");
            let mut rows = self.choices(rule, ACTIONS, &json!(general));
            let (header, explanation) = if quotes {
                (l.pick("💬 Цитаты","💬 Quotes"), l.pick(
                 "Для ответов из других чатов выберите общее действие или настройте источники по отдельности. Для цитат внутри группы и оформления текста можно включить общее правило ниже.",
                 "Set a default for replies from other chats or choose an action for each source. The last two switches extend the default to local quotes and block formatting."))
            } else {
                (l.pick("↪ Пересылки","↪ Forwards"), l.pick(
                "Выберите общее действие для пересылок. Для каждого источника можно задать своё правило. Пересылка от анонимного администратора учитывается как сообщение из группы.",
                "Choose a default for forwards or give each source its own rule. An anonymous admin's post counts as a group forward."))
            };
            for &(kind, ru, en) in SOURCES {
                let (action, delete) = policy(cfg, rule, kind);
                let a = ACTIONS
                    .iter()
                    .find(|item| item.0 == action)
                    .unwrap_or(&ACTIONS[0]);
                let dot = if custom(cfg, rule, kind) { " •" } else { "" };
                let bin = if delete && action != "delete" {
                    " 🗑"
                } else {
                    ""
                };
                let label = format!("{} · {}{bin}{dot}", l.pick(ru, en), l.pick(a.1, a.2));
                rows.push(vec![self.go(&label, &format!("{rule}:{kind}"))]);
            }
            let mut body = format!("{}\n\n{explanation}", self.header(header));
            if has_overrides(cfg, rule) {
                body.push_str(l.pick(
                    "\n\n• У этого источника своё правило.",
                    "\n\n• This source has a custom rule.",
                ));
            }
            if quotes {
                for f in super::FIELDS.iter().filter(|item| item.page == page) {
                    self.field_rows(f, false, &mut body, &mut rows);
                }
            }
            body.push_str(l.pick("\n\n<b>Общее действие</b>", "\n\n<b>Default action</b>"));
            rows.push(self.footer("spam"));
            return Some(screen(&body, rows));
        }
        let (rule @ ("quote" | "forward"), kind) = page.split_once(':')? else {
            return None;
        };
        let (title, key) = penalty_info(rule, kind, l)?;
        let header = self.header(&title);
        let (active, remove) = policy(cfg, rule, kind);
        let mut rows = Vec::new();
        let without = matches!(active, "off" | "delete");
        let choices: Vec<_> = ACTIONS
            .iter()
            .filter(|a| a.0 != "delete")
            .map(|&(action, ru, en)| {
                let label = if action == "off" {
                    l.pick("Без наказания", "No penalty")
                } else {
                    l.pick(ru, en)
                };
                let selected = if action == "off" {
                    without
                } else {
                    active == action
                };
                super::content_panels::mark(
                    self.btn("t", label, &format!("{key}.set_{action}")),
                    selected,
                )
            })
            .collect();
        rows.extend(choices.chunks(2).map(|r| r.to_vec()));
        let mark = if remove { "✓" } else { "○" };
        rows.push(vec![self.btn(
            "t",
            &format!("{mark} {}", l.pick("Удалять сообщение", "Remove message")),
            &format!("{key}.toggle"),
        )]);
        rows.push(vec![self.btn(
            "t",
            l.pick("↺ Вернуть общее правило", "↺ Restore default"),
            &format!("{key}.reset"),
        )]);
        rows.push(self.footer(&format!("action_{rule}")));
        let inherited = if cfg[table(rule)][kind]["action"].is_null() {
            l.pick("Действует общее правило.", "The default action applies.")
        } else {
            l.pick(
                "Для этого источника выбрано отдельное действие.",
                "This source has its own action.",
            )
        };
        let hint=match kind {
            "user"=>l.pick("\n\nСкрытый автор тоже считается пользователем.","\n\nHidden senders count as users."),
            "group" if rule=="quote"=>l.pick("\n\nЕсли в ответе видна исходная группа, я учитываю её, даже когда сообщение написал обычный участник.","\n\nWhen a reply identifies a source group, its rule applies even to messages by individual members."),
            _=>"",
        };
        Some(screen(&format!("{header}\n\n{inherited}{hint}"), rows))
    }
}

pub(super) fn change(cfg: &Value, key: &str) -> Option<(Value, String)> {
    let (scope, operation) = key.rsplit_once('.')?;
    let (rule @ ("forward" | "quote"), kind) = scope.split_once(':')? else {
        return None;
    };
    title(kind, Lang(false))?;
    let field = table(rule);
    if !cfg.is_object()
        || ![&cfg[field], &cfg[field][kind], &cfg["penalties"]]
            .iter()
            .all(|v| v.is_null() || v.is_object())
    {
        return None;
    }
    let mut out = cfg.clone();
    let (current, remove) = policy(cfg, rule, kind);
    match operation {
        "reset" => {
            out[field][kind] = Value::Null;
            out["penalties"][scope] = Value::Null;
        }
        "toggle" => {
            if matches!(current, "off" | "delete") {
                out[field][kind]["action"] = json!(if remove { "off" } else { "delete" });
            }
            out[field][kind]["delete"] = json!(!remove);
        }
        // Keep old inline keyboards usable.
        "remove" if !matches!(current, "off" | "delete") => {
            out[field][kind]["delete"] = json!(!remove);
        }
        op if op.starts_with("set_") => {
            let value = op.strip_prefix("set_")?;
            if !ACTIONS
                .iter()
                .any(|item| item.0 == value && value != "delete")
            {
                return None;
            }
            out[field][kind]["action"] = json!(if value == "off" && remove {
                "delete"
            } else {
                value
            });
            out[field][kind]["delete"] = json!(remove);
        }
        action if ACTIONS.iter().any(|item| item.0 == action) => {
            out[field][kind]["action"] = json!(action);
        }
        _ => return None,
    }
    Some((out, scope.to_string()))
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
        assert!(!has_overrides(&reset, "forward"));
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

#[cfg(test)]
mod replies {
    use super::*;
    use crate::{engine::evaluate, settings};

    fn hit(cfg: &Value, reply: Value) -> Value {
        evaluate(
            &json!({"config":cfg, "message":{"chat":{"id":-111},"external_reply":reply, "quote":{"text":"из статьи"}}}),
        )
    }

    #[test]
    fn replies_prioritise_the_quoted_chat_and_never_treat_another_topic_as_external() {
        let cfg = json!({"quote":"delete","quoteLocal":false,"quoteRules":{
            "channel":{"action":"warn","delete":false},"bot":{"action":"kick"},
            "group":{"action":"mute"},"user":{"action":"off"}}});
        for (src, expected) in [
            (
                json!({"type":"user","sender_user":{"is_bot":true}}),
                json!("kick"),
            ),
            (
                json!({"type":"hidden_user","sender_user_name":"NewsBot"}),
                Value::Null,
            ),
            (
                json!({"type":"user","sender_user":{"is_bot":false}}),
                Value::Null,
            ),
            (
                json!({"type":"chat","sender_chat":{"type":"channel","id":-14}}),
                json!("warn"),
            ),
            (
                json!({"type":"channel","chat":{"id":-14,"type":"channel"}}),
                json!("warn"),
            ),
            (
                json!({"type":"chat","sender_chat":{"type":"supergroup","id":-21}}),
                json!("mute"),
            ),
            (json!({"type":"future_origin"}), json!("delete")),
        ] {
            assert_eq!(
                hit(&cfg, json!({"origin":src}))["action"],
                expected,
                "{src}"
            );
            for (id, kind, action) in [
                (-111, "supergroup", Value::Null),
                (-22, "supergroup", json!("mute")),
                (-33, "channel", json!("warn")),
            ] {
                assert_eq!(
                    hit(&cfg, json!({"origin":src,"chat":{"type":kind,"id":id}}))["action"],
                    action
                );
            }
        }
        let cfg = json!({"quoteRules":{"channel":{"action":"ban"}}});
        assert_eq!(
            hit(&cfg, json!({"origin":{"type":"channel"}}))["action"],
            "ban"
        );
    }
    #[test]
    fn reply_controls_handle_delete_only_and_restore_scope_inheritance() {
        let mut cfg = settings::defaults();
        let reply = json!({"origin":{"type":"user","sender_user":{"is_bot":true}}});
        for (action, expect, delete) in [
            ("toggle", json!("delete"), json!(true)),
            ("set_mute", json!("mute"), json!(true)),
            ("toggle", json!("mute"), json!(false)),
            ("set_off", Value::Null, Value::Null),
            ("set_ban", json!("ban"), json!(false)),
        ] {
            let (next, page) =
                settings::change(&cfg, &format!("quote:bot.{action}"), None).unwrap();
            assert_eq!(page, "quote:bot");
            cfg = next;
            let h = hit(&cfg, reply.clone());
            assert_eq!(h["action"], expect);
            assert_eq!(h["delete"], delete);
        }
        for (key, input) in [
            ("period:quote:bot:ban", Some("2ч")),
            ("period:quote:bot:reason", Some("Реклама от бота")),
            ("period:quote:bot:silent", None),
        ] {
            cfg = settings::change(&cfg, key, input).unwrap().0;
        }
        let h = hit(&cfg, reply.clone());
        assert_eq!(h["reason"], "Реклама от бота");
        assert_eq!(h["seconds"], 7200);
        assert_eq!(h["silent"], true);
        assert!(has_overrides(&cfg, "quote"));
        assert!(!has_overrides(&cfg, "forward"));
        let (cfg, _) = settings::change(&cfg, "quote:bot.reset", None).unwrap();
        assert!(!has_overrides(&cfg, "quote"));
        assert!(hit(&cfg, reply).is_null());
        for key in [
            "quote:unknown.toggle",
            "quote:bot.set_admin",
            "quote:group.set_delete",
            "quote:channel.grant",
            "period:quote:bad:mute",
            "unknown:bot.set_warn",
        ] {
            assert!(settings::change(&cfg, key, None).is_err(), "{key}");
        }
    }

    #[test]
    fn exceptions_are_scoped_by_origin_id_chat_type_and_rule() {
        let mut input = json!({"config":{
            "trustedQuotes":{"-77":{"kind":"group","revision":"a"}},
            "trustedForwards":{"-99":{"revision":"b"}},
            "quote":"warn","quoteLocal":true,"quoteFormatting":true,"links":"ban","forward":"mute",
            "quoteRules":{"group":{"action":"kick"}},
            "penalties":{"quote:group":{"reason":"Другая группа"},"quote":{"reason":"Цитирование"},"links":{"reason":"Ссылка"}}
        },"message":{"chat":{"id":-111},"quote":{"text":"текст"},"external_reply":{
            "chat":{"id":-77,"type":"supergroup"},"origin":{"type":"user","sender_user":{"is_bot":false}}}}});
        assert!(evaluate(&input).is_null());
        input["message"]["entities"] = json!([{"type":"blockquote","offset":0,"length":1}]);
        input["message"]["text"] = json!("1");
        assert_eq!(evaluate(&input)["reason"], "Цитирование");
        input["message"]["entities"] = Value::Null;
        input["message"]["external_reply"]["chat"]["id"] = json!(-78);
        assert_eq!(evaluate(&input)["reason"], "Другая группа");
        input["message"]["text"] = json!("example.org");
        assert_eq!(evaluate(&input)["reason"], "Ссылка");
        input["message"]["text"] = json!("ok");
        input["message"]["external_reply"]["chat"] = json!({"id":-99,"type":"channel"});
        assert_eq!(evaluate(&input)["action"], "warn");
        input["message"]["external_reply"]["chat"]["id"] = json!(-77);
        assert_eq!(evaluate(&input)["action"], "warn");
        input["message"]["external_reply"]["chat"]["type"] = json!("supergroup");
        input["message"]["forward_origin"] =
            json!({"type":"chat","sender_chat":{"id":-77,"type":"supergroup"}});
        assert_eq!(evaluate(&input)["action"], "mute");
        input["message"]["forward_origin"] = Value::Null;
        input["message"]["external_reply"]["chat"] =
            json!({"id":crate::link_policy::SHARED[0].0,"type":"channel"});
        assert_eq!(evaluate(&input)["action"], "warn");
        input["config"]["sharedTelegram"] = json!(true);
        assert!(evaluate(&input).is_null());
    }
}
