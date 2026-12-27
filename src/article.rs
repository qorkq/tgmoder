//! Project Telegram RichMessage blocks into visible text and Bot API entities.
//! Preserve the original boundaries between blocks, but concatenate inline spans
//! so that formatting in the middle of a word does not split it for moderation.
use serde_json::{Value, json};
use std::borrow::Cow;

#[derive(Default)]
struct Reader {
    body: String,
    units: usize,
    entities: Vec<Value>,
    media: Vec<Value>,
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn value(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

impl Reader {
    fn push(&mut self, s: &str) {
        self.body.push_str(s);
        self.units += s.encode_utf16().count();
    }

    fn line(&mut self) {
        if !self.body.is_empty() && !self.body.ends_with('\n') {
            self.push("\n");
        }
    }

    fn entity(&mut self, tag: &str, start: usize, link: &Value) {
        let mut e = json!({"type":tag,"offset":start,"length":self.units-start});
        if tag == "text_link" {
            if !link.is_string() {
                return;
            }
            e["url"] = link.clone();
        }
        if tag == "text_mention" {
            e["user"] = link.clone();
        }
        if tag == "custom_emoji" {
            e["custom_emoji_id"] = link.clone();
        }
        self.entities.push(e);
    }

    fn button(&mut self, button: &Value, depth: usize) {
        let at = self.units;
        self.inline(&button["text"], depth + 1);
        for link in [
            &button["url"],
            &button["web_app"]["url"],
            &button["login_url"]["url"],
        ] {
            self.entity("text_link", at, link);
        }
        if let Some(copy) = button["copy_text"]["text"].as_str() {
            self.line();
            self.push(copy);
        }
    }

    fn inline(&mut self, node: &Value, depth: usize) {
        if depth > 64 {
            return;
        }
        match node {
            Value::String(s) => self.push(s),
            Value::Array(children) => {
                for child in children {
                    self.inline(child, depth + 1);
                }
            }
            Value::Object(_) => {
                let at = self.units;
                let kind = value(&node["type"]);
                match kind {
                    "button" => self.button(&node["button"], depth + 1),
                    "mathematical_expression" => self.push(value(&node["expression"])),
                    "custom_emoji" => {
                        self.push(value(&node["alternative_text"]));
                        self.entity(kind, at, &node["custom_emoji_id"]);
                    }
                    _ => {
                        self.inline(&node["text"], depth + 1);
                        match kind {
                            "url" => self.entity("text_link", at, &node["url"]),
                            "text_mention" => self.entity(kind, at, &node["user"]),
                            "mention" | "bot_command" | "spoiler" => {
                                self.entity(kind, at, &Value::Null)
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn blocks(&mut self, blocks: &Value, depth: usize) {
        if depth > 64 {
            return;
        }
        for block in array(blocks) {
            self.line();
            let kind = value(&block["type"]);
            let at = self.units;
            self.inline(&block["summary"], depth);
            self.inline(&block["text"], depth);
            if kind == "mathematical_expression" {
                self.push(value(&block["expression"]));
            }
            for item in array(&block["items"]) {
                self.blocks(&item["blocks"], depth + 1);
            }
            if kind == "table" {
                self.inline(&block["caption"], depth);
                for row in array(&block["cells"]) {
                    for cell in array(row) {
                        self.line();
                        self.inline(&cell["text"], depth);
                    }
                }
            }
            self.blocks(&block["blocks"], depth + 1);
            if matches!(kind, "blockquote" | "expandable_blockquote" | "pullquote") {
                self.entity(
                    if kind == "pullquote" {
                        "blockquote"
                    } else {
                        kind
                    },
                    at,
                    &Value::Null,
                );
            }
            for row in array(&block["buttons"]) {
                for button in row
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(row))
                {
                    self.line();
                    self.button(button, depth);
                }
            }
            for label in [
                &block["credit"],
                &block["caption"]["text"],
                &block["caption"]["credit"],
            ] {
                if !label.is_null() {
                    self.line();
                    self.inline(label, depth);
                }
            }
            if matches!(
                kind,
                "photo" | "animation" | "video" | "document" | "audio" | "voice_note" | "map"
            ) {
                let (name, src) = match kind {
                    "voice_note" => ("voice", "voice_note"),
                    "map" => ("location", "location"),
                    k => (k, k),
                };
                if !block[src].is_null() {
                    self.media.push(
                        json!({name:block[src],"has_media_spoiler":block["has_spoiler"]==true}),
                    );
                }
            }
        }
    }
}

/// For content checks only. Never feed projected text to the command parser.
pub fn projected(message: &Value) -> Cow<'_, Value> {
    let blocks = &message["rich_message"]["blocks"];
    if !blocks.is_array() {
        return Cow::Borrowed(message);
    }
    let mut reader = Reader::default();
    reader.blocks(blocks, 0);
    let mut out = message.clone();
    out["rich_message"] = json!({});
    out["text"] = Value::String(reader.body.trim_end_matches('\n').to_owned());
    out["entities"] = Value::Array(reader.entities);
    out["article_media"] = Value::Array(reader.media);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_fragments_are_adjacent_and_nested_blocks_have_separate_lines() {
        let m = json!({"rich_message":{"blocks":[
            {"type":"heading","text":["👋 ",{"type":"bold","text":"пра"},"вила"]},
            {"type":"details","summary":"Подробности","blocks":[{"type":"list","items":[{"blocks":[{"type":"paragraph","text":{"type":"mention","text":"@test","username":"test"}}]}]}]},
            {"type":"table","cells":[[{"text":"Ячейка"},{"text":"Другая"}]]},
            {"type":"photo","photo":[{"file_id":"f"}],"has_spoiler":true,"caption":{"text":"Фото","credit":"Автор"}},
            {"type":"buttons","buttons":[[{"text":"Сайт","url":"https://example.org","callback_data":"невидимая строка"}]]}
        ]}});
        let p = projected(&m);
        assert_eq!(
            p["text"],
            "👋 правила\nПодробности\n@test\nЯчейка\nДругая\nФото\nАвтор\nСайт"
        );
        let entity = &p["entities"][0];
        assert_eq!(
            entity["offset"],
            "👋 правила\nПодробности\n".encode_utf16().count()
        );
        assert_eq!(entity["length"], 5);
        assert_eq!(p["entities"][1]["url"], "https://example.org");
        assert_eq!(p["article_media"][0]["has_media_spoiler"], true);
        assert!(m["text"].is_null());
        assert!(matches!(projected(&p), Cow::Borrowed(_)));
    }
}

#[cfg(test)]
mod moderation {
    use serde_json::json;
    #[test]
    fn one_article_can_trigger_multiple_filters_without_multiple_sanctions() {
        let message = json!({"rich_message":{"blocks":[
            {"type":"heading","text":{"type":"custom_emoji","alternative_text":"🛡","custom_emoji_id":"123"}},
            {"type":"blockquote","blocks":[{"type":"paragraph","text":[
                {"type":"text_mention","text":"А","user":{"id":1}},
                {"type":"text_mention","text":"Б","user":{"id":2}}, " ",
                {"type":"spoiler","text":"Скрытый текст"}]}]},
            {"type":"slideshow","blocks":[{"type":"video","video":{"file_id":"v"},"has_spoiler":true},
                {"type":"voice_note","voice_note":{"file_id":"x"}}]}]}});
        let run = |cfg| crate::engine::evaluate(&json!({"config":cfg,"message":message}));
        for kind in [
            "voice",
            "video",
            "custom_emoji",
            "media_spoiler",
            "spoiler",
            "rich_message",
        ] {
            let hit = run(json!({"mediaRules":{kind:{"action":"ban"}}}));
            assert_eq!(hit["action"], "ban", "{kind}");
        }
        let best = run(json!({"quote":"delete","mentions":"warn","maxMentions":1,
            "mediaRules":{"video":{"action":"mute","delete":false}}}));
        assert_eq!(best["action"], "mute");
        assert_eq!(best["delete"], true);
        assert_eq!(run(json!({"quote":"warn"}))["rule"], "quote");
        assert_eq!(
            run(json!({"mentions":"ban","maxMentions":1}))["rule"],
            "mentions"
        );
        assert_eq!(
            run(json!({"words":"warn","bannedWords":["скрытый"]}))["rule"],
            "words"
        );
        assert!(run(json!({})).is_null());
    }
}
