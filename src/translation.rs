//! Translate a replied-to message using an optional, operator-owned local service.
//! No chat IDs, usernames, bot credentials or message metadata leave this process
//! in the request to LibreTranslate.
use crate::app::Context;
use anyhow::{Context as _, Result, ensure};
use reqwest::{Client, Url, redirect::Policy};
use serde_json::{Value, json};
use std::time::Duration;

const MAX_RESPONSE_BYTES: usize = 128 * 1024;
const CHUNK_UNITS: usize = 4_000;

fn endpoint(raw: &str) -> Option<Url> {
    // Check the literal authority too. URL parsers can silently normalize
    // alternate numeric IP representations, credentials and path components.
    let authority = raw.strip_prefix("http://")?.strip_suffix("/translate")?;
    let suffix = authority
        .strip_prefix("127.0.0.1")
        .or_else(|| authority.strip_prefix("[::1]"))?;
    if !suffix.is_empty() {
        let port = suffix.strip_prefix(':')?;
        if !port.bytes().all(|c| c.is_ascii_digit()) || port.parse::<u16>().ok()? == 0 {
            return None;
        }
    }
    Url::parse(raw).ok()
}

fn target_language(args: &str, english: bool) -> Option<String> {
    let arg = args.trim();
    if arg.is_empty() {
        return Some(if english { "en" } else { "ru" }.into());
    }
    ((2..=3).contains(&arg.len()) && arg.bytes().all(|b| b.is_ascii_alphabetic()))
        .then(|| arg.to_ascii_lowercase())
}

fn original(reply: &Value) -> Option<&str> {
    ["text", "caption"]
        .into_iter()
        .filter_map(|field| reply[field].as_str())
        .find(|s| !s.trim().is_empty())
}

async fn request(url: Url, body: &str, target: &str) -> Result<String> {
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(5))
        .build()?;
    let mut response = client
        .post(url)
        .json(&json!({"q":body,"source":"auto","target":target,"format":"text"}))
        .send()
        .await?;
    ensure!(response.status().is_success(), "Translation unavailable");
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= MAX_RESPONSE_BYTES - bytes.len(),
            "Response too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    let parsed: Value = serde_json::from_slice(&bytes)?;
    let translated = parsed["translatedText"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Empty translation")?;
    // A malformed response must not flood the group with dozens of messages.
    ensure!(
        translated.encode_utf16().count() <= 4 * CHUNK_UNITS,
        "Translation too long"
    );
    Ok(translated.to_owned())
}

fn format_translation(translated: &str, target: &str, english: bool) -> Vec<String> {
    let title = if english {
        "Translation"
    } else {
        "Перевод"
    };
    let heading = format!("🌐 {title} · {}\n\n", target.to_ascii_uppercase());
    let mut messages = Vec::new();
    let mut start = 0;
    let mut units = 0;
    for (index, ch) in translated.char_indices() {
        if units + ch.len_utf16() > CHUNK_UNITS {
            messages.push(format!("{heading}{}", &translated[start..index]));
            start = index;
            units = 0;
        }
        units += ch.len_utf16();
    }
    messages.push(format!("{heading}{}", &translated[start..]));
    messages
}

impl Context<'_> {
    /// Permission and group selection are handled by the command router.
    pub async fn translate(&self, args: &str) -> Result<()> {
        let service = std::env::var("LIBRETRANSLATE_URL").ok();
        self.translate_using(args, service.as_deref()).await
    }

    async fn translate_using(&self, args: &str, service: Option<&str>) -> Result<()> {
        let english = self.config["lang"] == "en";
        let reply = tgmoderator::article::projected(&self.message["reply_to_message"]);
        let (Some(source), Some(target)) = (original(&reply), target_language(args, english))
        else {
            let usage = if english {
                "Reply to text or a caption with /translate. To choose the language, add a language code, for example /translate fr."
            } else {
                "Ответьте командой /translate на текст или подпись к медиа. Для перевода на другой язык добавьте его код, например /translate en."
            };
            self.send(usage, json!({})).await?;
            return Ok(());
        };
        if self.models.is_some()
            && service.and_then(endpoint).is_none()
            && !matches!(target.as_str(), "ru" | "en")
        {
            self.send(if english{"The local models support Russian and English. Choose /translate ru or /translate en."}else{"Локальный перевод доступен между русским и английским. Выберите /translate ru или /translate en."},json!({})).await?;
            return Ok(());
        }
        if service.and_then(endpoint).is_none() && self.queue_translation(&target, source)? {
            return Ok(());
        }
        let translated = match service.and_then(endpoint) {
            Some(url) => request(url, source, &target).await.ok(),
            None => None,
        };
        self.send_translation(translated.as_deref(), &target).await
    }
    pub(crate) async fn send_translation(
        &self,
        translated: Option<&str>,
        target: &str,
    ) -> Result<()> {
        let english = self.config["lang"] == "en";
        let reply = &self.message["reply_to_message"];
        let Some(translated) = translated else {
            let hint = if english {
                "The local translator is unavailable. Try Telegram’s built-in Translate option in the message menu."
            } else {
                "Локальный переводчик недоступен. Попробуйте встроенный перевод Telegram в меню сообщения."
            };
            self.send(hint, json!({})).await?;
            return Ok(());
        };
        let mut extra = json!({"link_preview_options":{"is_disabled":true}});
        if let Some(id) = reply["message_id"].as_i64().filter(|id| *id > 0) {
            extra["reply_parameters"] = json!({"message_id":id});
        }
        for chunk in format_translation(translated, target, english) {
            self.send(&chunk, extra.clone()).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::Api, app::App};
    use std::{
        cell::RefCell,
        io::{BufRead, BufReader, ErrorKind, Read, Write},
        net::TcpListener,
        rc::Rc,
        thread,
    };
    use tgmoderator::storage::Store;

    #[test]
    fn accepts_only_the_exact_local_http_method() {
        for address in [
            "http://127.0.0.1:5000/translate",
            "http://127.0.0.1/translate",
            "http://[::1]:5000/translate",
            "http://[::1]/translate",
        ] {
            assert!(endpoint(address).is_some(), "{address}");
        }
        for address in [
            "https://127.0.0.1:5000/translate",
            "http://localhost/translate",
            "http://127.0.0.2:5000/translate",
            "http://127.0.0.1.example.org/translate",
            "http://user@127.0.0.1/translate",
            "http://127.0.0.1@elsewhere.invalid/translate",
            "http://127.1/translate",
            "http://2130706433/translate",
            "http://[::ffff:127.0.0.1]/translate",
            "http://[::1]:0/translate",
            "http://[::1]:65536/translate",
            "http://127.0.0.1:/translate",
            "http://127.0.0.1:5000/",
            "http://127.0.0.1:5000/../translate",
            "http://127.0.0.1:5000/translate?key=secret",
            "http://127.0.0.1:5000/translate#fragment",
            "http://127.0.0.1\n/translate",
        ] {
            assert!(endpoint(address).is_none(), "{address}");
        }
    }

    #[test]
    fn language_and_reply_are_parsed_separately() {
        assert_eq!(target_language("", false).as_deref(), Some("ru"));
        assert_eq!(target_language("   ", true).as_deref(), Some("en"));
        assert_eq!(target_language(" DE ", false).as_deref(), Some("de"));
        assert_eq!(target_language("ast", false).as_deref(), Some("ast"));
        for invalid in ["ru en", "a", "еn", "123", "ru5", "auto", "@user"] {
            assert!(target_language(invalid, false).is_none());
        }
        assert_eq!(
            original(&json!({"text":"Hello","caption":"ignored"})),
            Some("Hello")
        );
        assert_eq!(original(&json!({"caption":"Подпись"})), Some("Подпись"));
        assert!(original(&json!({"caption":"   "})).is_none());
        assert!(original(&json!({"photo":[{}]})).is_none());
    }

    #[test]
    fn formatting_preserves_unicode_without_injecting_markup() {
        let original = format!("{}🙂<Hello> & world", "а".repeat(3999));
        let chunks = format_translation(&original, "fr", true);
        assert_eq!(chunks.len(), 2);
        let mut reconstructed = String::new();
        for chunk in chunks {
            assert!(chunk.encode_utf16().count() <= 4096);
            reconstructed.push_str(chunk.strip_prefix("🌐 Translation · FR\n\n").unwrap());
        }
        assert_eq!(reconstructed, original);
    }

    // A one-shot local server observes the real reqwest request without
    // changing process-wide environment variables or touching a remote host.
    fn service(
        status: &str,
        extra: &str,
        body: &str,
    ) -> Result<(String, thread::JoinHandle<Result<Value>>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = format!("http://{}/translate", listener.local_addr()?);
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
            body.len()
        );
        let handle = thread::spawn(move || -> Result<Value> {
            let (mut socket, _) = listener.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut reader = BufReader::new(&socket);
            let mut first = String::new();
            reader.read_line(&mut first)?;
            ensure!(
                first == "POST /translate HTTP/1.1\r\n",
                "wrong request line"
            );
            let mut length = None;
            let mut json_body = false;
            for line in reader.by_ref().lines() {
                let line = line?.to_ascii_lowercase();
                if line.is_empty() {
                    break;
                }
                if let Some(value) = line.strip_prefix("content-length:") {
                    length = Some(value.trim().parse::<usize>()?);
                }
                if line.starts_with("content-type: application/json") {
                    json_body = true;
                }
                ensure!(
                    !line.starts_with("authorization:"),
                    "unexpected credentials"
                );
            }
            ensure!(json_body, "expected JSON request");
            let mut bytes = vec![0; length.context("Missing Content-Length")?];
            reader.read_exact(&mut bytes)?;
            socket.write_all(response.as_bytes())?;
            Ok(serde_json::from_slice(&bytes)?)
        });
        Ok((addr, handle))
    }

    fn app() -> Result<(App, Rc<RefCell<Vec<Value>>>)> {
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        let calls = Rc::new(RefCell::new(Vec::new()));
        let inbox = calls.clone();
        api.mock = Some(Box::new(move |method, body| {
            assert_eq!(method, "sendMessage");
            inbox.borrow_mut().push(body.clone());
            Ok(json!({"message_id":222}))
        }));
        Ok((
            App {
                api,
                store: Store::open(":memory:")?,
                models: None,
                bot: json!({"id":999}),
            },
            calls,
        ))
    }

    #[tokio::test]
    async fn sends_only_text_to_local_service_and_replies_in_original_topic() -> Result<()> {
        let (url, handle) = service("200 OK", "", r#"{"translatedText":"Привет <b>мир</b>!"}"#)?;
        let (app, calls) = app()?;
        let message = json!({
            "chat":{"id":-11},"is_topic_message":true,"message_thread_id":900,
            "from":{"id":8,"username":"private"},"text":"/translate",
            "reply_to_message":{"caption":"Hello world!","message_id":122,"from":{"id":9000}}
        });
        app.context(
            &message["chat"],
            &message["from"],
            &message,
            &json!({}),
            "user",
            1,
        )
        .translate_using("", Some(&url))
        .await?;
        let body = handle.join().unwrap()?;
        assert_eq!(
            body,
            json!({"q":"Hello world!","source":"auto","target":"ru","format":"text"})
        );
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["chat_id"], -11);
        assert_eq!(calls[0]["message_thread_id"], 900);
        assert_eq!(calls[0]["reply_parameters"]["message_id"], 122);
        assert_eq!(calls[0]["text"], "🌐 Перевод · RU\n\nПривет <b>мир</b>!");
        assert!(calls[0].get("parse_mode").is_none());
        assert_eq!(calls[0]["link_preview_options"]["is_disabled"], true);
        Ok(())
    }

    #[tokio::test]
    async fn refuses_redirects_and_falls_back_without_leaking_the_source() -> Result<()> {
        let redirect = TcpListener::bind("127.0.0.1:0")?;
        redirect.set_nonblocking(true)?;
        let location = format!("Location: http://{}/translate\r\n", redirect.local_addr()?);
        let (url, handle) = service(
            "307 Temporary Redirect",
            &location,
            r#"{"translatedText":"bad"}"#,
        )?;
        let (app, calls) = app()?;
        let m =
            json!({"chat":{"id":-11},"from":{"id":8},"reply_to_message":{"text":"secret source"}});
        let cfg = json!({"lang":"en"});
        let ctx = app.context(&m["chat"], &m["from"], &m, &cfg, "user", 1);
        for address in [
            None,
            Some("https://untrusted.invalid/translate"),
            Some(url.as_str()),
        ] {
            ctx.translate_using("fr", address).await?;
        }
        assert_eq!(handle.join().unwrap()?["target"], "fr");
        assert_eq!(redirect.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        ctx.translate_using("en ru", None).await?;
        let calls = calls.borrow();
        assert_eq!(calls.len(), 4);
        for call in &calls[..3] {
            assert!(call["text"].as_str().unwrap().contains("Telegram"));
            assert!(!call.to_string().contains("secret"));
        }
        assert!(calls[3]["text"].as_str().unwrap().contains("/translate"));
        Ok(())
    }
}
