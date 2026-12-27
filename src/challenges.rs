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
    "{MENTION}, подтвердите вход в группу, чтобы начать общение.\nВремя на проверку — {TIMER}.";
pub const BUTTON_LABEL: &str = "Подтвердить вход";
pub const PRESENT_TEXT: &str = "{MENTION}, напишите пару слов о себе прямо в чат. Подойдёт обычное сообщение без ссылок и упоминаний.\nУ вас {TIMER}.";
pub const RULES_TEXT: &str =
    "{MENTION}, прочитайте правила и выберите, принимаете ли вы их.\nВремя на ответ — {TIMER}.";
pub const WEB_TEXT: &str =
    "{MENTION}, откройте проверку по кнопке. После неё вернитесь в группу.\nУ вас {TIMER}.";

pub(crate) fn guard_timeout(cfg: &Value) -> i64 {
    cfg["guardTime"]
        .as_i64()
        .or_else(|| cfg["captchaTime"].as_i64())
        .unwrap_or(180)
        .clamp(15, 240)
}

// Keep units independent of the case required by the administrator's template.
pub fn duration(seconds: i64) -> String {
    let (minutes, rest) = (seconds / 60, seconds % 60);
    match (minutes, rest) {
        (0, n) => format!("{n} с"),
        (n, 0) => format!("{n} мин"),
        (m, s) => format!("{m} мин {s} с"),
    }
}

pub fn format_template(raw: &str, user: &Value, chat: &Value, timeout: i64) -> String {
    expand(raw, user, chat, timeout, true)
}

fn expand(raw: &str, user: &Value, chat: &Value, timeout: i64, html: bool) -> String {
    let literal = |v: &str| if html { escape(v) } else { v.to_owned() };
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?mi:^<protected>[ \t]*\r?\n|<protected>)|\{(?i:MENTION|TIMER|USERNAME|NAME|ID|GROUP|GROUPNAME|TITLE)\}").unwrap()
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
            "{GROUP}" | "{GROUPNAME}" | "{TITLE}" => result.push_str(&title),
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

const SYMBOLS: [(&str, &str); 12] = [
    ("🧭", "компас"),
    ("🎒", "рюкзак"),
    ("📷", "фотоаппарат"),
    ("⛺️", "палатку"),
    ("🚲", "велосипед"),
    ("⛵️", "парусник"),
    ("🎈", "воздушный шар"),
    ("🎸", "гитару"),
    ("🔑", "ключ"),
    ("🌵", "кактус"),
    ("🚁", "вертолёт"),
    ("🍎", "яблоко"),
];

/// The first answer is correct until shuffled. A stored question or its
/// answers take precedence over generated challenges, including old imports.
pub struct Quiz {
    pub prompt: String,
    pub answers: Vec<String>,
    pub generated: bool,
}

impl Quiz {
    pub fn new(cfg: &Value, guard: bool) -> Self {
        let (question_key, answers_key) = if guard {
            ("guardQuestion", "guardAnswers")
        } else {
            ("captchaQuestion", "captchaAnswers")
        };
        let question = value(cfg, question_key, "");
        let stored = cfg[answers_key].as_array().filter(|l| {
            (2..=8).contains(&l.len())
                && l.iter()
                    .all(|v| !text(v).trim().is_empty() && text(v).chars().count() <= 40)
        });
        if question.is_empty() && stored.is_none() {
            let mut symbols = SYMBOLS;
            symbols.shuffle(&mut rand::rng());
            let prompt = format!(
                "{{MENTION}}, найдите {} среди значков.\nВремя на ответ — {{TIMER}}.",
                symbols[0].1
            );
            let answers = symbols[..4]
                .iter()
                .map(|(icon, _)| icon.to_string())
                .collect();
            return Self {
                prompt,
                answers,
                generated: true,
            };
        }
        let answers = match stored {
            Some(list) => list.iter().map(|v| text(v).to_owned()).collect(),
            // These answers accompanied user-defined questions in older exports.
            None => ["🐴", "😀", "❤️", "💎"].map(str::to_string).to_vec(),
        };
        Self {
            prompt: question.to_owned(),
            answers,
            generated: false,
        }
    }

    /// An imported answer set may have no question. Make it playable without
    /// interpreting an answer such as "{NAME}" as an administrator template.
    pub fn render(&self, user: &Value, chat: &Value, timeout: i64, html: bool) -> String {
        let prompt = expand(&self.prompt, user, chat, timeout, html);
        if !prompt.trim().is_empty() {
            return prompt;
        }
        let lead = expand(
            "{MENTION}, выберите кнопку с надписью",
            user,
            chat,
            timeout,
            html,
        );
        let target = if html {
            escape(&self.answers[0])
        } else {
            self.answers[0].clone()
        };
        format!(
            "{lead} «{target}».\nВремя на ответ — {}.",
            duration(timeout)
        )
    }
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
                formatted(
                    "{MENTION}, какой значок совпадает с рисунком?\nВремя на ответ — {TIMER}.",
                ),
                options,
                correct,
            )
        }
        "math" => {
            let (q, answers, correct) = arithmetic();
            (
                formatted(&format!("{{MENTION}}, выберите ответ за {{TIMER}}.\n\n{q}")),
                answers,
                correct,
            )
        }
        "quiz" => {
            let quiz = Quiz::new(cfg, guard);
            protected = crate::rich_text::has_protection(&quiz.prompt);
            let prompt = quiz.render(user, chat, timeout, true);
            let (answers, correct) = shuffled(quiz.answers);
            (prompt, answers, correct)
        }
        "rules" => {
            let body = formatted(value(cfg, "captchaRulesText", RULES_TEXT));
            (
                body,
                vec![
                    value(cfg, "captchaRulesButton", "Принимаю правила").into(),
                    "Не принимаю".into(),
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
            "Подтвердите, что хотите вступить в эту группу.".into(),
            vec!["Подтверждаю заявку".into()],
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
        && !value.starts_with(tgmoderator::commands::PREFIXES)
        && !value.starts_with('@')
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
            assert!(q.body.contains("{TIMER}&lt;X&gt;</a> &lt;&amp;&gt; 3 мин"));
            let guard = question("quiz", &cfg, &Value::Null, &Value::Null, 180, true);
            let expected = SYMBOLS
                .iter()
                .find(|(icon, _)| guard.choices[guard.correct] == *icon)
                .unwrap();
            assert!(guard.body.contains(expected.1));
            assert_eq!(
                guard
                    .choices
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len(),
                4
            );
        }
    }

    #[test]
    fn missing_quiz_prompts_do_not_expand_answer_text_or_confuse_the_two_checks() {
        let input = json!({"captchaAnswers":["{NAME} & <>","не то"],
                           "guardQuestion":"<protected>\nКакой ответ?","guardAnswers":["да","нет"]});
        let user = json!({"id":4,"first_name":"Тест"});
        let group = question("quiz", &input, &user, &Value::Null, 90, false);
        assert_eq!(group.choices[group.correct], "{NAME} & <>");
        assert!(group.body.contains("«{NAME} &amp; &lt;&gt;»"));
        assert!(group.body.contains("1 мин 30 с"));
        assert!(!group.protected);
        let guard = question("quiz", &input, &user, &Value::Null, 90, true);
        assert_eq!(guard.choices[guard.correct], "да");
        assert!(guard.protected && !guard.body.contains("protected"));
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
