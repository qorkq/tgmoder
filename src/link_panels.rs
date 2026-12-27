//! Link filtering and scoped exception editors. The original shared array is
//! retained so upgrades preserve all existing exceptions, including paths.
use super::{
    ACTIONS, Lang, Menu, Rows, button, content_panels::mark, escape, find, forwarding, screen,
};
use crate::{
    engine::filter_action,
    link_policy::{SHARED, normalize_exception, telegram_exception},
};
use serde_json::{Value, json};
use std::fmt::Write as _;

const SIZE: usize = 5;

fn scope(page: &str) -> Option<&'static str> {
    match page {
        "telegram" => Some("telegram"),
        "links" => Some("links"),
        _ => None,
    }
}

fn page_items(cfg: &Value, rule: &str) -> Vec<String> {
    cfg["allowedLinks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| telegram_exception(s) == (rule == "telegram"))
        .map(str::to_owned)
        .collect()
}

fn label(cfg: &Value, rule: &str, l: Lang) -> String {
    if forwarding::has_overrides(cfg, rule) {
        return l.pick("по источнику", "by source").into();
    }
    let (a, d) = if matches!(rule, "links" | "telegram") {
        filter_action(cfg, rule)
    } else {
        (cfg[rule].as_str().unwrap_or("off"), false)
    };
    let title = match a {
        "warn" => l.pick("варн", "warn"),
        "mute" => l.pick("мут", "mute"),
        "ban" => l.pick("бан", "ban"),
        "kick" => l.pick("исключение", "kick"),
        "delete" => l.pick("удаление", "delete"),
        _ if d => l.pick("удаление", "delete"),
        _ => l.pick("выкл.", "off"),
    };
    title.into()
}

impl Menu<'_> {
    pub(super) fn anti_spam(&self, page: &str) -> Option<Value> {
        let l = self.lang;
        let cfg = self.config;
        let at = self.chat_id;
        if page == "spam" {
            let item = |rule: &str, ru: &str, en: &str| {
                self.go(
                    &format!("{} · {}", l.pick(ru, en), label(cfg, rule, l)),
                    &format!("action_{rule}"),
                )
            };
            let body=format!("{}\n\n{}",self.header(l.pick("🛡 Антиспам","🛡 Anti-spam")),l.pick(
                "Выберите, что проверять. Общее правило может действовать на все ссылки или только на сайты. Если совпадёт несколько правил, я применю одно, самое строгое наказание.",
                "The general rule can apply to all links or just websites. If several rules match, only the strongest penalty applies."));
            return Some(screen(
                &body,
                vec![
                    vec![item("telegram", "📨 Ссылки Telegram", "📨 Telegram links")],
                    vec![
                        item("forward", "↪ Пересылки", "↪ Forwards"),
                        item("quote", "💬 Цитаты", "💬 Quotes"),
                    ],
                    vec![if cfg["linksAll"] == true {
                        item("links", "🔗 Все ссылки", "🔗 All links")
                    } else {
                        item("links", "🌐 Ссылки на сайты", "🌐 Web links")
                    }],
                    self.footer("main"),
                ],
            ));
        }
        if let Some(rule) = page.strip_prefix("action_").and_then(scope) {
            let tg = rule == "telegram";
            let title = if tg {
                l.pick("📨 Ссылки Telegram", "📨 Telegram links")
            } else if cfg["linksAll"] == true {
                l.pick("🔗 Все ссылки", "🔗 All links")
            } else {
                l.pick("🌐 Ссылки на сайты", "🌐 Web links")
            };
            let explanation = if tg {
                l.pick("Ссылки на эту группу и её сообщения можно отправлять. Для @имён я сверяюсь с Telegram и учитываю только публичные каналы и группы. Ссылки на ботов включаются отдельно.",
                "Links to this group and its messages are allowed. I check @names with Telegram and only flag public groups and channels. Bot links have a separate switch.")
            } else if cfg["linksAll"] == true {
                l.pick("Проверяю ссылки на сайты и Telegram, в том числе на ботов. Исключения для каждого типа ссылок сохраняются. Упоминания через @ проверяются отдельно.",
                    "This rule covers web and Telegram links, including links to bots. Both exception lists still apply. @mentions have their own rule.")
            } else {
                l.pick("Проверяю адреса в сообщениях, подписях и кнопках статей, в том числе ссылки внутри текста. Для Telegram действует отдельное правило.","I check addresses in messages, captions and article buttons, including links behind text. Telegram links have a separate rule.")
            };
            let (action, remove) = filter_action(cfg, rule);
            let mut rows: Rows = ACTIONS
                .iter()
                .filter(|(kind, _, _)| *kind != "delete")
                .map(|&(kind, ru, en)| {
                    mark(
                        button(
                            if kind == "off" {
                                l.pick("Без наказания", "No penalty")
                            } else {
                                l.pick(ru, en)
                            },
                            format!("t:{at}:{rule}.{kind}"),
                        ),
                        action == kind,
                    )
                })
                .collect::<Vec<_>>()
                .chunks(2)
                .map(|row| row.to_vec())
                .collect();
            let toggle = |key: &str, on: bool, ru: &str, en: &str| {
                mark(
                    button(
                        &format!("{} {}", if on { "✓" } else { "○" }, l.pick(ru, en)),
                        format!("t:{at}:{key}"),
                    ),
                    on,
                )
            };
            if !tg {
                rows.push(vec![toggle(
                    "linksAll",
                    cfg["linksAll"] == true,
                    "Включая ссылки Telegram",
                    "Include Telegram links",
                )]);
            }
            rows.push(vec![toggle(
                &format!("{rule}Delete"),
                remove,
                "Удалять сообщения",
                "Remove messages",
            )]);
            if tg {
                rows.push(vec![toggle(
                    "telegramNames",
                    cfg["telegramNames"] == true,
                    "Проверять @имена",
                    "Check @names",
                )]);
                rows.push(vec![toggle(
                    "telegramBots",
                    cfg["telegramBots"] == true,
                    "Проверять ссылки на ботов",
                    "Check bot links",
                )]);
            }
            rows.push(vec![self.go(
                &format!(
                    "{} · {}",
                    if !tg && cfg["linksAll"] == true {
                        l.pick("🔖 Исключения для сайтов", "🔖 Website exceptions")
                    } else {
                        l.pick("🔖 Исключения", "🔖 Exceptions")
                    },
                    page_items(cfg, rule).len()
                ),
                &format!("allow_{rule}"),
            )]);
            if !tg && cfg["linksAll"] == true {
                rows.push(vec![self.go(
                    &format!(
                        "{} · {}",
                        l.pick("🔖 Исключения для Telegram", "🔖 Telegram exceptions"),
                        page_items(cfg, "telegram").len()
                    ),
                    "allow_telegram",
                )]);
            }
            rows.push(self.footer("spam"));
            let body = format!(
                "{}\n\n{explanation}\n\n{} · <b>{}</b>\n{} · <b>{}</b>",
                self.header(title),
                l.pick("Наказание", "Penalty"),
                if action == "off" {
                    l.pick("нет", "none").to_string()
                } else {
                    label(cfg, rule, l)
                },
                l.pick("Удаление", "Removal"),
                if remove {
                    l.pick("да", "yes")
                } else {
                    l.pick("нет", "no")
                }
            );
            return Some(screen(&body, rows));
        }
        if page == "shared_telegram" {
            let active = cfg["sharedTelegram"] == true;
            let mut body=format!("{}\n\n{}\n",self.header(l.pick("📚 Общий список каналов","📚 Shared channel list")),
                l.pick("Если включить список, я разрешу ссылки на эти каналы, пересылки и цитаты из них. Другие правила группы продолжат действовать.",
                    "Enable this list to allow links, forwards and quotes from these channels. Other rules still apply."));
            for &(id, name) in SHARED {
                let _ = write!(body, "\n@{name} · <code>{id}</code>");
            }
            let mut rows = vec![vec![
                mark(
                    self.btn("t", l.pick("Включить", "Enable"), "sharedTelegram.on"),
                    active,
                ),
                mark(
                    self.btn("t", l.pick("Отключить", "Disable"), "sharedTelegram.off"),
                    !active,
                ),
            ]];
            rows.push(self.footer("allow_telegram"));
            return Some(screen(&body, rows));
        }
        let path = page.strip_prefix("allow_")?;
        let (kind, offset) = path.split_once('.').unwrap_or((path, "0"));
        let rule = scope(kind)?;
        let tg = rule == "telegram";
        let entries = page_items(cfg, rule);
        let i = offset
            .parse::<usize>()
            .ok()?
            .min(entries.len().saturating_sub(1) / SIZE);
        let mut rows = vec![];
        let title = if tg {
            l.pick("🔖 Исключения для Telegram", "🔖 Telegram exceptions")
        } else {
            l.pick("🔖 Разрешённые сайты", "🔖 Allowed websites")
        };
        let mut body = format!(
            "{} · {}\n\n{}",
            self.header(title),
            entries.len(),
            if tg {
                l.pick("Пришлите адрес или @имя. Можно и переслать публикацию из канала. Тогда я покажу источник и предложу выбрать, где действует исключение.",
                "Enter an @name or a link. You can also forward a post to review the source and choose which rules to exempt.")
            } else {
                l.pick("Если указать домен, я разрешу и его поддомены. Адрес с путём разрешит только этот раздел указанного сайта.",
            "A domain includes its subdomains. A link with a path allows only that section of that host.")
            }
        );
        for (n, item) in entries.iter().enumerate().skip(i * SIZE).take(SIZE) {
            let _ = write!(body, "\n\n{}. <code>{}</code>", n + 1, escape(item));
        }
        let mut nav = vec![];
        if i > 0 {
            nav.push(self.go("←", &format!("allow_{rule}.{}", i - 1)));
        }
        if (i + 1) * SIZE < entries.len() {
            nav.push(self.go("→", &format!("allow_{rule}.{}", i + 1)));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        let mut actions = vec![self.btn(
            "e",
            l.pick("＋ Добавить", "＋ Add"),
            &format!("allow_{rule}_add"),
        )];
        if !entries.is_empty() {
            actions.push(self.btn(
                "e",
                l.pick("− Удалить", "− Remove"),
                &format!("allow_{rule}_del"),
            ));
        }
        rows.push(actions);
        if tg {
            rows.push(vec![self.go(
                l.pick("📚 Общий список каналов", "📚 Shared channel list"),
                "shared_telegram",
            )]);
        }
        rows.push(self.footer(&format!("action_{rule}")));
        Some(screen(&body, rows))
    }
}

fn operation(key: &str) -> Option<(&'static str, bool)> {
    let (rule, op) = key.strip_prefix("allow_")?.rsplit_once('_')?;
    matches!(op, "add" | "del").then_some((scope(rule)?, op == "add"))
}

pub(super) fn prompt(key: &str, cfg: &Value) -> Option<String> {
    let (rule, add) = operation(key)?;
    let l = Lang(cfg["lang"] == "en");
    let edit = if add {
        l.pick("Что добавить в исключения?", "What should I allow?")
    } else {
        l.pick(
            "Какие записи удалить? Пришлите их в том виде, в котором они указаны в списке.",
            "Which entries should I remove? Send them as shown in the list.",
        )
    };
    let format = if rule == "telegram" && add {
        l.pick(
            "Пришлите адрес, @имя или перешлите публикацию с видимым источником.",
            "Send a link, an @name or a forwarded post with a visible source.",
        )
    } else if rule == "telegram" {
        l.pick(
            "Подойдут @имя или ссылка, например t.me/Example.",
            "Enter an @name or a link such as t.me/Example.",
        )
    } else {
        l.pick(
            "Пример — example.org или example.org/news.",
            "For example, example.org or example.org/news.",
        )
    };
    Some(format!(
        "{edit}\n{format}\n\n{}",
        l.pick(
            "По одной записи на строку или через запятую. Для отмены — /cancel.",
            "Separate entries with commas or line breaks. Use /cancel to go back."
        )
    ))
}

pub(super) fn adjust(cfg: &Value, key: &str, raw: &str) -> Option<Result<(Value, String), String>> {
    let (rule, add) = operation(key)?;
    Some(edit(cfg, rule, add, raw))
}

fn edit(cfg: &Value, rule: &str, add: bool, raw: &str) -> Result<(Value, String), String> {
    let l = Lang(cfg["lang"] == "en");
    let wrong = l.pick(
        "Проверьте адреса и выбранный раздел. Для сайтов и Telegram действуют разные списки.",
        "Check the addresses and the category. Websites and Telegram have separate lists.",
    );
    let input = find("allowedLinks")
        .and_then(|f| f.parse(raw))
        .ok_or(wrong)?;
    let edits = input.as_array().filter(|a| !a.is_empty()).ok_or(wrong)?;
    if edits
        .iter()
        .any(|e| telegram_exception(e.as_str().unwrap_or_default()) != (rule == "telegram"))
    {
        return Err(wrong.into());
    }
    let mut list = cfg["allowedLinks"].as_array().cloned().unwrap_or_default();
    let canonical = |value: &Value| value.as_str().and_then(normalize_exception);
    for value in edits {
        let same = |item: &Value| canonical(item) == canonical(value);
        if add {
            if !list.iter().any(same) {
                list.push(value.clone());
            }
        } else if list.iter().any(same) {
            list.retain(|v| !same(v));
        } else {
            return Err(l
                .pick(
                    "Одной из записей нет в списке. Ничего не удалил.",
                    "One of the entries is missing. Nothing was removed.",
                )
                .into());
        }
    }
    if list.len() > 100 {
        return Err(l
            .pick(
                "В двух списках вместе можно хранить до 100 исключений.",
                "Both lists can hold a total of 100 exceptions.",
            )
            .into());
    }
    let mut cfg = cfg.clone();
    cfg["allowedLinks"] = json!(list);
    Ok((cfg, format!("allow_{rule}")))
}
