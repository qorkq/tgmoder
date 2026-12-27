//! Shared challenge generation for group messages, previews and join requests.
//! Bind shuffled choices to a single question. Never derive the right answer
//! from a client-supplied label or from settings that may already have changed.
use crate::{
    app::{num, text},
    moderation::{escape, name},
};
use rand::{Rng, seq::SliceRandom};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub const BUTTON_TEXT: &str =
    "{MENTION}, нажмите кнопку ниже в течение {TIMER}, чтобы иметь возможность писать в группе👇🏻";
pub const BUTTON_LABEL: &str = "👉🏻 Я не бот! 👈🏻";
pub const QUIZ_TEXT: &str = "{MENTION}, нажмите на эмодзи с лошадью 👇🏻";
pub const QUIZ_OPTIONS: [&str; 4] = ["🐴", "😀", "❤️", "💎"];
pub const PRESENT_TEXT: &str =
    "{MENTION}, представьтесь в течение {TIMER}. Напишите несколько слов о себе в этой группе 👇🏻";
pub const RULES_TEXT: &str =
    "{MENTION}, прочитайте правила группы и примите их в течение {TIMER} 👇🏻";
pub const WEB_TEXT: &str =
    "{MENTION}, пройдите проверку в течение {TIMER}, чтобы писать в группе 👇🏻";

pub fn duration(seconds: i64) -> String {
    match seconds {
        15 | 30 => format!("{seconds} секунд"),
        60 => "1 минуты".into(),
        n if n % 60 == 0 => format!("{} минут", n / 60),
        n => format!("{n} сек."),
    }
}

pub fn format_template(raw: &str, user: &Value, chat: &Value, timeout: i64) -> String {
    expand(raw, user, chat, timeout, true)
}

pub fn plain_template(raw: &str, user: &Value, chat: &Value, timeout: i64) -> String {
    expand(raw, user, chat, timeout, false)
}

fn expand(raw: &str, user: &Value, chat: &Value, timeout: i64, html: bool) -> String {
    let literal = |v: &str| if html { escape(v) } else { v.to_owned() };
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?mi:^<protected>[ \t]*\r?\n|<protected>)|\{(?i:MENTION|TIMER|USERNAME|NAME|ID|GROUP|TITLE)\}").unwrap()
    });
    let id = num(&user["id"]);
    let label = literal(&name(user));
    let name = literal(text(&user["first_name"]));
    let title = literal(text(&chat["title"]));
    let timer = duration(timeout);
    let link = if html {
        format!("<a href=\"tg://user?id={id}\">{label}</a>")
    } else {
        label.clone()
    };
    let mut result = String::new();
    let mut previous = 0;
    for m in TOKEN.find_iter(raw) {
        result.push_str(&literal(&raw[previous..m.start()]));
        match m.as_str().to_ascii_uppercase().as_str() {
            "{MENTION}" => result.push_str(&link),
            "{TIMER}" => result.push_str(&timer),
            "{USERNAME}" => result.push_str(&label),
            "{NAME}" => result.push_str(&name),
            "{GROUP}" | "{TITLE}" => result.push_str(&title),
            "{ID}" => result.push_str(&id.to_string()),
            _ => {}
        }
        previous = m.end();
    }
    result.push_str(&literal(&raw[previous..]));
    result
}

pub fn value<'a>(cfg: &'a Value, key: &str, fallback: &'a str) -> &'a str {
    cfg[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback)
}

pub fn quiz_options(config: &Value, guard: bool) -> Vec<String> {
    let key = if guard {
        "guardAnswers"
    } else {
        "captchaAnswers"
    };
    if let Some(list) = config[key].as_array().filter(|l| {
        (2..=8).contains(&l.len())
            && l.iter()
                .all(|v| !text(v).trim().is_empty() && text(v).chars().count() <= 40)
    }) {
        return list.iter().map(|v| text(v).to_string()).collect();
    }
    QUIZ_OPTIONS.map(str::to_string).to_vec()
}

pub fn shuffled(mut choices: Vec<String>) -> (Vec<String>, usize) {
    let target = choices[0].clone();
    choices.shuffle(&mut rand::rng());
    let correct = choices.iter().position(|v| v == &target).unwrap();
    (choices, correct)
}

pub fn arithmetic() -> (String, Vec<String>, usize) {
    let mut rng = rand::rng();
    let a: i32 = rng.random_range(2..=15);
    let b = rng.random_range(1..=12);
    let sum = a + b;
    let mut answers = vec![sum];
    while answers.len() < 4 {
        let alt = rng.random_range(2..=28);
        if !answers.contains(&alt) {
            answers.push(alt);
        }
    }
    let (choices, correct) = shuffled(answers.iter().map(i32::to_string).collect());
    (format!("Сколько будет {a} + {b}?"), choices, correct)
}

pub struct Question {
    pub protected: bool,
    pub image: Option<Vec<u8>>,
    pub body: String,
    pub choices: Vec<String>,
    pub correct: usize,
}

pub fn question(
    mode: &str,
    cfg: &Value,
    user: &Value,
    chat: &Value,
    timeout: i64,
    guard: bool,
) -> Question {
    let mut protected = false;
    let mut formatted = |raw: &str| {
        protected |= crate::rich_text::has_protection(raw);
        let rendered = format_template(raw, user, chat, timeout);
        if rendered.trim().is_empty() {
            let fallback = match mode {
                "quiz" => QUIZ_TEXT,
                "rules" => RULES_TEXT,
                "presentation" => PRESENT_TEXT,
                "recaptcha" | "turnstile" | "hcaptcha" => WEB_TEXT,
                _ => BUTTON_TEXT,
            };
            format_template(fallback, user, chat, timeout)
        } else {
            rendered
        }
    };
    let mut image = None;
    let (body, choices, correct) = match mode {
        "images" => {
            let (png, options, correct) = crate::image_challenge::generate();
            image = Some(png);
            (
                formatted("{MENTION}, выберите эмодзи, который соответствует картинке 👇🏻"),
                options,
                correct,
            )
        }
        "math" => {
            let (q, answers, correct) = arithmetic();
            (
                formatted(&format!(
                    "{{MENTION}}, решите пример в течение {{TIMER}} 👇🏻\n\n{q}"
                )),
                answers,
                correct,
            )
        }
        "quiz" => {
            let (answers, correct) = shuffled(quiz_options(cfg, guard));
            let key = if guard {
                "guardQuestion"
            } else {
                "captchaQuestion"
            };
            (formatted(value(cfg, key, QUIZ_TEXT)), answers, correct)
        }
        "rules" => {
            let body = formatted(value(cfg, "captchaRulesText", RULES_TEXT));
            (
                body,
                vec![
                    value(cfg, "captchaRulesButton", "✅ Принимаю правила").into(),
                    "❌ Отказываюсь".into(),
                ],
                0,
            )
        }
        "presentation" => (
            formatted(value(cfg, "captchaPresentationText", PRESENT_TEXT)),
            vec![],
            0,
        ),
        "recaptcha" | "turnstile" | "hcaptcha" => {
            (formatted(value(cfg, "captchaWebText", WEB_TEXT)), vec![], 0)
        }
        "guard_button" => (
            "Нажмите кнопку, чтобы подтвердить заявку.".into(),
            vec!["✅ Подтвердить заявку".into()],
            0,
        ),
        _ => (
            formatted(value(cfg, "captchaText", BUTTON_TEXT)),
            vec![value(cfg, "captchaButton", BUTTON_LABEL).into()],
            0,
        ),
    };
    Question {
        protected,
        image,
        body: format!("<b>{body}</b>"),
        choices,
        correct,
    }
}

pub fn restriction(presentation: bool) -> Value {
    let mut p = crate::app::permissions(false);
    p["can_send_messages"] = serde_json::json!(presentation);
    p
}

pub fn adequate_introduction(m: &Value) -> bool {
    let value = text(&m["text"]).trim();
    value.chars().filter(|c| c.is_alphabetic()).count() >= 3
        && !value.starts_with(['/', '!', '.', '@'])
        && m["forward_origin"].is_null()
        && m["via_bot"].is_null()
        && !m["entities"].as_array().is_some_and(|entities| {
            entities.iter().any(|e| {
                matches!(
                    text(&e["type"]),
                    "url" | "text_link" | "bot_command" | "mention" | "email" | "phone_number"
                )
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_the_first_configured_answer_is_correct_after_shuffling() {
        let cfg = json!({"captchaQuestion":"{MENTION} <&> {TIMER}","captchaAnswers":["первый","второй","третий"]});
        for _ in 0..50 {
            let q = question(
                "quiz",
                &cfg,
                &json!({"id":4,"first_name":"{TIMER}<X>"}),
                &Value::Null,
                180,
                false,
            );
            assert_eq!(q.choices[q.correct], "первый");
            assert!(
                q.body
                    .contains("{TIMER}&lt;X&gt;</a> &lt;&amp;&gt; 3 минут")
            );
            let guard = question("quiz", &cfg, &Value::Null, &Value::Null, 180, true);
            assert_eq!(guard.choices[guard.correct], "🐴");
        }
    }

    #[test]
    fn introduction_needs_original_text() {
        assert!(adequate_introduction(&json!({"text":"Привет! Я Андрей."})));
        for m in [
            json!({"text":"/help"}),
            json!({"text":"🌸"}),
            json!({"text":"Привет","forward_origin":{}}),
            json!({"text":"https://example.com","entities":[{"type":"url"}]}),
        ] {
            assert!(!adequate_introduction(&m));
        }
    }
}
