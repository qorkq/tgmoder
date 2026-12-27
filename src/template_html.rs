//! Interpret Telegram HTML once, when an administrator saves a template.
//! Later substitutions and values loaded from storage are always plain data.
use super::{RichText, TOKENS, clean, style};
use crate::app::{num, text};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

fn decode(input: &str) -> String {
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(lt|gt|amp|quot|#[0-9]{1,8}|#[xX][0-9a-fA-F]{1,6});").unwrap()
    });
    ESCAPE
        .replace_all(input, |cap: &regex::Captures<'_>| {
            let c = match &cap[1] {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                number => {
                    let v = if number[1..].starts_with(['x', 'X']) {
                        u32::from_str_radix(&number[2..], 16)
                    } else {
                        number[1..].parse()
                    };
                    v.ok()
                        .and_then(char::from_u32)
                        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                }
            };
            c.map_or_else(|| cap[0].to_owned(), |c| c.to_string())
        })
        .into_owned()
}

fn attr<'a>(raw: &'a str, key: &str) -> Option<(&'a str, &'a str)> {
    let v = raw
        .trim_start()
        .strip_prefix(key)?
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    let q = v.chars().next().filter(|q| matches!(q, '"' | '\''))?;
    let (value, rest) = v[1..].split_once(q)?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some((value, rest.trim()))
}

fn one<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    let (v, rest) = attr(raw, key)?;
    rest.is_empty().then_some(v)
}

fn opening(tag: &str, data: &str) -> Option<Value> {
    let kind = match (tag, data) {
        ("b" | "strong", "") => "bold",
        ("i" | "em", "") => "italic",
        ("u" | "ins", "") => "underline",
        ("s" | "strike" | "del", "") => "strikethrough",
        ("tg-spoiler", "") => "spoiler",
        ("span", _) if one(data, "class") == Some("tg-spoiler") => "spoiler",
        ("blockquote", "") => "blockquote",
        ("blockquote", "expandable") => "expandable_blockquote",
        ("code", "") => "code",
        ("pre", "") => "pre",
        ("a", _) => {
            let url = decode(one(data, "href")?);
            if url.contains(['{', '}', '<', '>']) {
                return None;
            }
            return Some(json!({"type":"text_link","url":url}));
        }
        ("tg-emoji", _) => {
            let id = one(data, "emoji-id")?;
            if !id.bytes().all(|b| b.is_ascii_digit()) || id.parse::<u64>().ok()? == 0 {
                return None;
            }
            return Some(json!({"type":"custom_emoji","custom_emoji_id":id}));
        }
        ("tg-time", _) => {
            let (time, fmt) = if let Some((unix, rest)) = attr(data, "unix") {
                (
                    unix,
                    if rest.is_empty() {
                        ""
                    } else {
                        one(rest, "format")?
                    },
                )
            } else {
                let (fmt, rest) = attr(data, "format")?;
                (one(rest, "unix")?, fmt)
            };
            return Some(
                json!({"type":"date_time","unix_time":time.parse::<i64>().ok()?,"date_time_format":fmt}),
            );
        }
        _ => return None,
    };
    Some(json!({"type":kind}))
}

struct Open {
    name: String,
    start: usize,
    byte: usize,
    entity: Value,
}

fn allowed(parents: &[Open], child: &Value) -> bool {
    let kind = text(&child["type"]);
    parents.iter().all(|p| {
        let ancestor = text(&p.entity["type"]);
        ancestor != kind
            && !matches!(ancestor, "pre" | "code")
            && !matches!(kind, "pre" | "code")
            && (style(kind) || style(ancestor))
    })
}

// A <pre><code class="language-…">…</code></pre> pair is one entity.
fn code_language(data: &str) -> Option<&str> {
    if data.is_empty() {
        return Some("");
    }
    let lang = one(data, "class")?.strip_prefix("language-")?;
    ((1..=64).contains(&lang.len())
        && lang
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"+#_-.".contains(&c)))
    .then_some(lang)
}

pub(super) fn parse(raw: &str) -> Option<RichText> {
    if !raw.contains("</") {
        return None;
    }
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<(/?)([a-zA-Z][a-zA-Z0-9-]*)(\s[^<>]*)?>").unwrap());
    let mut stack: Vec<Open> = vec![];
    let mut entities = Vec::new();
    let mut body = String::new();
    let mut at = 0;
    let mut units = 0;
    for tag in TAG.captures_iter(raw) {
        if tag[0].eq_ignore_ascii_case("<protected>") {
            continue;
        }
        let m = tag.get(0)?;
        let plain = decode(&raw[at..m.start()]);
        units += plain.encode_utf16().count();
        body.push_str(&plain);
        at = m.end();
        let name = tag[2].to_ascii_lowercase();
        let data = tag.get(3).map_or("", |v| v.as_str().trim());
        if &tag[1] == "/" {
            let mut item = stack.pop()?;
            if !data.is_empty() || item.name != name || item.start == units {
                return None;
            }
            if item.entity.is_null() {
                if !raw[at..].get(..6)?.eq_ignore_ascii_case("</pre>") {
                    return None;
                }
                continue;
            }
            if item.entity["type"] == "custom_emoji" {
                static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
                    Regex::new(r"^\p{Emoji}[\p{Emoji_Component}\p{Emoji}\u{fe0f}]*$").unwrap()
                });
                let content = &body[item.byte..];
                if content.len() > 64 || !EMOJI.is_match(content) {
                    return None;
                }
            }
            item.entity["offset"] = json!(item.start);
            item.entity["length"] = json!(units - item.start);
            entities.push(clean(&item.entity)?);
            if entities.len() > 100 {
                return None;
            }
        } else {
            let entity = if name == "code"
                && let Some(parent) = stack.last_mut()
                && parent.name == "pre"
                && parent.start == units
            {
                let language = code_language(data)?;
                if !language.is_empty() {
                    parent.entity["language"] = json!(language);
                }
                Value::Null
            } else {
                let e = opening(&name, data)?;
                if !allowed(&stack, &e) {
                    return None;
                }
                e
            };
            stack.push(Open {
                name,
                start: units,
                byte: body.len(),
                entity,
            });
        }
    }
    if !stack.is_empty() || entities.is_empty() {
        return None;
    }
    body.push_str(&decode(&raw[at..]));
    if body.trim().is_empty() {
        return None;
    }
    // Removing tags or decoding entities must not manufacture a delivery
    // directive or turn a literal brace sequence into a template variable.
    if !TOKENS
        .find_iter(raw)
        .map(|t| t.as_str().trim())
        .eq(TOKENS.find_iter(&body).map(|t| t.as_str().trim()))
    {
        return None;
    }
    entities.sort_by_key(|e| (num(&e["offset"]), std::cmp::Reverse(num(&e["length"]))));
    Some(RichText {
        body,
        entities,
        article: None,
        protected: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_text::authored;

    #[test]
    fn styles_wrap_unicode_replacements_without_reinterpreting_names() {
        let v = parse("<protected>\n🌼 <b>{MENTION}</b> • <i><u>{GROUPNAME}</u></i>")
            .unwrap()
            .expand(
                &json!({"first_name":"😀 <s>","id":9}),
                &json!({"title":"<b>Лес</b>"}),
            );
        assert!(v.protected);
        assert_eq!(v.body, "🌼 😀 <s> • <b>Лес</b>");
        assert_eq!(v.entities.len(), 4);
        for kind in ["bold", "text_link"] {
            let item = v.entities.iter().find(|e| e["type"] == kind).unwrap();
            assert_eq!(item["offset"], 3);
            assert_eq!(item["length"], 6);
        }
        for kind in ["italic", "underline"] {
            let item = v.entities.iter().find(|e| e["type"] == kind).unwrap();
            assert_eq!(item["offset"], 12);
            assert_eq!(item["length"], 10);
        }
    }

    #[test]
    fn html_preserves_links_blocks_code_time_and_emoji() {
        let input = concat!(
            "<a href='https://example.org/a?x=3&amp;y=4'>сайт</a> ",
            "<blockquote expandable><strong>цитата</strong></blockquote> ",
            "<pre><code class=\"language-rust\">if a &lt; b &amp;&amp; b &gt; c {}</code></pre> ",
            "<tg-time unix=\"1800000000\" format=\"wDT\">завтра</tg-time> ",
            "<tg-emoji emoji-id='3493'>👍</tg-emoji> ",
            "<span class=\"tg-spoiler\">&#x1f37f;&#33;</span> ",
            "<code>&amp;lt;</code>"
        );
        let v = parse(input).unwrap();
        assert_eq!(
            v.body,
            "сайт цитата if a < b && b > c {} завтра 👍 🍿! &lt;"
        );
        assert_eq!(v.entities.len(), 8);
        let entity = |kind: &str| v.entities.iter().find(|e| e["type"] == kind).unwrap();
        assert_eq!(entity("text_link")["url"], "https://example.org/a?x=3&y=4");
        assert_eq!(entity("pre")["language"], "rust");
        assert_eq!(entity("expandable_blockquote")["length"], 6);
        assert_eq!(entity("date_time")["date_time_format"], "wDT");
        assert_eq!(entity("date_time")["unix_time"], 1800000000);
        assert_eq!(entity("custom_emoji")["custom_emoji_id"], "3493");
        assert_eq!(entity("spoiler")["length"], 3);
        assert_eq!(entity("code")["length"], 4);
        let saved = RichText::stored(&v.body, &json!(v.entities));
        assert_eq!(saved.entities, v.entities);
    }

    #[test]
    fn unsupported_markup_and_conflicting_styles_stay_literal() {
        for s in [
            "<b>xx</i>",
            "<strong>нет",
            "<b></b>",
            "<a href='javascript:alert(1)'>открыть</a>",
            "<a href='https://a@b.com'>link</a>",
            "<a href='https://example.org/{ID}'>x</a>",
            "<b><code>bad</code></b>",
            "<pre>a<code>xx</code></pre>",
            "<pre><code class='language-rust'>x</code>yyy</pre>",
            "<code class='language-rust'>x</code>",
            "<a href='https://a.ru'><a href='https://b.ru'>link</a></a>",
            "<tg-time unix='123' format='wZZ'>bad</tg-time>",
            "<tg-time unix='123' unix='321'>bad</tg-time>",
            "<tg-emoji emoji-id='23'>текст</tg-emoji>",
            "<tg-emoji emoji-id='0'>🌲</tg-emoji>",
            "<b>&lt;protected&gt;</b>",
            "<b>{NA</b>ME}",
            "<b><img src='x'>текст</b>",
            "<u>Один</u> <i>два",
            "<b title='test'>текст</b>",
        ] {
            let v = authored(&json!({"text":s}), s);
            assert_eq!(v.body, s);
            assert!(v.entities.is_empty(), "{s}");
        }
        assert!(parse(&"<b>1</b>".repeat(101)).is_none());
        let m = json!({"caption":"<b>буквально</b>","caption_entities":[{"offset":0,"length":16,"type":"code"}]});
        let v = authored(&m, text(&m["caption"]));
        assert_eq!(v.body, "<b>буквально</b>");
        assert_eq!(v.entities[0]["type"], "code");
    }
}
