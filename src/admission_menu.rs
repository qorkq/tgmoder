//! Admission controls. The challenge after joining and the guard for pending
//! requests have separate switches, messages, answers and penalties.
use crate::{
    app::{num, text},
    challenges::{self, value},
    moderation::escape,
};
use serde_json::{Value, json};
use std::fmt::Write;

const MODES: &[(&str, &str, &str)] = &[
    (
        "button",
        "Кнопка",
        "Участник нажимает кнопку в сообщении бота.",
    ),
    (
        "recaptcha",
        "reCAPTCHA",
        "Нужно открыть проверку Google reCAPTCHA и подтвердить, что вы человек.",
    ),
    (
        "presentation",
        "Презентация",
        "Участник пишет о себе в группе. До этого можно отправлять только текст.",
    ),
    (
        "rules",
        "Правила",
        "Бот показывает правила. Их нужно принять до окончания таймера. Отказ считается неудачной попыткой.",
    ),
    (
        "math",
        "Пример",
        "Участник выбирает правильный ответ на арифметический пример.",
    ),
    (
        "quiz",
        "Викторина",
        "Участник отвечает на ваш вопрос. Порядок вариантов каждый раз меняется.",
    ),
];
const LEVELS: &[(&str, &str, &str)] = &[
    (
        "turnstile",
        "Уровень 1",
        "Проверка Cloudflare Turnstile. Обычно проходит без дополнительных действий.",
    ),
    (
        "hcaptcha",
        "Уровень 2",
        "Проверка hCaptcha. Участнику может понадобиться выбрать изображения.",
    ),
    (
        "quiz",
        "Викторина",
        "Настраиваемый вопрос с вариантами ответа.",
    ),
    (
        "math",
        "Пример",
        "Нужно выбрать правильный результат арифметического действия.",
    ),
    (
        "images",
        "Изображения",
        "Нужно найти эмодзи, соответствующий изображению.",
    ),
];
const TIMES: &[(i64, &str)] = &[
    (15, "15 сек"),
    (30, "30 сек"),
    (60, "1 мин"),
    (120, "2 мин"),
    (180, "3 мин"),
    (300, "5 мин"),
    (600, "10 мин"),
    (900, "15 мин"),
    (1200, "20 мин"),
    (1800, "30 мин"),
];

fn option(cfg: &Value, guard: bool) -> (&'static str, &'static str, &'static str) {
    let (key, list) = if guard {
        ("guardMode", LEVELS)
    } else {
        ("captchaMode", MODES)
    };
    let default = if guard && cfg["botGuard"] == true && cfg["guardCaptcha"] == true {
        "math"
    } else {
        list[0].0
    };
    list.iter()
        .find(|(k, _, _)| *k == value(cfg, key, default))
        .copied()
        .unwrap_or(list[0])
}

fn flag(on: bool) -> &'static str {
    if on { "Вкл ✅" } else { "Выкл ❌" }
}
fn chosen(label: &str, active: bool) -> String {
    if active {
        format!("{label} ✅")
    } else {
        label.into()
    }
}
fn page(body: &str, rows: Vec<Vec<Value>>) -> Value {
    json!({"text":body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true},"reply_markup":{"inline_keyboard":rows}})
}

struct Menu<'a> {
    id: i64,
    cfg: &'a Value,
    open: &'a str,
}
impl Menu<'_> {
    fn button(&self, kind: &str, key: &str, label: &str) -> Value {
        json!({"text":label,"callback_data":format!("{kind}:{}:{key}",self.id)})
    }
    fn go(&self, key: &str, label: &str) -> Value {
        self.button("s", key, label)
    }
    fn back(&self, key: &str) -> Vec<Value> {
        vec![self.go(key, "🔙 Назад")]
    }
    fn edit(&self, key: &str, label: &str) -> Value {
        self.button("e", key, label)
    }
    fn set(&self, key: &str, label: &str) -> Value {
        self.button("t", key, label)
    }
    fn expand(&self, key: &str, parent: &str, title: &str) -> Vec<Value> {
        let active = self.open == key;
        let mut b = if active {
            self.go(parent, &format!("» {title} «"))
        } else {
            self.go(key, title)
        };
        if active {
            b["style"] = json!("primary");
        }
        vec![b]
    }
    fn mode_rows(&self, guard: bool) -> Vec<Vec<Value>> {
        let (key, list) = if guard {
            ("guardMode", LEVELS)
        } else {
            ("captchaMode", MODES)
        };
        let current = option(self.cfg, guard).0;
        let choices: Vec<Value> = list
            .iter()
            .enumerate()
            .map(|(i, (k, title, _))| {
                self.set(
                    &format!("{key}.{k}"),
                    &chosen(&format!("{} {title}", i + 1), *k == current),
                )
            })
            .collect();
        choices.chunks(2).map(|p| p.to_vec()).collect()
    }
    fn captcha(&self) -> Value {
        let c = self.cfg;
        let on = c["captcha"] == true;
        let mut body = format!(
            "🧠 <b>Капча</b>\n\nПри вступлении в группу участник должен подтвердить, что он не робот. Если время истечёт или ответ окажется неверным, бот применит выбранное наказание.\n\n<b>Статус:</b> {}",
            flag(on)
        );
        if !on {
            return page(
                &body,
                vec![
                    vec![self.set("captcha.on", "✅ Активировать")],
                    vec![self.button("try", "captcha", "🧪 Проверить на себе")],
                    self.back("main"),
                ],
            );
        }
        let (mode, title, description) = option(c, false);
        let seconds = num(&c["captchaTime"]);
        let timer = TIMES
            .iter()
            .find(|(n, _)| *n == seconds)
            .map(|(_, v)| v.to_string())
            .unwrap_or_else(|| format!("{seconds} сек"));
        let action = match text(&c["captchaAction"]) {
            "ban" => "🚷 Заблокировать",
            "kick" => "❗️ Исключить",
            _ => "🔇 Ограничить",
        };
        let _ = write!(
            body,
            "\n🗂 <b>Режим:</b> {title}\n└ {description}\n🕒 <b>Время:</b> {timer}\n⛔️ <b>Наказание:</b> {action}"
        );
        if self.open == "cap_time" {
            body.push_str("\n\nСколько времени дать участнику на прохождение капчи?");
        }
        if self.open == "cap_penalty" && c["captchaAction"] != "kick" {
            let duration = c["captchaDuration"].as_i64().unwrap_or(num(&c["duration"]));
            let _ = write!(
                body,
                "\n└ {}",
                if duration == 0 {
                    "Без срока".to_string()
                } else {
                    format!("{duration} сек.")
                }
            );
        }
        let mut rows = vec![
            vec![self.set("captcha.off", "❌ Отключить ❌")],
            self.expand("cap_modes", "captcha", "🗂 Режим 🗂"),
        ];
        if self.open == "cap_modes" {
            rows.extend(self.mode_rows(false));
        }
        rows.push(self.expand("cap_time", "captcha", "🕒 Время 🕒"));
        if self.open == "cap_time" {
            let times = TIMES
                .iter()
                .map(|(t, label)| {
                    self.set(&format!("captchaTime.{t}"), &chosen(label, seconds == *t))
                })
                .collect::<Vec<_>>();
            rows.extend(times.chunks(2).map(|r| r.to_vec()));
        }
        rows.push(self.expand("cap_penalty", "captcha", "⛔️ Наказание ⛔️"));
        if self.open == "cap_penalty" {
            let choice = |k: &str, v: &str| {
                self.set(
                    &format!("captchaAction.{k}"),
                    &chosen(v, c["captchaAction"] == k),
                )
            };
            rows.push(vec![
                choice("ban", "🚷 Заблокировать"),
                choice("mute", "🔇 Ограничить"),
            ]);
            rows.push(vec![choice("kick", "❗️ Исключить")]);
            if c["captchaAction"] != "kick" {
                rows.push(vec![
                    self.edit("captchaDuration", "⏱ Длительность наказания"),
                ]);
            }
        }
        if mode != "math" {
            rows.push(vec![self.go(
                "cap_edit",
                if mode == "quiz" {
                    "✍🏻 Изменить вопрос"
                } else {
                    "✍🏻 Настроить сообщение ✍🏻"
                },
            )]);
        }
        rows.push(vec![self.button("try", "captcha", "🧪 Проверить на себе")]);
        rows.push(vec![self.go("cap_topic", "🗂 Выбрать Тему 🆕")]);
        rows.push(vec![self.set(
            "captchaDeleteService",
            &format!(
                "🗑 Удалить системное сообщение {}",
                if c["captchaDeleteService"] == true {
                    "✅"
                } else {
                    "✖️"
                }
            ),
        )]);
        rows.push(self.back("main"));
        page(&body, rows)
    }

    fn edit_message(&self, guard: bool) -> Value {
        let mode = option(self.cfg, guard).0;
        let (field, button) = text_fields(mode, guard);
        let mut body=if mode=="quiz"{"✍🏻 <b>Изменить вопрос</b>\n\nУкажите вопрос и от 2 до 8 вариантов ответа, каждый с новой строки. Первый ответ считается правильным. Бот перемешивает варианты."}else{"✍🏻 <b>Настроить сообщение</b>\n\nИзмените текст или подпись кнопки. Подстановки <code>{MENTION}</code> и <code>{TIMER}</code> заменяются на имя участника и время проверки."}.to_owned();
        if mode == "quiz" {
            let _ = write!(
                body,
                "\n\n<b>Вопрос</b>\n{}",
                escape(value(self.cfg, field, challenges::QUIZ_TEXT))
            );
            for (i, v) in challenges::quiz_options(self.cfg, guard).iter().enumerate() {
                let _ = write!(body, "\n{} {}", if i == 0 { "✅" } else { "•" }, escape(v));
            }
        }
        let preview = if guard {
            "guard_preview"
        } else {
            "cap_preview"
        };
        let mut rows = vec![vec![
            self.edit(
                field,
                if mode == "quiz" {
                    "Вопрос"
                } else {
                    "Текст"
                },
            ),
            self.go(preview, "👀 Просмотр"),
        ]];
        if let Some(key) = button {
            rows.push(vec![
                self.edit(
                    key,
                    if mode == "quiz" {
                        "Ответы"
                    } else {
                        "Кнопка"
                    },
                ),
                self.go(preview, "👀 Просмотр"),
            ]);
        }
        rows.push(self.back(if guard { "guard_captcha" } else { "captcha" }));
        page(&body, rows)
    }

    fn guard(&self) -> Value {
        let c = self.cfg;
        let private = private_welcome(c);
        let ban = c["guardPenalty"] == "ban";
        let mut body = format!(
            "🕵️‍♂️ <b>Бот-страж</b>\n\nПеред вступлением в группу бот проверяет заявку в мини-приложении Telegram. Для обычных заявок проверка доступна в личном чате с ботом.\n\n📜 <b>Правила</b>\n└ {}\n🧠 <b>Капча</b>\n└ {}\n💬 <b>Приветствие</b>\n└ {}\n⛔️ <b>Наказание</b>\n└ {}",
            flag(c["guardRules"] == true),
            flag(c["guardCaptcha"] == true),
            if private {
                "Личный чат 👤"
            } else {
                "Группа 👥"
            },
            if ban {
                "Заблокировать 🚷"
            } else {
                "Отклонить запрос на вступление 🙅‍♂️"
            }
        );
        let mut rows = vec![
            vec![
                self.go("guard_rules", "📜 Правила"),
                self.go("guard_captcha", "🧠 Капча"),
            ],
            self.expand("guard_welcome", "guard", "💬 Приветствие"),
        ];
        if self.open == "guard_welcome" {
            body.push_str(
                "\n\nЕсли приветствие включено, выберите, куда отправлять его участнику.",
            );
            rows.push(vec![
                self.set(
                    "guardWelcomeLocation.private",
                    &chosen("👤 Личный чат", private),
                ),
                self.set("guardWelcomeLocation.group", &chosen("👥 Группа", !private)),
            ]);
        }
        rows.push(self.expand("guard_penalty", "guard", "⛔️ Наказание"));
        if self.open == "guard_penalty" {
            body.push_str("\n\nЧто делать при отказе, неверном ответе или истечении времени? В ручном режиме решение остаётся за администраторами. Если участник уже принят в группу, бот не заблокирует его по старой заявке.");
            rows.push(vec![
                self.set("guardPenalty.decline", &chosen("🙅‍♂️ Отклонить", !ban)),
                self.set("guardPenalty.ban", &chosen("🚷 Заблокировать", ban)),
            ]);
        }
        if c["botGuard"] == true && c["guardRules"] != true && c["guardCaptcha"] != true {
            rows.push(vec![
                self.set("botGuard.off", "Отключить подтверждение заявки"),
            ]);
        }
        rows.push(vec![self.button("try", "guard", "🧪 Проверить на себе")]);
        rows.push(vec![
            self.go("guard_diagnostics", "🛠 Проверить подключение"),
        ]);
        rows.push(vec![self.go("guard_stats.7", "📊 Статистика проверок")]);
        rows.push(self.back("main"));
        page(&body, rows)
    }

    fn guard_check(&self, rules: bool) -> Value {
        let (key, parent, prefix) = if rules {
            ("guardRules", "guard_rules", "📜 Правила")
        } else {
            ("guardCaptcha", "guard_captcha", "Капча 🧠")
        };
        let on = self.cfg[key] == true;
        let mut body = format!(
            "🕵️‍♂️ <b>Бот-страж • {prefix}</b>\n\n💡 <b>Статус:</b> {}",
            flag(on)
        );
        if rules {
            body.push_str("\n\nУчастнику нужно принять правила группы. При отказе бот применит выбранное наказание.");
        } else {
            let (_, title, desc) = option(self.cfg, true);
            let _ = write!(body, "\n🗂 <b>Режим:</b> {title}\n└ {desc}");
        }
        let status = if rules {
            "guard_rule_status"
        } else {
            "guard_status"
        };
        let mut rows = vec![self.expand(status, parent, "💡 Статус ⤵️")];
        if self.open == status {
            rows.push(vec![
                self.set(&format!("{key}.on"), &chosen("Включить", on)),
                self.set(&format!("{key}.off"), &chosen("Выключить", !on)),
            ]);
        }
        if rules {
            rows.push(vec![self.go("rules", "✍🏻 Настроить правила")]);
        } else {
            rows.push(self.expand("guard_modes", parent, "🗂 Режим ⤵️"));
            if self.open == "guard_modes" {
                rows.extend(self.mode_rows(true));
            }
            if option(self.cfg, true).0 == "quiz" {
                rows.push(vec![self.go("guard_edit", "✍🏻 Изменить вопрос")]);
            }
        }
        if !rules {
            rows.push(vec![self.button("try", "level", "🧪 Проверить на себе")]);
        }
        rows.push(self.back("guard"));
        page(&body, rows)
    }

    fn approval(&self) -> Value {
        let mode = text(&self.cfg["approval"]);
        let status = match mode {
            "auto" => "Вкл ✅",
            "captcha" => "С примером",
            "manual" => "Вручную",
            "decline" => "Отклонять",
            _ => "Выкл ❌",
        };
        let welcome = match text(&self.cfg["approvalWelcome"]) {
            "private" => ("private", "В личку при одобрении"),
            "immediate" => ("immediate", "В личку при отправке заявки"),
            _ => ("group", "В группу после вступления"),
        };
        let mut body = format!(
            "📬 <b>Режим одобрения</b>\n\nВключите автоматическое одобрение заявок. Если активна групповая капча, сначала бот отправит проверку в личный чат.\n\n🔒 <b>Автоодобрение:</b> {status}\n💬 <b>Приветствие:</b> {}",
            welcome.1
        );
        let mut rows = vec![self.expand("approval_auto", "approval", "🔒 Автоодобрение ⤵️")];
        let choice = |k: &str, l: &str| self.set(&format!("approval.{k}"), &chosen(l, mode == k));
        if self.open == "approval_auto" {
            rows.push(vec![choice("off", "Выкл"), choice("auto", "Вкл")]);
        }
        rows.push(self.expand("approval_welcome", "approval", "💬 Приветствие ⤵️"));
        if self.open == "approval_welcome" {
            body.push_str("\n\nМожно отправить приветствие сразу, даже если заявку одобряет администратор. Заявитель увидит текст и вложения до проверки. Не помещайте туда закрытые ссылки. Для стража место приветствия при одобрении выбирается в его настройках.");
            if self.cfg["welcomeOn"] != true {
                body.push_str(
                    "\n\n⚠️ Приветствие сейчас выключено. Включите его в разделе «Приветствие».",
                )
            }
            for (id, label) in [
                ("group", "👥 В группу после вступления"),
                ("private", "👤 В личку при одобрении ботом"),
                ("immediate", "📩 Сразу после заявки"),
            ] {
                rows.push(vec![self.set(
                    &format!("approvalWelcome.{id}"),
                    &chosen(label, welcome.0 == id),
                )]);
            }
            rows.push(vec![self.go("welcome", "✍🏻 Настроить приветствие")]);
        }
        rows.push(self.expand("approval_more", "approval", "⚙️ Дополнительно"));
        if self.open == "approval_more" {
            rows.push(vec![
                choice("manual", "Вручную"),
                choice("captcha", "С примером"),
            ]);
            rows.push(vec![choice("decline", "Отклонять все заявки")]);
        }
        rows.push(self.back("main"));
        page(&body, rows)
    }
}

fn text_fields(mode: &str, guard: bool) -> (&'static str, Option<&'static str>) {
    match mode {
        "quiz" if guard => ("guardQuestion", Some("guardAnswers")),
        "quiz" => ("captchaQuestion", Some("captchaAnswers")),
        "presentation" => ("captchaPresentationText", None),
        "rules" => ("captchaRulesText", Some("captchaRulesButton")),
        "recaptcha" => ("captchaWebText", Some("captchaWebButton")),
        _ => ("captchaText", Some("captchaButton")),
    }
}

pub fn private_welcome(cfg: &Value) -> bool {
    cfg["guardWelcomeLocation"]
        .as_str()
        .map(|s| s == "private")
        .unwrap_or(cfg["guardWelcome"] != false)
}

pub fn render(group: i64, cfg: &Value, open: &str) -> Option<Value> {
    if cfg["lang"] == "en" {
        return None;
    }
    let m = Menu {
        id: group,
        cfg,
        open,
    };
    Some(match open {
        "captcha" | "cap_modes" | "cap_time" | "cap_penalty" => m.captcha(),
        "cap_topic" => page(
            "🗂 <b>Выбрать тему</b>\n\nОтправьте /topic_captcha в нужной теме группы. Чтобы вернуть капчу в общий чат, отправьте <code>/topic_captcha reset</code>.",
            vec![m.back("captcha")],
        ),
        "cap_edit" | "guard_edit" => m.edit_message(open == "guard_edit"),
        "guard" | "guard_penalty" | "guard_welcome" => m.guard(),
        "guard_rules" | "guard_rule_status" => m.guard_check(true),
        "guard_captcha" | "guard_status" | "guard_modes" => m.guard_check(false),
        "approval" | "approval_auto" | "approval_more" | "approval_welcome" => m.approval(),
        _ => return None,
    })
}

pub fn preview(group: &Value, user: &Value, cfg: &Value, guard: bool) -> Value {
    let id = num(&group["id"]);
    let mode = option(cfg, guard).0;
    let q = challenges::question(mode, cfg, user, group, num(&cfg["captchaTime"]), guard);
    let mut body = q.body;
    if mode == "rules" {
        let rules = crate::app::render(
            value(cfg, "rules", "Правила группы пока не опубликованы."),
            user,
            group,
        );
        body.push_str(&format!(
            "\n\n{}",
            escape(&rules.chars().take(1000).collect::<String>())
        ));
    }
    let buttons: Vec<Value> = q
        .choices
        .iter()
        .map(|label| json!({"text":label,"callback_data":format!("demo:{id}:noop")}))
        .collect();
    let mut rows: Vec<Vec<Value>> = buttons.chunks(4).map(|row| row.to_vec()).collect();
    if mode == "recaptcha" {
        rows.push(vec![json!({"text":value(cfg,"captchaWebButton","Пройти проверку"),"callback_data":format!("demo:{id}:noop")})]);
    }
    let back = if guard { "guard_edit" } else { "cap_edit" };
    rows.push(vec![
        json!({"text":"🔙 Назад","callback_data":format!("s:{id}:{back}")}),
    ]);
    page(&body, rows)
}

pub fn prompt(key: &str) -> Option<String> {
    let instructions = match key {
        "captchaAnswers" | "guardAnswers" => {
            "Пришлите от 2 до 8 разных ответов. Каждый с новой строки, правильный первым. В одном ответе до 40 символов."
        }
        "captchaButton" | "captchaRulesButton" | "captchaWebButton" => {
            "Пришлите новую подпись кнопки одной строкой до 60 символов."
        }
        "captchaText"
        | "captchaRulesText"
        | "captchaPresentationText"
        | "captchaWebText"
        | "captchaQuestion"
        | "guardQuestion" => {
            "Пришлите новый текст одним сообщением до 700 символов. Подстановки — {MENTION}, {TIMER}, {NAME}, {USERNAME}, {ID}, {GROUP}."
        }
        "captchaDuration" => {
            "Пришлите длительность наказания, например 15м или 2ч 30м. Для бессрочного действия отправьте 0."
        }
        _ => return None,
    };
    Some(format!(
        "{instructions}\n\nДля возврата к исходному значению отправьте «-». Для отмены — /cancel."
    ))
}

pub fn change(
    cfg: &Value,
    key: &str,
    input: Option<&str>,
) -> Option<Result<(Value, String), String>> {
    let (field, choice) = key.split_once('.').unwrap_or((key, ""));
    let mut next = cfg.clone();
    if let Some(raw) = input.map(str::trim)
        && prompt(field).is_some()
    {
        if !choice.is_empty() || raw.is_empty() {
            return Some(Err("Пришлите текст одним сообщением.".into()));
        }
        let dest = if field == "captchaDuration" {
            "cap_penalty"
        } else if field.starts_with("guard") {
            "guard_edit"
        } else {
            "cap_edit"
        };
        if raw == "-" {
            next.as_object_mut()?.remove(field);
        } else if field.ends_with("Answers") {
            let answers = raw.lines().map(str::trim).collect::<Vec<_>>();
            let unique = answers
                .iter()
                .map(|s| s.to_lowercase())
                .collect::<std::collections::BTreeSet<_>>();
            if !(2..=8).contains(&answers.len())
                || unique.len() != answers.len()
                || answers.iter().any(|a| {
                    a.is_empty() || a.chars().count() > 40 || a.chars().any(char::is_control)
                })
            {
                return Some(Err(
                    "Нужно от 2 до 8 разных ответов длиной до 40 символов. Каждый с новой строки."
                        .into(),
                ));
            }
            next[field] = json!(answers);
        } else if field == "captchaDuration" {
            let Some(seconds) = tgmoderator::commands::duration_seconds(raw) else {
                return Some(Err("Укажите 0 или срок от 30 секунд до 365 дней.".into()));
            };
            next[field] = json!(seconds);
        } else {
            if field.ends_with("Button")
                && (raw.chars().count() > 60 || raw.chars().any(char::is_control))
            {
                return Some(Err(
                    "Подпись кнопки должна занимать одну строку до 60 символов.".into(),
                ));
            }
            if raw.chars().count() > 700 || raw.matches('{').count() > 10 {
                return Some(Err("Допустимо до 700 символов и до 10 подстановок.".into()));
            }
            next[field] = json!(raw);
        }
        return Some(Ok((next, dest.into())));
    }
    if input.is_some() {
        return None;
    }
    let dest = match field {
        "captchaMode" | "guardMode" => {
            let guard = field == "guardMode";
            let options = if guard { LEVELS } else { MODES };
            if !options.iter().any(|(k, _, _)| *k == choice) {
                return Some(Err("Кнопка устарела.".into()));
            }
            if (!guard || cfg["guardCaptcha"] == true)
                && let Some(message) = crate::web_config::missing(choice)
            {
                return Some(Err(message));
            }
            next[field] = json!(choice);
            if guard { "guard_captcha" } else { "captcha" }
        }
        "captchaTime" if !choice.is_empty() => {
            let n = choice.parse::<i64>().unwrap_or_default();
            if !TIMES.iter().any(|(v, _)| *v == n) {
                return Some(Err("Кнопка устарела.".into()));
            }
            next[field] = json!(n);
            "captcha"
        }
        "captchaDeleteService" if choice.is_empty() => {
            next[field] = json!(cfg[field] != true);
            "captcha"
        }
        "approvalWelcome" if matches!(choice, "group" | "private" | "immediate") => {
            next[field] = json!(choice);
            "approval_welcome"
        }
        "guardPenalty" if matches!(choice, "decline" | "ban") => {
            next[field] = json!(choice);
            "guard"
        }
        "guardWelcomeLocation" if matches!(choice, "private" | "group") => {
            next[field] = json!(choice);
            next["guardWelcome"] = json!(choice == "private");
            "guard"
        }
        "guardRules" | "guardCaptcha" if matches!(choice, "on" | "off") => {
            if field == "guardCaptcha" && choice == "on" {
                let mode = option(cfg, true).0;
                if let Some(message) = crate::web_config::missing(mode) {
                    return Some(Err(message));
                }
                next["guardMode"] = json!(mode);
            }
            next[field] = json!(choice == "on");
            next["botGuard"] = json!(next["guardRules"] == true || next["guardCaptcha"] == true);
            if field == "guardRules" {
                "guard_rules"
            } else {
                "guard_captcha"
            }
        }
        "captcha" if choice == "on" => {
            if let Some(message) = crate::web_config::missing(option(cfg, false).0) {
                return Some(Err(message));
            }
            next[field] = json!(true);
            "captcha"
        }
        _ => return None,
    };
    Some(Ok((next, dest.into())))
}
