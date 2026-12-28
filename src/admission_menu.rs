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
        "Чтобы начать писать, достаточно нажать одну кнопку.",
    ),
    (
        "turnstile",
        "Cloudflare Turnstile",
        "Из группы новичок перейдёт в личный чат со мной и откроет проверку Cloudflare. Пройти её за другого участника нельзя.",
    ),
    (
        "hcaptcha",
        "hCaptcha",
        "Новичок откроет задание в личном чате со мной. Сервис может попросить выбрать несколько изображений.",
    ),
    (
        "recaptcha",
        "reCAPTCHA",
        "Проверка Google откроется в мини-приложении через личный чат.",
    ),
    (
        "presentation",
        "Знакомство",
        "Новичок представляется в чате обычным текстом без ссылок и упоминаний.",
    ),
    (
        "rules",
        "Правила",
        "Новичок читает правила и решает, принимает ли их. Отказ завершает проверку.",
    ),
    (
        "math",
        "Пример",
        "Покажу пример на сложение и четыре варианта ответа.",
    ),
    (
        "quiz",
        "Викторина",
        "Можно задать свой вопрос или оставить случайное задание со значками.",
    ),
];
const LEVELS: &[(&str, &str, &str)] = &[
    (
        "turnstile",
        "Cloudflare Turnstile",
        "Проверка Cloudflare откроется в мини-приложении.",
    ),
    (
        "hcaptcha",
        "hCaptcha",
        "Сервис может попросить выбрать несколько изображений.",
    ),
    (
        "quiz",
        "Викторина",
        "Случайное задание со значками или ваш вопрос с вариантами ответа.",
    ),
    (
        "math",
        "Пример",
        "Заявитель складывает два числа и выбирает один из четырёх ответов.",
    ),
    (
        "images",
        "Изображения",
        "Заявитель выбирает значок, который изображён на картинке.",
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

/// Both the live menu and the private trial picker use the same allow-list.
pub(crate) fn trial_option(scope: &str) -> Option<(&'static str, bool, &'static str)> {
    let (parent, name) = scope.split_once('.')?;
    let (list, guard) = match parent {
        "try_cap" => (MODES, false),
        "try_guard" => (LEVELS, true),
        _ => return None,
    };
    list.iter()
        .find(|(key, _, _)| *key == name)
        .map(|(key, title, _)| (*key, guard, *title))
}

fn option(cfg: &Value, guard: bool) -> (&'static str, &'static str, &'static str) {
    let (key, list) = if guard {
        ("guardMode", LEVELS)
    } else {
        ("captchaMode", MODES)
    };
    let default = if guard { "math" } else { "button" };
    list.iter()
        .find(|(k, _, _)| *k == value(cfg, key, default))
        .copied()
        .unwrap_or_else(|| *list.iter().find(|(k, ..)| *k == default).unwrap())
}

pub(crate) fn selected_mode(cfg: &Value, guard: bool) -> &'static str {
    option(cfg, guard).0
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
            self.go(parent, &format!("⌃ {title}"))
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
        let mut rows = vec![];
        let mut local = vec![];
        for &(mode, title, _) in list {
            let provider = crate::web::provider::Provider::parse(mode).is_some();
            let title = if crate::web_config::missing(mode).is_some() {
                format!("🔒 {title}")
            } else {
                title.to_owned()
            };
            let b = self.set(&format!("{key}.{mode}"), &chosen(&title, mode == current));
            if provider {
                rows.push(vec![b]);
            } else {
                local.push(b);
            }
        }
        let mut paired = local.chunks(2).map(<[Value]>::to_vec).collect::<Vec<_>>();
        paired.extend(rows);
        paired
    }

    fn trials(&self, guard: bool) -> Value {
        let (choices, prefix, parent) = if guard {
            (LEVELS, "try_guard", "guard_captcha")
        } else {
            (MODES, "try_cap", "captcha")
        };
        let mut body = if guard {
            "🧪 <b>Задания стража</b>\n\nВыберите задание для пробы в личном чате. Настройки группы и заявки останутся без изменений. Если хотите проверить весь путь с принятием правил, вернитесь к стражу и нажмите «Проверить на себе».".to_owned()
        } else {
            "🧪 <b>Капча для новичков</b>\n\nВыберите задание для пробы в личном чате. Права участников и способ проверки в группе останутся без изменений.".to_owned()
        };
        let mut rows = vec![];
        let mut unavailable = vec![];
        for &(mode, label, _) in choices {
            if crate::web_config::missing(mode).is_some() {
                unavailable.push(label);
                continue;
            }
            if mode == "rules" && !crate::web::rules::telegram_ready(self.cfg) {
                body.push_str(
                    "\n\nЧтобы попробовать принятие правил, добавьте их в разделе «Правила».",
                );
                continue;
            }
            let mut item = self.button("try", &format!("{prefix}.{mode}"), label);
            if option(self.cfg, guard).0 == mode {
                item["style"] = json!("primary");
            }
            rows.push(vec![item]);
        }
        if !unavailable.is_empty() {
            let _ = write!(
                body,
                "\n\nБез ключей недоступны эти варианты — {}.",
                unavailable.join(", ")
            );
        }
        body.push_str("\n\nНовая проба завершит предыдущую.");
        rows.push(self.back(parent));
        page(&body, rows)
    }

    fn explain_web(&self, body: &mut String, guard: bool) {
        let options = if guard { LEVELS } else { MODES };
        if options
            .iter()
            .any(|(mode, ..)| crate::web_config::missing(mode).is_some())
        {
            body.push_str("\n\n🔒 Для вариантов с замком нужны адрес HTTPS и ключи сервиса. Остальные задания можно пройти прямо в Telegram.");
        }
    }

    fn captcha(&self) -> Value {
        let c = self.cfg;
        let on = c["captcha"] == true;
        let mut body = if on {
            "<b>Капча включена</b>\n\nПока новичок проходит проверку, я ограничиваю его права в группе.".to_owned()
        } else {
            "<b>Капча выключена</b>\n\nПосле входа в группу новичку можно предложить задание. Вы выбираете способ проверки, время на ответ и действие при ошибке или опоздании.\n\nВ пробном режиме задание увидите только вы. Права участников не изменятся.".to_owned()
        };
        let (mode, title, description) = option(c, false);
        let seconds = num(&c["captchaTime"]);
        let timer = challenges::duration(seconds);
        let action = match text(&c["captchaAction"]) {
            "ban" => "бан",
            "kick" => "исключение из группы",
            _ => "мут",
        };
        let _ = write!(
            body,
            "\n\n<b>{title}</b>\n{description}\n\nВремя на ответ — <b>{timer}</b>\nЕсли проверка не пройдена — <b>{action}</b>"
        );
        if c["captchaAction"] != "kick" {
            let duration = c["captchaDuration"].as_i64().unwrap_or(num(&c["duration"]));
            let amount = match duration {
                0 => "бессрочно".to_owned(),
                n if n % 86400 == 0 => format!("{} дн.", n / 86400),
                n if n % 3600 == 0 => format!("{} ч", n / 3600),
                n => challenges::duration(n),
            };
            let _ = write!(body, " · {amount}");
        }
        let mut rows = vec![
            vec![if on {
                self.set("captcha.off", "Выключить капчу")
            } else {
                self.set("captcha.on", "Включить капчу")
            }],
            self.expand("cap_modes", "captcha", "🧩 Способ проверки"),
        ];
        if self.open == "cap_modes" {
            self.explain_web(&mut body, false);
            rows.extend(self.mode_rows(false));
        }
        rows.push(self.expand("cap_time", "captcha", "⏱ Время на ответ"));
        if self.open == "cap_time" {
            let times = TIMES
                .iter()
                .map(|(t, label)| {
                    self.set(&format!("captchaTime.{t}"), &chosen(label, seconds == *t))
                })
                .collect::<Vec<_>>();
            rows.extend(times.chunks(2).map(|r| r.to_vec()));
        }
        rows.push(self.expand("cap_penalty", "captcha", "⚠️ Если проверка не пройдена"));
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
                rows.push(vec![self.edit("captchaDuration", "⏱ Срок ограничения")]);
            }
        }
        if mode != "math" {
            rows.push(vec![self.go(
                "cap_edit",
                if mode == "quiz" {
                    "✏️ Вопрос и ответы"
                } else {
                    "✏️ Текст и кнопки"
                },
            )]);
        }
        rows.push(vec![self.button("try", "captcha", "🧪 Проверить на себе")]);
        rows.push(vec![self.go("cap_try", "Попробовать другие задания")]);
        rows.push(vec![self.go("cap_topic", "🗂 Тема для проверки")]);
        rows.push(vec![self.set(
            "captchaDeleteService",
            &format!(
                "🗑 Убирать сообщение о входе {}",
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
        let preview = if guard {
            "guard_preview"
        } else {
            "cap_preview"
        };
        let mut rows = Vec::new();
        let body = if mode == "quiz" {
            let quiz = challenges::Quiz::new(self.cfg, guard);
            let mut body = if quiz.generated {
                "<b>Задание со значками</b>\n\nДля каждого участника я выбираю четыре значка и прошу найти один из них. Ниже пример. Галочка видна только в настройках.".to_owned()
            } else {
                "<b>Ваш вопрос</b>\n\nПервый ответ считается правильным. Участник увидит варианты в случайном порядке.".to_owned()
            };
            if quiz.prompt.is_empty() {
                let _ = write!(
                    body,
                    "\n\nНужно найти кнопку с надписью «{}».",
                    escape(&quiz.answers[0])
                );
            } else {
                let _ = write!(body, "\n\n{}", escape(&quiz.prompt));
            }
            for (i, v) in quiz.answers.iter().enumerate() {
                let _ = write!(body, "\n{} {}", if i == 0 { "✅" } else { "•" }, escape(v));
            }
            rows.push(vec![self.edit(
                if guard { "guardQuiz" } else { "captchaQuiz" },
                "✏️ Задать вопрос и ответы",
            )]);
            if !quiz.generated
                && let Some(key) = button
            {
                rows.push(vec![
                    self.edit(field, "Изменить вопрос"),
                    self.edit(key, "Изменить ответы"),
                ]);
            }
            body
        } else {
            rows.push(vec![self.edit(field, "✏️ Изменить текст")]);
            if let Some(key) = button {
                rows.push(vec![self.edit(key, "Изменить подпись кнопки")]);
            }
            "<b>Сообщение для новичка</b>\n\nВместо <code>{MENTION}</code> я подставлю имя со ссылкой на профиль, а вместо <code>{TIMER}</code> — время на ответ. Проверьте результат в предпросмотре.".to_owned()
        };
        rows.push(vec![self.go(preview, "👀 Предпросмотр")]);
        rows.push(self.back(if guard { "guard_captcha" } else { "captcha" }));
        page(&body, rows)
    }

    fn guard(&self) -> Value {
        let c = self.cfg;
        let private = private_welcome(c);
        let ban = c["guardPenalty"] == "ban";
        let time = challenges::duration(challenges::guard_timeout(c));
        let mut body = format!(
            "<b>Бот-страж</b> · {}\n\nДо вступления в группу я могу показать новичку правила и предложить задание. Выберите один или оба этапа.\n\nСогласие с правилами — <b>{}</b>\nКапча — <b>{}</b>\nВремя на все этапы — <b>{time}</b>\nПриветствие — <b>{}</b>\nЕсли проверка не пройдена — <b>{}</b>",
            if c["botGuard"] == true {
                "включён"
            } else {
                "выключен"
            },
            if c["guardRules"] == true {
                "нужно"
            } else {
                "не требуется"
            },
            if c["guardCaptcha"] == true {
                option(c, true).1
            } else {
                "выключена"
            },
            if c["welcomeOn"] != true {
                "выключено"
            } else if private {
                "в личном чате"
            } else {
                "в группе"
            },
            if c["approval"] == "manual" {
                "решает администратор"
            } else if ban {
                "отклонить и заблокировать"
            } else {
                "отклонить заявку"
            },
        );
        if c["approval"] == "decline" {
            body.push_str("\n\n⚠️ В разделе «Заявки на вход» включено отклонение всех заявок. Проверки не запускаются.");
        } else if c["botGuard"] != true {
            body.push_str("\n\nДля запуска включите правила или капчу. Если хотите проверять заявки через мини-приложение, назначьте меня стражем в настройках группы.");
        } else if crate::web_config::web_url().is_none() {
            body.push_str("\n\nМини-приложение пока не подключено. Если Telegram разрешит написать заявителю, проверка придёт в личный чат.");
        }
        if c["guardRules"] == true
            && crate::web_config::web_url().is_some()
            && !crate::web::rules::ready(c)
        {
            let _ = write!(body, "\n\n⚠️ {}", crate::web::rules::MISSING);
        }
        let mut rows = vec![vec![
            self.go("guard_rules", "Правила"),
            self.go("guard_captcha", "🧠 Капча"),
        ]];
        rows.push(self.expand("guard_time", "guard", "⏱ Время на проверку"));
        if self.open == "guard_time" {
            body.push_str("\n\nТаймер общий для правил и задания. На каждый следующий этап останется время от предыдущего. Для заявки в личке срок также зависит от того, когда Telegram разрешил написать заявителю.");
            let automatic = c["guardTime"].is_null();
            let buttons = [15, 30, 45, 60, 90, 120, 180, 240]
                .into_iter()
                .map(|sec| {
                    self.set(
                        &format!("guardTime.{sec}"),
                        &chosen(
                            &challenges::duration(sec),
                            !automatic && c["guardTime"] == sec,
                        ),
                    )
                })
                .collect::<Vec<_>>();
            rows.extend(buttons.chunks(4).map(|row| row.to_vec()));
            rows.push(vec![self.set(
                "guardTime.default",
                &chosen("Как у капчи, до 4 минут", automatic),
            )]);
        }
        rows.push(self.expand("guard_welcome", "guard", "💬 Приветствие"));
        if self.open == "guard_welcome" {
            body.push_str(
                "\n\nВыберите, где поприветствовать новичка после проверки. Само сообщение можно изменить в разделе «Приветствие».",
            );
            rows.push(vec![
                self.set(
                    "guardWelcomeLocation.private",
                    &chosen("👤 Личный чат", private),
                ),
                self.set("guardWelcomeLocation.group", &chosen("👥 Группа", !private)),
            ]);
        }
        rows.push(self.expand("guard_penalty", "guard", "⚠️ Если проверка не пройдена"));
        if self.open == "guard_penalty" {
            body.push_str("\n\nВыберите действие на случай отказа, ошибки или опоздания. В ручном режиме решение останется за администраторами. Если новичка уже приняли, старая заявка не приведёт к бану.");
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
            ("guardRules", "guard_rules", "Правила")
        } else {
            ("guardCaptcha", "guard_captcha", "Капча")
        };
        let on = self.cfg[key] == true;
        let mut body = format!(
            "<b>Бот-страж · {prefix}</b>\n{}",
            if on {
                "Этот этап включён."
            } else {
                "Этот этап выключен."
            }
        );
        if rules {
            body.push_str("\n\nСначала покажу правила. Если включена капча, она откроется после согласия с ними.");
            if crate::web_config::web_url().is_some() {
                if !crate::web::rules::ready(self.cfg) {
                    let _ = write!(body, "\n\n⚠️ {}", crate::web::rules::MISSING);
                } else if !text(&self.cfg["guardWebRules"]).trim().is_empty() {
                    body.push_str("\n\nВ мини-приложении использую отдельный текст и кнопки со ссылками из правил группы.");
                } else {
                    body.push_str("\n\nВ мини-приложении покажу текст и ссылки HTTPS из правил группы. Вложения останутся в Telegram.");
                }
            } else if !crate::web::rules::telegram_ready(self.cfg) {
                body.push_str("\n\n⚠️ Правила пока пусты. Добавьте их перед включением проверки.");
            }
        } else {
            let (mode, title, desc) = option(self.cfg, true);
            let _ = write!(body, "\n\n<b>{title}</b>\n{desc}");
            if self.open != "guard_modes"
                && let Some(message) = crate::web_config::missing(mode)
            {
                let _ = write!(body, "\n\n🔒 {message}");
            }
        }
        let mut rows = vec![vec![
            self.set(&format!("{key}.on"), &chosen("Включить", on)),
            self.set(&format!("{key}.off"), &chosen("Выключить", !on)),
        ]];
        if rules {
            rows.push(vec![self.go("rules", "✍🏻 Настроить правила")]);
            if crate::web_config::web_url().is_some() {
                rows.push(vec![
                    self.edit("guardWebRules", "📝 Текст для мини-приложения"),
                ]);
            }
            rows.push(vec![self.button(
                "try",
                "guard_rules",
                "🧪 Проверить правила на себе",
            )]);
        } else {
            rows.push(self.expand("guard_modes", parent, "🧩 Способ проверки"));
            if self.open == "guard_modes" {
                self.explain_web(&mut body, true);
                rows.extend(self.mode_rows(true));
            }
            if option(self.cfg, true).0 == "quiz" {
                rows.push(vec![self.go("guard_edit", "✏️ Вопрос и ответы")]);
            }
        }
        if !rules {
            rows.push(vec![self.button("try", "level", "🧪 Проверить на себе")]);
            rows.push(vec![self.go("guard_try", "Попробовать другие задания")]);
        }
        rows.push(self.back("guard"));
        page(&body, rows)
    }

    fn approval(&self) -> Value {
        let mode = text(&self.cfg["approval"]);
        let status = match mode {
            "auto" => "Автоодобрение",
            "captcha" => "После решения примера",
            "manual" => "Решает администратор",
            "decline" => "Отклонять все заявки",
            _ => "Автоодобрение выключено",
        };
        let welcome = match text(&self.cfg["approvalWelcome"]) {
            "private" => ("private", "В личку при одобрении"),
            "immediate" => ("immediate", "В личку при отправке заявки"),
            _ => ("group", "В группу после вступления"),
        };
        let mut body = format!(
            "<b>Заявки на вход</b>\n\n{status}\nПриветствие — <b>{}</b>\n\nПри автоматическом приёме я проверю профиль. Если в группе включена капча, новичок получит задание до вступления.",
            if self.cfg["welcomeOn"] == true {
                welcome.1
            } else {
                "выключено"
            }
        );
        if self.cfg["botGuard"] == true && mode != "decline" {
            body.push_str(if mode == "manual" {
                "\n\nСейчас после проверки стражем заявку рассматривает администратор."
            } else {
                "\n\nСейчас включён бот-страж. После его проверки я принимаю решение автоматически. Чтобы оставить последнее слово за администратором, выберите «Страж и администратор» в дополнительных настройках."
            });
        }
        let mut rows = vec![self.expand("approval_auto", "approval", "Решение по заявке")];
        let choice = |k: &str, l: &str| self.set(&format!("approval.{k}"), &chosen(l, mode == k));
        if self.open == "approval_auto" {
            rows.push(vec![
                choice("off", "Без автоодобрения"),
                choice("auto", "Автоматически"),
            ]);
        }
        rows.push(self.expand("approval_welcome", "approval", "💬 Приветствие"));
        if self.open == "approval_welcome" {
            body.push_str("\n\nМожно отправить приветствие сразу, даже если заявку одобряет администратор. Заявитель увидит текст и вложения до проверки. Не оставляйте в них закрытые ссылки. Для стража место приветствия при одобрении выбирается в его настройках.");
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
                choice("manual", "Страж и администратор"),
                choice("captcha", "После примера"),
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
        mode if crate::web::provider::Provider::parse(mode).is_some() => {
            ("captchaWebText", Some("captchaWebButton"))
        }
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
        "cap_try" | "guard_try" => m.trials(open == "guard_try"),
        "captcha" | "cap_modes" | "cap_time" | "cap_penalty" => m.captcha(),
        "cap_topic" => page(
            "<b>Тема для проверки</b>\n\nОтправьте /topic_captcha в нужной теме группы. Чтобы вернуть капчу в общий чат, отправьте <code>/topic_captcha reset</code>.",
            vec![m.back("captcha")],
        ),
        "cap_edit" | "guard_edit" => m.edit_message(open == "guard_edit"),
        "guard" | "guard_penalty" | "guard_welcome" | "guard_time" => m.guard(),
        "guard_rules" | "guard_rule_status" => m.guard_check(true),
        "guard_captcha" | "guard_status" | "guard_modes" => m.guard_check(false),
        "approval" | "approval_auto" | "approval_more" | "approval_welcome" => m.approval(),
        _ => return None,
    })
}

pub fn preview(group: &Value, user: &Value, cfg: &Value, guard: bool) -> Value {
    let id = num(&group["id"]);
    let mode = option(cfg, guard).0;
    let timeout = if guard {
        challenges::guard_timeout(cfg)
    } else {
        num(&cfg["captchaTime"])
    };
    let q = challenges::question(mode, cfg, user, group, timeout, guard);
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
    if crate::web::provider::Provider::parse(mode).is_some() {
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
        "guardWebRules" => {
            "Пришлите правила для мини-приложения обычным текстом до 4096 символов. Можно использовать {NAME} и {GROUPNAME}. Кнопки со ссылками возьму из правил группы. Текст команды /rules не изменится."
        }
        "captchaQuiz" | "guardQuiz" => {
            "Пришлите вопрос и варианты одним сообщением. Начните с вопроса, ниже укажите от 2 до 8 разных ответов, каждый с новой строки. Первый ответ — правильный.\n\nНапример\nКакой месяц идёт после мая?\nИюнь\nАвгуст\nАпрель\n\nЧтобы вернуть случайные задания со значками, отправьте «-»."
        }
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
    if key.ends_with("Quiz") {
        return Some(format!("{instructions}\nДля отмены отправьте /cancel."));
    }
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
        if field == "guardWebRules" {
            if raw == "-" {
                next.as_object_mut()?.remove(field);
            } else {
                if raw.encode_utf16().count() > 4096 || raw.matches('{').count() > 30 {
                    return Some(Err("Вместятся 4096 символов и до 30 подстановок.".into()));
                }
                next[field] = json!(raw);
                if !crate::web::rules::ready(&next) {
                    return Some(Err(
                        "Пришлите текст правил, который увидят участники.".into()
                    ));
                }
            }
            return Some(Ok((next, "guard_rules".into())));
        }
        let dest = if field == "captchaDuration" {
            "cap_penalty"
        } else if field.starts_with("guard") {
            "guard_edit"
        } else {
            "cap_edit"
        };
        if matches!(field, "captchaQuiz" | "guardQuiz") {
            let (question, answers) = if field == "guardQuiz" {
                ("guardQuestion", "guardAnswers")
            } else {
                ("captchaQuestion", "captchaAnswers")
            };
            let parts = if raw == "-" {
                ("-", "-")
            } else if let Some((q, a)) = raw.split_once('\n')
                && !q.trim().is_empty()
                && q.trim() != "-"
                && a.trim() != "-"
                && !a.trim().is_empty()
            {
                (q.trim(), a.trim())
            } else {
                return Some(Err(
                    "В первой строке нужен вопрос, ниже — от 2 до 8 ответов.".into(),
                ));
            };
            // Validate both halves before publishing the replacement.
            let (with_prompt, _) = match change(cfg, question, Some(parts.0))? {
                Ok(data) => data,
                Err(err) => return Some(Err(err)),
            };
            return change(&with_prompt, answers, Some(parts.1));
        }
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
        "guardTime" => {
            if choice == "default" {
                next.as_object_mut()?.remove("guardTime");
            } else {
                let Some(seconds) = choice
                    .parse::<i64>()
                    .ok()
                    .filter(|s| [15, 30, 45, 60, 90, 120, 180, 240].contains(s))
                else {
                    return Some(Err(
                        "Выберите время проверки от 15 секунд до 4 минут.".into()
                    ));
                };
                next["guardTime"] = json!(seconds);
            }
            "guard_time"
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
