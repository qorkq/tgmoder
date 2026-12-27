//! Convert a received RichMessage to reusable InputRichMessage blocks.
//! Keep Telegram file IDs and visible formatting, never another bot's actions.
use crate::app::text;
use serde_json::{Value, json};
use std::borrow::Cow;

const UNSUPPORTED: &str =
    "В статье есть кнопка другого бота. Оставьте только обычные кнопки со ссылками HTTPS.";
const INVALID: &str =
    "Не удалось прочитать статью. Пришлите её ещё раз или отправьте обычный текст.";

pub(crate) struct Saved {
    pub body: String,
    pub formatting: Value,
}

pub(crate) fn capture(message: &Value) -> Result<Saved, String> {
    if message["has_protected_content"] == true {
        return Err("Эта статья защищена от копирования.".into());
    }
    let source = &message["rich_message"];
    if !source["blocks"]
        .as_array()
        .is_some_and(|b| (1..=500).contains(&b.len()))
    {
        return Err(INVALID.into());
    }
    let mut post = json!({"blocks":source["blocks"]});
    if source["is_rtl"] == true {
        post["is_rtl"] = json!(true);
    }
    prepare(&mut post, 0)?;
    if post.to_string().len() > 1024 * 1024 {
        return Err("Статья слишком большая для шаблона.".into());
    }
    let view = tgmoderator::article::projected(message);
    let s = text(&view["text"]).trim();
    let body = if s.is_empty() {
        "📰 Статья".into()
    } else {
        s.to_owned()
    };
    Ok(Saved {
        body,
        formatting: json!({"article":post}),
    })
}

fn button(b: &mut Value) -> Result<(), String> {
    let raw = text(&b["url"]);
    let safe = reqwest::Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
    });
    if !safe || !b["text"].is_string() && !b["text"].is_object() && !b["text"].is_array() {
        return Err(UNSUPPORTED.into());
    }
    let mut clean = json!({"url":raw,"text":b["text"]});
    if matches!(text(&b["style"]), "primary" | "success" | "danger") {
        clean["style"] = b["style"].clone();
    }
    *b = clean;
    Ok(())
}

fn prepare(node: &mut Value, depth: usize) -> Result<(), String> {
    if depth > 64 {
        return Err(INVALID.into());
    }
    match node {
        Value::Array(children) => {
            for v in children {
                prepare(v, depth + 1)?;
            }
        }
        Value::Object(map) => {
            let ty = map
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match ty.as_str() {
                "photo" | "animation" | "video" | "audio" | "voice_note" | "document" => {
                    let src = map.get(&ty).ok_or(INVALID)?;
                    let file = if ty == "photo" {
                        src.as_array()
                            .into_iter()
                            .flatten()
                            .rev()
                            .find(|f| f["file_id"].is_string())
                            .ok_or(INVALID)?
                    } else {
                        src
                    };
                    let file_id = text(&file["file_id"]);
                    if file_id.is_empty()
                        || file_id.len() > 1024
                        || file_id.contains([':', '/', '\\'])
                        || file_id.chars().any(char::is_whitespace)
                    {
                        return Err("В статье есть недоступный медиафайл.".into());
                    }
                    let mut media = json!({"type":ty,"media":file_id});
                    if map.remove("has_spoiler") == Some(json!(true))
                        && matches!(ty.as_str(), "photo" | "animation" | "video")
                    {
                        media["has_spoiler"] = json!(true);
                    }
                    map.insert(ty.clone(), media);
                }
                "button" => button(map.get_mut("button").ok_or(UNSUPPORTED)?)?,
                "buttons" => {
                    for b in map
                        .get_mut("buttons")
                        .and_then(Value::as_array_mut)
                        .ok_or(INVALID)?
                    {
                        button(b)?;
                    }
                }
                "text_mention" => {
                    // Only retain the destination and label. A User object can
                    // carry unrelated profile data that a template never needs.
                    let uid = map
                        .get("user")
                        .and_then(|u| u["id"].as_i64())
                        .filter(|n| *n > 0)
                        .ok_or(INVALID)?;
                    map.remove("user");
                    map.insert("type".into(), json!("url"));
                    map.insert("url".into(), json!(format!("tg://user?id={uid}")));
                }
                _ => {}
            }
            if map.contains_key("blocks") {
                map.remove("label");
            }
            for (field, child) in map.iter_mut() {
                if matches!(
                    field.as_str(),
                    "text"
                        | "credit"
                        | "caption"
                        | "summary"
                        | "items"
                        | "blocks"
                        | "cells"
                        | "buttons"
                        | "button"
                ) {
                    prepare(child, depth + 1)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn expand(node: &mut Value, user: &Value, chat: &Value) -> bool {
    let mut protected = false;
    replace_text(node, user, chat, false, false, &mut protected);
    protected
}

// Substitute only visible text. Do not interpolate a URL, file ID, language,
// formula, anchor or metadata, and never parse the substituted value as HTML.
fn replace_text(
    node: &mut Value,
    user: &Value,
    chat: &Value,
    visible: bool,
    plain: bool,
    protected: &mut bool,
) {
    match node {
        Value::String(s) if visible && s.contains(['{', '<']) => {
            let mut pieces = vec![];
            let mut from = 0;
            let mut as_text = String::new();
            for token in crate::rich_text::TOKENS.find_iter(s) {
                let Some(v) = crate::rich_text::replace(token.as_str(), user, chat) else {
                    continue;
                };
                *protected |= token.as_str().starts_with('<');
                as_text.push_str(&s[from..token.start()]);
                if !plain
                    && token.as_str().eq_ignore_ascii_case("{mention}")
                    && user["id"].as_i64().is_some_and(|id| id > 0)
                    && !v.is_empty()
                {
                    if !as_text.is_empty() {
                        pieces.push(Value::String(std::mem::take(&mut as_text)));
                    }
                    pieces.push(
                        json!({"type":"url","url":format!("tg://user?id={}",user["id"]),"text":v}),
                    );
                } else {
                    as_text.push_str(&v);
                }
                from = token.end();
            }
            if from == 0 {
                return;
            }
            as_text.push_str(&s[from..]);
            if pieces.is_empty() {
                *s = as_text;
            } else {
                if !as_text.is_empty() {
                    pieces.push(Value::String(as_text));
                }
                *node = if pieces.len() == 1 {
                    pieces.pop().unwrap()
                } else {
                    Value::Array(pieces)
                };
            }
        }
        Value::Array(nodes) => {
            // Authors often put the directive in a paragraph of its own.
            // Remove just that paragraph, without disturbing blank lines,
            // anchors or user-supplied values that merely look like a tag.
            if !visible {
                nodes.retain(|child| {
                    let directive = child["type"] == "paragraph"
                        && child["anchor"].is_null()
                        && text(&child["text"])
                            .trim()
                            .eq_ignore_ascii_case("<protected>");
                    *protected |= directive;
                    !directive
                });
            }
            for child in nodes.iter_mut() {
                replace_text(child, user, chat, visible, plain, protected);
            }
            if visible && nodes.iter().any(Value::is_array) {
                *nodes = std::mem::take(nodes)
                    .into_iter()
                    .flat_map(|v| match v {
                        Value::Array(items) => items,
                        other => vec![other],
                    })
                    .collect();
            }
        }
        Value::Object(map) => {
            let plain = plain
                || matches!(
                    map.get("type").and_then(Value::as_str),
                    Some(
                        "url"
                            | "text_mention"
                            | "code"
                            | "pre"
                            | "buttons"
                            | "button"
                            | "bot_command"
                            | "mention"
                            | "anchor_link"
                            | "reference_link"
                    )
                );
            for (key, v) in map.iter_mut() {
                match key.as_str() {
                    "text" | "credit" | "summary" | "caption" => {
                        replace_text(v, user, chat, true, plain, protected)
                    }
                    "items" | "blocks" | "cells" | "button" | "buttons" => {
                        replace_text(v, user, chat, false, plain, protected)
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn preview(body: &str) -> Cow<'_, str> {
    if body.encode_utf16().count() <= 4096 {
        return Cow::Borrowed(body);
    }
    let mut units = 0;
    let mut result = body
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units < 4096
        })
        .collect::<String>();
    result.push('…');
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rich_media_keep_the_file_id_without_thumbnails_or_original_user_data() {
        let m = json!({"rich_message":{"is_rtl":true,"blocks":[
            {"type":"list","items":[{"label":"A","type":"A","blocks":[
                {"type":"paragraph","text":{"type":"text_mention","text":"Автор","user":{"id":45,"first_name":"не копировать"}}}
            ]}]},
            {"type":"photo","has_spoiler":true,"photo":[{"file_id":"sm"},{"file_id":"large","file_unique_id":"internal"}],"caption":{"text":"Фото {NAME}"}},
            {"type":"voice_note","voice_note":{"file_id":"snd","duration":5}},
            {"type":"video","video":{"file_id":"film","thumbnail":{"file_id":"cover"}}},
            {"type":"buttons","buttons":[{"text":"Подробнее","url":"https://example.org/{ID}","style":"primary"}]}
        ]}});
        let mut saved = capture(&m).unwrap().formatting["article"].clone();
        assert_eq!(saved["is_rtl"], true);
        assert!(saved["blocks"][0]["items"][0].get("label").is_none());
        assert_eq!(
            saved["blocks"][1]["photo"],
            json!({"type":"photo","media":"large","has_spoiler":true})
        );
        assert_eq!(saved["blocks"][2]["voice_note"]["media"], "snd");
        assert_eq!(saved["blocks"][3]["video"]["media"], "film");
        let s = saved.to_string();
        assert!(!s.contains("не копировать") && !s.contains("cover") && !s.contains("internal"));
        assert!(s.contains("tg://user?id=45"));
        expand(
            &mut saved,
            &json!({"id":10,"first_name":"<b> & {group}"}),
            &json!({"title":"Группа"}),
        );
        assert_eq!(saved["blocks"][1]["caption"]["text"], "Фото <b> & {group}");
        assert_eq!(
            saved["blocks"][4]["buttons"][0]["url"],
            "https://example.org/{ID}"
        );
    }

    #[test]
    fn do_not_republish_protected_articles_or_another_bots_buttons() {
        for button in [
            json!({"callback_data":"t:-100:foo"}),
            json!({"url":"javascript:x"}),
            json!({"login_url":{"url":"https://example.org"}}),
        ] {
            let mut action = button;
            action["text"] = json!("Открыть");
            for block in [
                json!({"type":"buttons","buttons":[action]}),
                json!({"type":"paragraph","text":{"type":"button","button":action}}),
            ] {
                assert!(capture(&json!({"rich_message":{"blocks":[block]}})).is_err());
            }
        }
        assert!(capture(&json!({"has_protected_content":true,"rich_message":{"blocks":[{"type":"paragraph","text":"Защищено"}]}})).is_err());
        assert!(capture(&json!({"rich_message":{"blocks":[{"type":"video","video":{"file_id":"https://example.org/x"}}]}})).is_err());
    }
}
