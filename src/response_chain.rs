//! An answer may point only to another saved answer. Built-in commands
//! never enter this graph, even if a template contains "/ban" as text.
use super::{BAD_FORM, key_name};
use serde_json::{Value, json};

const LIMIT: usize = 5;

pub fn chain<'a>(
    cfg: &'a Value,
    mut id: &'a str,
    mut name: &'a str,
) -> Result<Vec<(&'a str, &'a str)>, String> {
    let mut list = vec![];
    loop {
        if list.contains(&(id, name)) {
            return Err("Такая связь зациклит ответы.".into());
        }
        if list.len() >= LIMIT {
            return Err(format!("В цепочке может быть до {LIMIT} команд и ответов."));
        }
        if !cfg[id][name].is_string() {
            return Err("Укажите существующую персональную команду.".into());
        }
        list.push((id, name));
        let Some(next) = cfg["responseOptions"][id][name]["then"].as_str() else {
            return Ok(list);
        };
        id = "custom";
        name = next;
    }
}

pub(super) fn set_link(cfg: &mut Value, id: &str, name: &str, item: &Value) -> Result<(), String> {
    let raw = item["text"].as_str().ok_or(BAD_FORM)?.trim();
    if raw == "-" {
        cfg["responseOptions"][id][name]["then"] = Value::Null;
        return Ok(());
    }
    let next = key_name("custom", raw)?;
    if !cfg["custom"][&next].is_string() {
        return Err("Укажите существующую персональную команду.".into());
    }
    cfg["responseOptions"][id][name]["then"] = json!(next);
    // Appending to the tail also changes the length of every upstream chain.
    for category in ["replies", "custom"] {
        if let Some(entries) = cfg[category].as_object() {
            for name in entries.keys() {
                chain(cfg, category, name)?;
            }
        }
    }
    Ok(())
}

pub(super) fn prune_links(cfg: &mut Value) {
    let targets = cfg["custom"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    for kind in ["custom", "replies"] {
        if let Some(entries) = cfg["responseOptions"][kind].as_object_mut() {
            for opts in entries.values_mut() {
                if opts["then"].as_str().is_some_and(|s| !targets.contains(s)) {
                    opts["then"] = Value::Null;
                }
            }
        }
    }
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn whole(content: &str, needle: &str) -> bool {
    content.match_indices(needle).any(|(start, found)| {
        let end = start + found.len();
        let boundary_before = !found.starts_with(word) || !content[..start].ends_with(word);
        let boundary_after = !found.ends_with(word) || !content[end..].starts_with(word);
        boundary_before && boundary_after
    })
}

/// A single message triggers at most one answer. A complete match has
/// priority, then the longest matching phrase, then its lexical order.
pub fn trigger<'a>(cfg: &'a Value, content: &str) -> Option<&'a str> {
    if content.trim_start().starts_with(crate::commands::PREFIXES) {
        return None;
    }
    let all = cfg["replies"].as_object()?;
    let body = super::phrase(content);
    if body.is_empty() {
        return None;
    }
    if let Some(k) = all.keys().find(|k| **k == body && all[*k].is_string()) {
        return Some(k);
    }
    all.iter()
        .filter(|(k, v)| {
            !k.is_empty()
                && v.is_string()
                && match cfg["responseOptions"]["replies"][*k]["match"].as_str() {
                    Some("word") => whole(&body, k),
                    Some("contains") => body.contains(k.as_str()),
                    _ => false,
                }
        })
        .map(|(k, _)| k.as_str())
        .max_by(|a, b| {
            a.chars()
                .count()
                .cmp(&b.chars().count())
                .then_with(|| b.cmp(a))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::responses::{modify, path};

    #[test]
    fn exact_match_beats_keywords_and_only_one_phrase_wins() {
        let cfg = json!({"replies":{"чай":"a","зелёный чай":"b","а зелёный чай?":"c","кот":"e","😀":"f"},
            "responseOptions":{"replies":{"чай":{"match":"contains"},"зелёный чай":{"match":"word"},"кот":{"match":"word"},"😀":{"match":"word"}}}});
        assert_eq!(trigger(&cfg, " А ЗЕЛЁНЫЙ\nчай?  "), Some("а зелёный чай?"));
        assert_eq!(trigger(&cfg, "Хочу зелёный чай!"), Some("зелёный чай"));
        assert_eq!(trigger(&cfg, "случайно"), Some("чай"));
        assert_eq!(trigger(&cfg, "котёнок и супер_кот"), None);
        assert_eq!(trigger(&cfg, "это кот!"), Some("кот"));
        assert_eq!(trigger(&cfg, "да😀"), Some("😀"));
        assert_eq!(trigger(&cfg, " /кот чай"), None);
    }

    #[test]
    fn cycles_privileged_commands_and_too_many_hops_are_rejected() {
        let mut cfg = json!({"custom":{"a":"A","b":"B","c":"C","d":"D","e":"E","f":"F"}});
        let link = |cfg: &Value, from: &str, to: &str| {
            let key = path(cfg, "custom", from).unwrap();
            modify(cfg, &format!("{key}:then"), Some(&json!({"text":to}))).map(|p| p.0)
        };
        for (from, to) in [("a", "/b"), ("b", "c"), ("c", "d"), ("d", "e")] {
            cfg = link(&cfg, from, to).unwrap();
        }
        assert!(link(&cfg, "e", "a").is_err());
        assert!(link(&cfg, "e", "f").is_err());
        assert!(link(&cfg, "b", "/ban").is_err());
        assert!(link(&cfg, "b", "missing").is_err());
        let next = link(&cfg, "c", "-").unwrap();
        assert_eq!(chain(&next, "custom", "a").unwrap().len(), 3);
        let dropped = crate::bindings::update(&next, "custom", "remove", Some("b"))
            .unwrap()
            .0;
        assert_eq!(chain(&dropped, "custom", "a").unwrap().len(), 1);
    }
}
