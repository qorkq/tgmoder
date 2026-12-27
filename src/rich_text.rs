//! Telegram offsets count UTF-16 code units. Telegram supplies only the format
//! spans, so template expansion never interprets names or titles as markup.
use crate::app::{num, text};
use crate::moderation::name;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

#[path = "template_html.rs"]
mod template_html;

#[derive(Clone, Debug)]
pub struct RichText {
    pub body: String,
    pub entities: Vec<Value>,
    pub article: Option<Value>,
    pub protected: bool,
}

impl From<&str> for RichText {
    fn from(body: &str) -> Self {
        Self {
            body: body.into(),
            entities: vec![],
            article: None,
            protected: false,
        }
    }
}
impl From<&String> for RichText {
    fn from(body: &String) -> Self {
        Self::from(body.as_str())
    }
}

fn span(e: &Value) -> Option<(usize, usize)> {
    let start = usize::try_from(e["offset"].as_u64()?).ok()?;
    let len = usize::try_from(e["length"].as_u64()?).ok()?;
    (len > 0).then_some((start, start.checked_add(len)?))
}

fn style(kind: &str) -> bool {
    matches!(
        kind,
        "bold" | "italic" | "underline" | "strikethrough" | "spoiler"
    )
}

fn safe_link(s: &str) -> bool {
    if let Some(id) = s.strip_prefix("tg://user?id=") {
        return id.parse::<i64>().is_ok_and(|v| v > 0);
    }
    s.len() <= 2048
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        && reqwest::Url::parse(s).is_ok_and(|url| {
            matches!(url.scheme(), "https" | "http")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

fn clean(e: &Value) -> Option<Value> {
    let (a, b) = span(e)?;
    let kind = text(&e["type"]);
    let mut new = json!({"type":kind,"offset":a,"length":b-a});
    match kind {
        "pre" => {
            if let Some(language) = e["language"].as_str().filter(|l| l.len() <= 64) {
                new["language"] = json!(language);
            }
        }
        "text_link" if safe_link(text(&e["url"])) => new["url"] = e["url"].clone(),
        "text_mention" if num(&e["user"]["id"]) > 0 => {
            new["type"] = json!("text_link");
            new["url"] = json!(format!("tg://user?id={}", e["user"]["id"]));
        }
        "custom_emoji"
            if e["custom_emoji_id"]
                .as_str()
                .is_some_and(|id| id.parse::<u64>().is_ok()) =>
        {
            new["custom_emoji_id"] = e["custom_emoji_id"].clone()
        }
        "date_time" => {
            static FORMAT: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"^(?:r|w?[dD]?[tT]?)$").unwrap());
            let unix = e["unix_time"].as_i64()?;
            let format = e["date_time_format"].as_str().unwrap_or("");
            if !(1..=i32::MAX as i64).contains(&unix) || !FORMAT.is_match(format) {
                return None;
            }
            new["unix_time"] = json!(unix);
            if !format.is_empty() {
                new["date_time_format"] = json!(format);
            }
        }
        "code" | "blockquote" | "expandable_blockquote" => {}
        _ if style(kind) => {}
        _ => return None,
    }
    Some(new)
}

fn clip(entities: &[Value], start: usize, units: usize) -> Vec<Value> {
    let end = start.saturating_add(units);
    entities
        .iter()
        .filter_map(|e| {
            let (a, b) = span(e)?;
            let from = a.max(start);
            let to = b.min(end);
            if from >= to || (e["type"] == "custom_emoji" && (a != from || b != to)) {
                return None;
            }
            let mut e = e.clone();
            e["offset"] = json!(from - start);
            e["length"] = json!(to - from);
            Some(e)
        })
        .collect()
}

fn offsets(body: &str) -> Vec<bool> {
    let mut table = vec![true];
    for c in body.chars() {
        if c.len_utf16() == 2 {
            table.push(false);
        }
        table.push(true);
    }
    table
}

pub(crate) fn excerpt(message: &Value, part: &str) -> RichText {
    let (source, entities) = if message["text"].is_string() {
        (text(&message["text"]), &message["entities"])
    } else {
        (text(&message["caption"]), &message["caption_entities"])
    };
    let Some(at) = source.rfind(part).filter(|_| !part.is_empty()) else {
        return part.into();
    };
    let source = RichText::stored(source, entities);
    let from = source.body[..at].encode_utf16().count();
    RichText {
        body: part.to_owned(),
        article: None,
        protected: false,
        entities: clip(&source.entities, from, part.encode_utf16().count()),
    }
}

/// Only parse HTML when the author did not already provide formatting
/// through Telegram. Broken or unsupported markup stays visible as written.
pub(crate) fn authored(message: &Value, part: &str) -> RichText {
    let literal = excerpt(message, part);
    if literal.entities.is_empty()
        && let Some(parsed) = template_html::parse(part)
    {
        return parsed;
    }
    literal
}

/// Interpret author-supplied delivery tags but leave placeholders literal
/// for one-off posts, whose text is not a reusable group template.
pub(crate) fn post(message: &Value, part: &str) -> RichText {
    excerpt(message, part).expand(&Value::Null, &Value::Null)
}

pub(crate) fn has_protection(input: &str) -> bool {
    input.contains('<') && TOKENS.find_iter(input).any(|x| x.as_str().starts_with('<'))
}

pub fn configured(cfg: &Value, field: &str, user: &Value, chat: &Value) -> RichText {
    configured_or(cfg, field, text(&cfg[field]), user, chat)
}

pub fn configured_or(cfg: &Value, field: &str, raw: &str, user: &Value, chat: &Value) -> RichText {
    let entities = if cfg[field] == raw {
        &cfg["formatting"][field]
    } else {
        &Value::Null
    };
    RichText::stored(raw, entities).expand(user, chat)
}

pub(crate) static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?im)^<protected>[ \t]*\r?\n|<protected>|\{(NAME|FIRSTNAME|LASTNAME|SURNAME|FULLNAME|USERNAME|MENTION|ID|USERID|GROUP|GROUPNAME|TITLE|CHATID|GROUPID)\}").unwrap()
});

pub(crate) fn replace(raw: &str, user: &Value, chat: &Value) -> Option<String> {
    if raw.starts_with('<') && raw.trim().eq_ignore_ascii_case("<protected>") {
        return Some(String::new());
    }
    let first = text(&user["first_name"]);
    let last = text(&user["last_name"]);
    let username = text(&user["username"]);
    let title = text(&chat["title"]);
    Some(match raw.to_ascii_uppercase().as_str() {
        "{GROUP}" | "{GROUPNAME}" | "{TITLE}" if !title.is_empty() => title.into(),
        "{CHATID}" | "{GROUPID}" if chat["id"].is_i64() => chat["id"].to_string(),
        _ if !user.is_object() => return None,
        "{FIRSTNAME}" | "{NAME}" => if first.is_empty() {
            text(&user["title"])
        } else {
            first
        }
        .into(),
        "{LASTNAME}" | "{SURNAME}" => last.into(),
        "{FULLNAME}" => format!("{first} {last}").trim().to_owned(),
        "{USERNAME}" if !username.is_empty() => format!("@{username}"),
        "{USERNAME}" => first.into(),
        "{MENTION}" if user["title"].is_string() => text(&user["title"]).into(),
        "{MENTION}" => name(user),
        "{ID}" | "{USERID}" if user["id"].is_i64() => user["id"].to_string(),
        _ => return None,
    })
}

impl RichText {
    pub fn stored(body: &str, entities: &Value) -> Self {
        let article = entities
            .get("article")
            .filter(|v| v["blocks"].is_array())
            .cloned();
        let bounds = offsets(body);
        let entities = entities
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(clean)
            .filter(|e| span(e).is_some_and(|(a, b)| b < bounds.len() && bounds[a] && bounds[b]))
            .take(100)
            .collect();
        Self {
            body: body.to_string(),
            entities,
            article,
            protected: false,
        }
    }

    pub fn expand(mut self, user: &Value, chat: &Value) -> Self {
        if let Some(article) = self.article.as_mut() {
            self.protected |= crate::article_template::expand(article, user, chat);
        }
        if !self.body.contains(['{', '<']) {
            return self;
        }
        let mut body = String::new();
        let mut mapping = vec![None; self.body.encode_utf16().count() + 1];
        let mut mentions = Vec::new();
        let (mut cursor, mut old, mut new) = (0, 0, 0);
        let copy = |raw: &str,
                    out: &mut String,
                    old: &mut usize,
                    new: &mut usize,
                    map: &mut [Option<usize>]| {
            out.push_str(raw);
            map[*old] = Some(*new);
            for c in raw.chars() {
                *old += c.len_utf16();
                *new += c.len_utf16();
                map[*old] = Some(*new);
            }
        };
        for token in TOKENS.find_iter(&self.body) {
            let Some(replacement) = replace(token.as_str(), user, chat) else {
                continue;
            };
            copy(
                &self.body[cursor..token.start()],
                &mut body,
                &mut old,
                &mut new,
                &mut mapping,
            );
            self.protected |= token.as_str().starts_with('<');
            let len = replacement.encode_utf16().count();
            if token.as_str().eq_ignore_ascii_case("{mention}") && num(&user["id"]) > 0 && len > 0 {
                mentions.push(json!({"type":"text_link","url":format!("tg://user?id={}",user["id"]),"offset":new,"length":len}));
            }
            body.push_str(&replacement);
            old += token.as_str().encode_utf16().count();
            new += len;
            mapping[old] = Some(new);
            cursor = token.end();
        }
        copy(
            &self.body[cursor..],
            &mut body,
            &mut old,
            &mut new,
            &mut mapping,
        );
        let mut entities: Vec<Value> = self
            .entities
            .into_iter()
            .filter_map(|mut e| {
                let (a, b) = span(&e)?;
                let (a, b) = (
                    mapping.get(a).copied().flatten()?,
                    mapping.get(b).copied().flatten()?,
                );
                if a >= b {
                    return None;
                }
                e["offset"] = json!(a);
                e["length"] = json!(b - a);
                Some(e)
            })
            .collect();
        for link in mentions {
            if entities.len() >= 100 {
                break;
            }
            let (start, end) = span(&link).unwrap();
            let overlaps = entities.iter().any(|e| {
                let (a, b) = span(e).unwrap();
                a < end && b > start && (!style(text(&e["type"])) || a > start || b < end)
            });
            if !overlaps {
                entities.push(link);
            }
        }
        entities.sort_by_key(|e| (num(&e["offset"]), std::cmp::Reverse(num(&e["length"]))));
        Self {
            body,
            entities,
            article: self.article,
            protected: self.protected,
        }
    }

    pub fn apply_to(&self, body: &mut Value, caption: bool) {
        body[if caption { "caption" } else { "text" }] = json!(self.body);
        if !self.entities.is_empty() {
            body[if caption {
                "caption_entities"
            } else {
                "entities"
            }] = json!(self.entities);
        }
    }

    pub fn pieces(&self, limit: usize) -> Vec<RichText> {
        let mut parts = Vec::new();
        let mut rest = self.body.as_str();
        let mut start = 0;
        // Bound amplification if a template contains only repeated placeholders.
        for n in 0..4 {
            if rest.is_empty() {
                break;
            }
            let (mut bytes, mut units) = (0, 0);
            let max =
                limit.saturating_sub(usize::from(n == 3 && rest.encode_utf16().count() > limit));
            for c in rest.chars() {
                if units + c.len_utf16() > max {
                    break;
                }
                units += c.len_utf16();
                bytes += c.len_utf8();
            }
            if bytes == 0 {
                break;
            }
            let mut body = rest[..bytes].to_owned();
            rest = &rest[bytes..];
            if n == 3 && !rest.is_empty() {
                body.push('…');
            }
            if !body.trim().is_empty() {
                parts.push(RichText {
                    body,
                    article: None,
                    entities: clip(&self.entities, start, units),
                    protected: self.protected,
                });
            }
            start += units;
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn person() -> Value {
        json!({"id":47,"first_name":"😀 Анна <&> {GROUP}","last_name":"А."})
    }

    #[test]
    fn expanding_placeholders_keeps_styles_and_moves_links_by_utf16_units() {
        let src = "👋 {MENTION} — {gRoUp} 💬";
        let last = src.encode_utf16().count() - 2;
        let rich = RichText::stored(
            src,
            &json!([
                {"type":"bold","offset":3,"length":9},
                {"type":"italic","offset":last,"length":2}
            ]),
        )
        .expand(&person(), &json!({"id":-1001,"title":"👥 чат"}));
        let label = "😀 Анна <&> {GROUP} А.";
        assert_eq!(rich.body, format!("👋 {label} — 👥 чат 💬"));
        assert_eq!(rich.entities.len(), 3);
        assert_eq!(
            rich.entities[0],
            json!({"type":"bold","offset":3,"length":label.encode_utf16().count()})
        );
        assert_eq!(
            rich.entities[1],
            json!({"type":"text_link","url":"tg://user?id=47","offset":3,"length":label.encode_utf16().count()})
        );
        assert_eq!(
            rich.entities[2]["offset"],
            rich.body.encode_utf16().count() - 2
        );
    }

    #[test]
    fn links_cannot_nest_and_code_cannot_become_clickable() {
        for e in [
            json!({"type":"code","offset":0,"length":9}),
            json!({"type":"text_link","url":"https://example.org/","offset":0,"length":9}),
        ] {
            let rich = RichText::stored("{MENTION}", &json!([e])).expand(&person(), &Value::Null);
            assert_eq!(rich.entities.len(), 1);
            assert_eq!(rich.entities[0]["type"], e["type"]);
        }
        let item = RichText::from("{chatid} {title} {name}")
            .expand(&Value::Null, &json!({"id":-5,"title":"Группа"}));
        assert_eq!(item.body, "-5 Группа {name}");
    }

    #[test]
    fn excerpts_drop_invalid_ranges_and_private_mention_metadata() {
        let m = json!({"text":"/send 😀 привет","entities":[
            {"type":"bot_command","offset":0,"length":5},
            {"type":"bold","offset":7,"length":1},
            {"type":"text_link","url":"javascript:alert(1)","offset":6,"length":2},
            {"type":"text_mention","user":{"id":12,"first_name":"user","is_premium":true},"offset":9,"length":6},
            {"type":"spoiler","offset":18446744073709551615u64,"length":100}
        ]});
        let rich = excerpt(&m, "😀 привет");
        assert_eq!(
            rich.entities,
            vec![json!({"type":"text_link","url":"tg://user?id=12","offset":3,"length":6})]
        );
        let caption = json!({"caption":"  тест","caption_entities":[{"type":"italic","offset":2,"length":4}]});
        assert_eq!(excerpt(&caption, "тест").entities[0]["offset"], 0);
    }

    #[test]
    fn pieces_keep_a_style_on_each_side_of_an_emoji_boundary() {
        let src = format!("{}🚀!", "ф".repeat(4095));
        let out =
            RichText::stored(&src, &json!([{"type":"bold","offset":4093,"length":5}])).pieces(4096);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].body, "🚀!");
        assert_eq!(out[0].entities[0]["length"], 2);
        assert_eq!(
            out[1].entities[0],
            json!({"type":"bold","offset":0,"length":3})
        );
        let huge = RichText::from(&"💬".repeat(18000)).pieces(4096);
        assert_eq!(huge.len(), 4);
        assert!(huge.last().unwrap().body.ends_with('…'));
        assert!(huge.iter().all(|p| p.body.encode_utf16().count() <= 4096));
    }
}
