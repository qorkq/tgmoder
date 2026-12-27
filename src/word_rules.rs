//! Rules shared by both lists and profile checks. Only documented operators are
//! special. Text supplied by a moderator is never used as a regular expression.
use crate::engine::visible;
use regex::Regex;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;

const ANY: &str = "(*)";
const TOKEN: &str = "(+)";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Words,
    Handle,
    Entire,
}

// Match Unicode word boundaries, including combining marks. Keep literal
// rules on a fast path without compiling a separate regex per entry.
fn word(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    static WORD: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"^\w$").expect("Unicode word character"));
    c.is_alphanumeric() || WORD.is_match(c.encode_utf8(&mut [0; 4]))
}

fn literal(body: &str, phrase: &str, left: bool, right: bool) -> bool {
    let mut at = 0;
    while let Some(i) = body[at..].find(phrase) {
        let start = at + i;
        let end = start + phrase.len();
        if (!left || !body[..start].chars().next_back().is_some_and(word))
            && (!right || !body[end..].chars().next().is_some_and(word))
        {
            return true;
        }
        // A match starting inside the previous candidate can be valid.
        at = start + phrase.chars().next().expect("non-empty rule").len_utf8();
    }
    false
}

/// Commas separate entries, except inside an exact phrase. A newline always
/// starts a new entry. Keep the quotes in storage and in /bdel.
pub(crate) fn entries(input: &str) -> Vec<&str> {
    let mut list = Vec::new();
    for line in input.lines() {
        let mut start = 0;
        let mut exact = false;
        for (i, c) in line.char_indices() {
            if c == '"' && (exact || line[start..i].trim().is_empty()) {
                exact = !exact;
            } else if c == ',' && !exact {
                list.push(line[start..i].trim());
                start = i + 1;
            }
        }
        list.push(line[start..].trim());
    }
    list.retain(|v| !v.is_empty());
    list
}

fn exact(raw: &str) -> Option<&str> {
    raw.strip_prefix('"')?.strip_suffix('"')
}

pub(crate) fn valid(rule: &str) -> bool {
    let clean = visible(rule);
    let s = clean.trim();
    if s.is_empty() || rule.chars().count() > 100 {
        return false;
    }
    if let Some(phrase) = exact(s) {
        return !phrase.trim().is_empty();
    }
    !s.starts_with('"') && s.split("&&").all(|part| !part.trim().is_empty())
}

thread_local! {
    // Limit both the per-worker cache and each compiled program. Normal
    // literal and whole-message rules need no allocation or compilation here.
    static PATTERNS: RefCell<VecDeque<(String, Scope, Regex)>> = const { RefCell::new(VecDeque::new()) };
}

fn matches(text: &str, phrase: &str, scope: Scope) -> bool {
    if phrase.is_empty() {
        return false;
    }
    let left = scope == Scope::Words && phrase.chars().next().is_some_and(word);
    let right = scope == Scope::Words && phrase.chars().next_back().is_some_and(word);
    if !phrase.contains(ANY) && !phrase.contains(TOKEN) {
        return match scope {
            Scope::Entire => text == phrase,
            Scope::Handle => text.contains(phrase),
            Scope::Words => literal(text, phrase, left, right),
        };
    }
    PATTERNS.with_borrow_mut(|cache| {
        if let Some((_, _, pattern)) = cache
            .iter()
            .find(|(key, kind, _)| *kind == scope && key == phrase)
        {
            return pattern.is_match(text);
        }
        // Escape every literal segment before adding our own fixed operators.
        let mut pattern = phrase
            .split(ANY)
            .map(|part| {
                part.split(TOKEN)
                    .map(regex::escape)
                    .collect::<Vec<_>>()
                    .join(r"\S+")
            })
            .collect::<Vec<_>>()
            .join(r"(?s:.*)");
        if scope == Scope::Entire {
            pattern = format!(r"\A{pattern}\z");
        } else {
            if left {
                pattern.insert_str(0, r"\b");
            }
            if right {
                pattern.push_str(r"\b");
            }
        }
        let Ok(re) = regex::RegexBuilder::new(&pattern)
            .size_limit(512 * 1024)
            .dfa_size_limit(64 * 1024)
            .build()
        else {
            return false;
        };
        let found = re.is_match(text);
        if cache.len() >= 200 {
            cache.pop_front();
        }
        cache.push_back((phrase.to_owned(), scope, re));
        found
    })
}

pub(crate) fn blocked(text: &str, banned: &Value) -> bool {
    check(text, banned, Scope::Words)
}

// A username is one token. Keep partial handle checks useful, e.g.
// @shop also matches @shop01. Quoted entries are always exact.
pub(crate) fn blocked_handle(text: &str, banned: &Value) -> bool {
    check(text, banned, Scope::Handle)
}

fn check(text: &str, banned: &Value, scope: Scope) -> bool {
    let Some(entries) = banned.as_array().filter(|v| !v.is_empty()) else {
        return false;
    };
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return false;
    }
    entries.iter().filter_map(Value::as_str).any(|entry| {
        let clean = visible(entry).to_lowercase();
        let rule = clean.trim();
        if let Some(phrase) = exact(rule) {
            return matches(&text, phrase.trim(), Scope::Entire);
        }
        // A malformed legacy expression must never degrade to a broader
        // sanction. It still matches its original literal spelling.
        if rule.starts_with('"') || rule.split("&&").any(|x| x.trim().is_empty()) {
            return !rule.is_empty() && text.contains(rule);
        }
        rule.split("&&")
            .all(|part| matches(&text, part.trim(), scope))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::evaluate, settings::change};
    use serde_json::json;

    #[test]
    fn rules_are_literal_by_default_and_quotes_match_a_whole_message() {
        for (rule, body, ok) in [
            ("продам", "Не ПРОДАМ", true),
            (r#""добрый вечер""#, "  ДОБРЫЙ ВЕЧЕР\n", true),
            (r#""добрый вечер""#, "добрый вечер!", false),
            (r#""мир, привет""#, "мир, привет", true),
            (r#""чай && мёд""#, "мёд и чай", false),
            (
                "редкий && бесплатный && билет",
                "БИЛЕТ бесплатный, редкий",
                true,
            ),
            ("редкий&&бесплатный&&билет", "Бесплатный билет", false),
            ("чат &&", "любой чат", false),
            ("(*)", "", false),
            ("[a-z]+|.*", "hello", false),
            ("a(*)b", "a😀b", true),
            ("a(*)b", "ab", true),
            ("a(*)b", "a b", true),
            ("a(*)b", "a1\n2b", true),
            ("a(*)b", "a1\u{a0}2b", true),
            ("a(+)b", "a😀b", true),
            ("a(+)b", "ab", false),
            ("a(+)b", "a b", false),
            ("a(+)b", "a1\n2b", false),
            ("a(+)b", "a1\u{a0}2b", false),
            ("а(+)б(*)в", "а3б и в", true),
            ("а(+)б(*)в", "аб и в", false),
            ("а(+)б(*)в", "преа3б и в", false),
            ("рек(+)ма", "рекламами", false),
            ("(*)рек(+)ма(*)", "антирекламами", true),
            ("рек(+)ма && акция", "акция! Реклама.", true),
            ("рек(+)ма && акция", "акция! Рек ма.", false),
            (r#""а(+)б(*)в""#, "а2б и в!", false),
            (r#""а(+)б(*)в""#, "а2б и в", true),
            ("а(*)б(*)в", "а3б4в", true),
            (r#""п(*)т""#, "привет всем", false),
            (r#""п(*)т""#, "привет", true),
            ("да(*)! && бесплатно", "Бесплатно, ДАРОМ!", true),
            (".+(*)?", "привет?", false),
            (".+(*)?", ".+да?", true),
        ] {
            assert_eq!(blocked(body, &json!([rule])), ok, "{rule:?} {body:?}");
        }
    }

    #[test]
    fn plain_words_have_boundaries_in_both_lists_but_usernames_can_match_partially() {
        for (rule, body, ok) in [
            ("кот", "Там кот.", true),
            ("кот", "КОТёнок", false),
            ("кот", "бойкот", false),
            ("кот", "бойкот котёнок кот", true),
            ("кот", "мой_кот", false),
            ("кот", "кот123", false),
            ("кот", "💡кот!", true),
            ("кот", "кот\u{301}", false),
            ("кот(*)", "котёнок", true),
            ("(*)кот", "бойкот", true),
            ("a a", "aa a a", true),
            ("a a", "aa a", false),
            ("a.b", "a.b!", true),
            ("a.b", "axb!", false),
            ("C++", "я учу C++", true),
            ("@shop", "@shop01", false),
            ("приз && оплата", "призёр, оплата", false),
        ] {
            assert_eq!(blocked(body, &json!([rule])), ok, "{rule:?} {body:?}");
        }
        assert!(blocked_handle("@Shop01", &json!(["@shop"])));
        assert!(!blocked_handle("@Shop01", &json!(["\"@shop\""])));
        assert!(!blocked("суперприз", &json!(["пр(+)з"])));
        assert!(blocked_handle("суперприз", &json!(["пр(+)з"])));
    }

    #[test]
    fn input_preserves_quoted_commas_and_rejects_partial_or_empty_rules() {
        let text = "  \"Срочно, пишите в лс\", Обмен && перевод\n рек(*)ма, обмен && перевод ";
        assert_eq!(
            change(&json!({}), "bannedWords", Some(text)).unwrap().0["bannedWords"],
            json!(["\"срочно, пишите в лс\"", "обмен && перевод", "рек(*)ма"])
        );
        for bad in [
            "&&",
            "цена &&",
            "&& привет",
            "а && && в",
            "\"  \"",
            "\"фраза, два",
            "\u{200b}",
        ] {
            assert!(
                change(&json!({}), "bannedWords2", Some(bad)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn profile_captions_and_edits_share_the_operators_and_group_specific_penalties() {
        let mut update = json!({"config":{
            "words":"warn","bannedWords":["п(*).рф && приз"],
            "words2":"mute","words2Profile":true,"bannedWords2":["\"@s(*)op\""],
            "penalties":{"words2":{"mute":1800}}},"edited":true,
            "message":{"caption":"Приз на п\u{200b}ортал.рф","from":{"id":42}}});
        assert_eq!(evaluate(&update)["rule"], "words");
        update["message"]["caption"] = json!("Приз");
        assert!(evaluate(&update).is_null());
        update["message"]["from"]["username"] = json!("ShOp");
        let hit = evaluate(&update);
        assert_eq!(hit["rule"], "words2");
        assert_eq!(hit["seconds"], 1800);
        update["message"]["from"]["username"] = json!("Shop2");
        assert!(evaluate(&update).is_null());
    }
}
