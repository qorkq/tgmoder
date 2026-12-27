//! Reusable Telegram messages. Store the bot's file_id, never file paths or bytes.
use crate::{api::Api, rich_text::RichText};
use anyhow::{Context, Result, ensure};
use reqwest::Url;
use serde_json::{Value, json};

const MEDIA: [(&str, &str); 6] = [
    ("photo", "sendPhoto"),
    ("video", "sendVideo"),
    // Telegram may also populate document for a GIF. Prefer the animation.
    ("animation", "sendAnimation"),
    ("document", "sendDocument"),
    ("audio", "sendAudio"),
    ("voice", "sendVoice"),
];

fn file_id(value: &Value) -> Option<&str> {
    value["file_id"].as_str().filter(|id| !id.trim().is_empty())
}

pub fn attachment(message: &Value) -> Option<Value> {
    MEDIA.iter().find_map(|&(kind, _)| {
        let media = &message[kind];
        let id = if kind == "photo" {
            media.as_array()?.iter().rev().find_map(file_id)?
        } else {
            file_id(media)?
        };
        Some(json!({"type":kind, "file_id":id}))
    })
}

pub fn buttons(text: &str) -> Result<Value> {
    parse_buttons(text, false)
}

pub(crate) fn response_buttons(text: &str) -> Result<Value> {
    parse_buttons(text, true)
}

fn parse_buttons(text: &str, personal: bool) -> Result<Value> {
    if text.trim() == "-" {
        return Ok(json!([]));
    }
    let mut rows = vec![];
    let mut total = 0;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut row = vec![];
        for item in line.split(" | ") {
            let parts = if personal {
                item.trim()
                    .split_once(" - popup:")
                    .map(|(label, _)| (label, &item.trim()[label.len() + 3..]))
            } else {
                None
            };
            let (name, raw) = parts
                .or_else(|| item.trim().rsplit_once(" - "))
                .with_context(|| {
                    format!(
                        "Укажите кнопку в строке {} в формате «Название - https://example.org».",
                        n + 1
                    )
                })?;
            let (name, raw) = (name.trim(), raw.trim());
            ensure!(
                !name.is_empty() && !name.chars().any(char::is_control),
                "Укажите название кнопки в строке {}.",
                n + 1
            );
            total += 1;
            ensure!(
                row.len() < 8 && total <= 100,
                "Укажите до 8 кнопок в ряду и до 100 кнопок в сообщении."
            );
            if personal && raw == "del" {
                row.push(json!({"text":name,"action":"del"}));
                continue;
            }
            if personal && let Some(message) = raw.strip_prefix("popup:") {
                let message = message.trim();
                ensure!(
                    (1..=200).contains(&message.chars().count())
                        && !message.chars().any(char::is_control),
                    "Укажите текст подсказки от 1 до 200 символов в строке {}.",
                    n + 1
                );
                row.push(json!({"text":name,"action":{"popup":message}}));
                continue;
            }
            // URL parsing alone would silently repair a missing slash or a
            // malformed authority. Require a complete HTTPS link in the input.
            let valid = raw.split_once("://").is_some_and(|(scheme, rest)| {
                scheme.eq_ignore_ascii_case("https") && !rest.starts_with('/')
            }) && !raw
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
                && Url::parse(raw).is_ok_and(|url| {
                    url.scheme() == "https"
                        && url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                });
            ensure!(
                valid,
                "Укажите корректную ссылку HTTPS для кнопки в строке {}.",
                n + 1
            );
            row.push(json!({"text":name, "url":raw}));
        }
        rows.push(Value::Array(row));
    }
    ensure!(
        !rows.is_empty(),
        "Укажите хотя бы одну кнопку или отправьте «-», чтобы очистить список."
    );
    Ok(Value::Array(rows))
}

fn empty_message(part: &str, key: &str) -> &'static str {
    match (part, key) {
        ("text", _) => "Текст не задан.",
        ("media", _) => "Медиа не задано.",
        ("buttons", _) => "Кнопки не заданы.",
        (_, "rules") => "Правила группы пока не заданы.",
        (_, "welcome") => "Приветствие не задано.",
        (_, "goodbye") => "Прощание не задано.",
        _ => "Сообщение не задано.",
    }
}

fn button_heading(key: &str) -> &'static str {
    match key {
        "rules" => "Правила группы",
        "welcome" => "Добро пожаловать!",
        "goodbye" => "До свидания!",
        _ => "Ссылки",
    }
}

pub async fn send(
    api: &Api,
    target: i64,
    config: &Value,
    key: &str,
    content: impl Into<RichText>,
    part: &str,
    thread: Option<i64>,
) -> Result<Vec<i64>> {
    send_observed(api, (target, thread), config, key, content, part, |_| {}).await
}

// Record each successful part immediately. A later API failure can still
// leave an attachment or the beginning of a long reply visible in the group.
pub(crate) async fn send_observed(
    api: &Api,
    (target, thread): (i64, Option<i64>),
    config: &Value,
    key: &str,
    content: impl Into<RichText>,
    part: &str,
    mut delivered: impl FnMut(&Value),
) -> Result<Vec<i64>> {
    ensure!(
        matches!(part, "text" | "media" | "buttons" | "all"),
        "Укажите часть сообщения для просмотра."
    );
    let mut ids = Vec::new();
    let mut remember = |message: Value| {
        // A scheduled Telegram post may have ID 0 until it is actually sent.
        if let Some(id) = message["message_id"].as_i64().filter(|n| *n > 0) {
            delivered(&message);
            ids.push(id);
        }
    };
    let mut base = json!({"chat_id":target});
    if let Some(suffix) = key.strip_prefix("repeatText")
        && config[format!(
            "repeatSilent{}",
            if suffix.is_empty() { "1" } else { suffix }
        )] == true
    {
        base["disable_notification"] = json!(true);
    }
    if let Some(id) = thread.filter(|id| *id > 0) {
        if key == "commentText" {
            base["reply_parameters"] = json!({"message_id":id});
        } else {
            base["message_thread_id"] = json!(id);
        }
    }
    let keyboard = &config["buttons"][key];
    let show_buttons = matches!(part, "buttons" | "all")
        && keyboard.as_array().is_some_and(|rows| !rows.is_empty());
    let last = |body: &mut Value| {
        if show_buttons {
            body["reply_markup"] = json!({"inline_keyboard":keyboard});
        }
    };
    let mut rich = content.into();
    // Protect the attachment too when a long caption is sent separately.
    // The fallback after a rejected rich message uses the same base payload.
    if rich.protected {
        base["protect_content"] = json!(true);
    }
    if !matches!(part, "text" | "all") || rich.body.trim().is_empty() {
        rich = RichText::from("");
    }
    let content = rich.body.as_str();
    let media = &config["attachments"][key];
    if matches!(part, "media" | "all")
        && let Some(id) = file_id(media)
    {
        let &(kind, method) = MEDIA
            .iter()
            .find(|&&(kind, _)| media["type"] == kind)
            .context("Укажите поддерживаемый тип медиа.")?;
        let mut body = base.clone();
        body[kind] = json!(id);
        if rich.article.is_none() && content.encode_utf16().count() <= 1024 {
            if !content.is_empty() {
                rich.apply_to(&mut body, true);
            }
            last(&mut body);
            remember(api.formatted(method, body).await?);
            return Ok(ids);
        }
        // If Telegram rejects the file, do not send a misleading partial post.
        remember(api.call(method, body).await?);
    }
    if let Some(post) = rich.article.take() {
        let mut payload = base.clone();
        payload["rich_message"] = post;
        last(&mut payload);
        match api.call("sendRichMessage", payload).await {
            Ok(msg) => {
                remember(msg);
                return Ok(ids);
            }
            // A 400 is an explicit rejection, so fallback cannot duplicate
            // an article whose delivery status is unknown.
            Err(e)
                if crate::api::rejected(&e, "sendRichMessage", 400)
                    && !content.is_empty()
                    && content != "📰 Статья" =>
            {
                eprintln!("Telegram отклонил статью, отправляю текст.");
            }
            Err(e) => return Err(e),
        }
    }
    let body_text = match (content, show_buttons, part) {
        ("", true, "buttons") => "Кнопки",
        ("", true, _) => button_heading(key),
        ("", false, _) => empty_message(part, key),
        _ => content,
    };
    let pieces = if content.is_empty() {
        RichText::from(body_text).pieces(4096)
    } else {
        rich.pieces(4096)
    };
    for (i, piece) in pieces.iter().enumerate() {
        let mut body = base.clone();
        piece.apply_to(&mut body, false);
        if i + 1 == pieces.len() {
            last(&mut body);
        }
        remember(api.formatted("sendMessage", body).await?);
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    type Calls = Rc<RefCell<Vec<(String, Value)>>>;

    fn mock() -> Result<(Api, Calls)> {
        let calls = Calls::default();
        let log = calls.clone();
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        api.mock = Some(Box::new(move |method, body| {
            log.borrow_mut().push((method.to_owned(), body.clone()));
            Ok(json!({"message_id":122 + log.borrow().len()}))
        }));
        Ok((api, calls))
    }

    fn config() -> Value {
        json!({
            "attachments":{"welcome":{"type":"photo","file_id":"saved-photo"}},
            "buttons":{"welcome":[[{"text":"Чат","url":"https://t.me/example"}]]}
        })
    }

    #[test]
    fn keeps_only_the_reusable_file_id_and_correct_media_type() {
        let photo =
            json!({"photo":[{"file_id":"small"},{"file_id":"large","file_unique_id":"unusable"}]});
        assert_eq!(
            attachment(&photo),
            Some(json!({"type":"photo","file_id":"large"}))
        );
        let gif = json!({"animation":{"file_id":"GIF"},"document":{"file_id":"fallback"}});
        assert_eq!(
            attachment(&gif),
            Some(json!({"type":"animation","file_id":"GIF"}))
        );
        for input in [
            json!({"photo":[]}),
            json!({"audio":{"file_id":" "}}),
            json!({"sticker":{"file_id":"abc"}}),
            json!({"video":{"file_unique_id":"x"}}),
        ] {
            assert!(attachment(&input).is_none());
        }
    }

    #[test]
    fn url_keyboard_preserves_rows_labels_and_query_strings() -> Result<()> {
        let keyboard = buttons(
            " Новости - https://t.me/test | Cайт - раздел - https://example.org/?a=1&b=2\n\nПомощь - https://example.org/faq ",
        )?;
        assert_eq!(
            keyboard,
            json!([
                [{"text":"Новости","url":"https://t.me/test"},{"text":"Cайт - раздел","url":"https://example.org/?a=1&b=2"}],
                [{"text":"Помощь","url":"https://example.org/faq"}]
            ])
        );
        assert_eq!(buttons(" - ")?, json!([]));
        Ok(())
    }

    #[test]
    fn rejects_bad_urls_and_malformed_buttons_as_one_atomic_edit() {
        for value in [
            "",
            "Кнопка",
            " - https://example.org",
            "A - http://example.org",
            "A - https:///a",
            "A - tg://resolve",
            "A - https://user:pass@example.org",
            "A - https://example org",
            "A - https://example.org | broken",
            "A - https://example.org\nB - javascript:alert(1)",
        ] {
            assert!(buttons(value).is_err(), "{value}");
        }
        assert!(buttons(&["A - https://example.org"; 9].join(" | ")).is_err());
    }

    #[tokio::test]
    async fn dispatches_every_media_type_with_one_caption_and_keyboard() -> Result<()> {
        let (api, calls) = mock()?;
        for (kind, method) in MEDIA {
            let mut cfg = config();
            let media = if kind == "photo" {
                json!([{"file_id":"xyz"}])
            } else {
                json!({"file_id":"xyz"})
            };
            cfg["attachments"]["welcome"] = attachment(&json!({(kind):media})).unwrap();
            let caption = "🛟".repeat(512);
            let ids = send(&api, -10, &cfg, "welcome", &caption, "all", Some(88)).await?;
            assert_eq!(ids, [123]);
            let (sent, body) = calls.borrow_mut().pop().unwrap();
            assert_eq!(sent, method);
            assert_eq!(body[kind], "xyz");
            assert_eq!(body["message_thread_id"], 88);
            assert_eq!(body["caption"], caption);
            assert_eq!(
                body["reply_markup"]["inline_keyboard"],
                cfg["buttons"]["welcome"]
            );
            assert!(calls.borrow().is_empty());
        }
        Ok(())
    }

    #[tokio::test]
    async fn long_caption_splits_and_attaches_buttons_only_on_the_last_message() -> Result<()> {
        let (api, calls) = mock()?;
        let content = format!("{}💬!", "Я".repeat(4095));
        let ids = send(&api, -10, &config(), "welcome", &content, "all", Some(72)).await?;
        assert_eq!(ids, [123, 124, 125]);
        let calls = calls.borrow();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].0, "sendPhoto");
        assert!(calls[0].1.get("caption").is_none());
        assert_eq!(calls[1].0, "sendMessage");
        assert_eq!(calls[2].1["text"], "💬!");
        let mut reconstructed = String::new();
        for (i, (_, body)) in calls.iter().enumerate() {
            assert_eq!(body["chat_id"], -10);
            assert_eq!(body["message_thread_id"], 72);
            assert_eq!(body.get("reply_markup").is_some(), i == 2);
            if let Some(part) = body["text"].as_str() {
                assert!(part.encode_utf16().count() <= 4096);
                reconstructed.push_str(part);
            }
        }
        assert_eq!(reconstructed, content);
        Ok(())
    }

    #[tokio::test]
    async fn independent_previews_never_leak_other_parts() -> Result<()> {
        let (api, calls) = mock()?;
        for part in ["text", "media", "buttons"] {
            send(&api, 42, &config(), "welcome", "Привет", part, None).await?;
        }
        let calls = calls.borrow();
        assert_eq!(
            calls[0],
            ("sendMessage".into(), json!({"chat_id":42,"text":"Привет"}))
        );
        assert_eq!(
            calls[1],
            (
                "sendPhoto".into(),
                json!({"chat_id":42,"photo":"saved-photo"})
            )
        );
        assert_eq!(calls[2].1["text"], "Кнопки");
        assert!(calls[2].1["reply_markup"].is_object());
        Ok(())
    }

    #[tokio::test]
    async fn empty_previews_explain_what_is_missing() -> Result<()> {
        let (api, calls) = mock()?;
        for part in ["text", "media", "buttons", "all"] {
            send(&api, 42, &json!({}), "rules", "", part, None).await?;
        }
        for (method, body) in calls.borrow().iter() {
            assert_eq!(method, "sendMessage");
            assert!(body["text"].as_str().unwrap().contains("не задан"));
            assert!(body.get("reply_markup").is_none());
        }
        Ok(())
    }
}
