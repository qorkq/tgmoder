//! Project group rules into text and explicitly allowed HTTPS links. Telegram
//! file IDs, user objects, callback data and the bot token stay out of the page.
use crate::{
    app::{num, text},
    rich_text::{self, RichText},
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) const MISSING: &str = "В мини-приложении пока нечего показать. Добавьте текст правил или кнопку с HTTPS-ссылкой. Без них страж оставит заявку администраторам.";

pub(crate) struct Rules {
    pub body: String,
    pub links: Vec<Value>,
}

fn https(raw: &str) -> Option<String> {
    if raw.len() > 2048
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let url = reqwest::Url::parse(raw).ok()?;
    (raw.get(..8)?.eq_ignore_ascii_case("https://")
        && url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
}

fn readable(body: &str) -> bool {
    body.chars().any(|c| !c.is_whitespace() && !c.is_control() &&
        !matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
}

pub(crate) fn build(cfg: &Value, user: &Value, group: &Value) -> Option<Rules> {
    let custom = text(&cfg["guardWebRules"]).trim();
    let mut rich = if !custom.is_empty() {
        RichText::from(custom).expand(user, group)
    } else {
        rich_text::configured(cfg, "rules", user, group)
    };
    if let Some(article) = rich.article.take() {
        let post = json!({"rich_message":article});
        let projected = tgmoderator::article::projected(&post);
        rich = RichText::stored(text(&projected["text"]), &projected["entities"]);
    }
    if rich.body.encode_utf16().count() > 16_384 {
        return None;
    }
    let mut links = vec![];
    let mut urls = BTreeSet::new();
    let mut add = |title: &str, raw: &str| {
        let Some(url) = https(raw) else {
            return;
        };
        let label = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if !label.is_empty() && urls.insert(url.clone()) {
            links.push(json!({"text":label.chars().take(128).collect::<String>(),"url":url}));
        }
    };
    let units: Vec<u16> = rich.body.encode_utf16().collect();
    for entity in &rich.entities {
        if entity["type"] != "text_link" {
            continue;
        }
        let start = num(&entity["offset"]) as usize;
        let end = start.saturating_add(num(&entity["length"]) as usize);
        if let Some(label) = units
            .get(start..end)
            .and_then(|u| String::from_utf16(u).ok())
        {
            add(&label, text(&entity["url"]));
        }
    }
    for row in cfg["buttons"]["rules"].as_array().into_iter().flatten() {
        for button in row.as_array().into_iter().flatten() {
            add(text(&button["text"]), text(&button["url"]));
        }
    }
    if links.len() > 100 {
        return None;
    }
    let body = if readable(&rich.body) {
        rich.body
    } else if !links.is_empty() {
        "Откройте правила по ссылке перед подтверждением.".into()
    } else {
        return None;
    };
    Some(Rules { body, links })
}

pub(crate) fn ready(cfg: &Value) -> bool {
    build(cfg, &Value::Null, &Value::Null).is_some()
}

pub(crate) fn telegram_ready(cfg: &Value) -> bool {
    let rules = rich_text::configured(cfg, "rules", &Value::Null, &Value::Null);
    readable(&rules.body)
        || rules.article.is_some()
        || !text(&cfg["attachments"]["rules"]["file_id"])
            .trim()
            .is_empty()
        || cfg["buttons"]["rules"].as_array().is_some_and(|r| {
            r.iter()
                .any(|row| row.as_array().is_some_and(|items| !items.is_empty()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rule_links_are_labelled_and_no_internal_data_is_projected() {
        let cfg = json!({"rules":"🌐 {NAME} — устав", "formatting":{"rules":[
        {"type":"text_link","url":"https://example.org/rules","offset":12,"length":5}]},
        "attachments":{"rules":{"type":"document","file_id":"internal-file"}},
        "buttons":{"rules":[[
            {"text":"Копия","url":"https://example.org/rules"},
            {"text":"Новичкам","url":"https://example.org/starter","callback_data":"private-data"},
            {"text":"HTTP","url":"http://example.org"},
            {"text":"Другое","url":"javascript:alert(1)"},
            {"text":"Логин","url":"https://u:pass@example.org"}
        ]]}});
        let result = build(&cfg, &json!({"first_name":"😀 Анна"}), &Value::Null).unwrap();
        assert_eq!(result.body, "🌐 😀 Анна — устав");
        assert_eq!(
            result.links,
            json!([{"text":"устав","url":"https://example.org/rules"},
            {"text":"Новичкам","url":"https://example.org/starter"}])
            .as_array()
            .unwrap()
            .clone()
        );
    }

    #[test]
    fn media_only_rules_need_a_web_version_or_link() {
        let mut cfg = json!({"attachments":{"rules":{"type":"photo","file_id":"photo"}}});
        assert!(!ready(&cfg));
        cfg["rules"] = json!("<protected>\n\u{200b}");
        assert!(!ready(&cfg));
        cfg["rules"] = json!("📰 Статья");
        cfg["formatting"] =
            json!({"rules":{"article":{"blocks":[{"type":"photo","photo":{"media":"file"}}]}}});
        assert!(!ready(&cfg));
        cfg["guardWebRules"] = json!("Без рекламы в {GROUPNAME}.");
        assert_eq!(
            build(&cfg, &Value::Null, &json!({"title":"Лес"}))
                .unwrap()
                .body,
            "Без рекламы в Лес."
        );
        cfg["guardWebRules"] = Value::Null;
        cfg["buttons"] = json!({"rules":[[{"text":"Читать","url":"https://example.org/rules"}]]});
        let rules = build(&cfg, &Value::Null, &Value::Null).unwrap();
        assert_eq!(rules.links.len(), 1);
        assert!(rules.body.contains("ссылке"));
    }
}
