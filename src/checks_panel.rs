//! Profile requirements have their own removal policy. Text filters and
//! checks of a person's name can therefore use independent actions.
use super::{Item, Lang, Menu, SCRIPTS, content_panels::mark, find, screen};
use serde_json::{Value, json};
use std::fmt::Write as _;

pub const PROFILE_KEYS: &[&str] = &[
    "surname",
    "checks",
    "avatar",
    "subscription",
    "checkInvite",
    "nameFilter",
    "spamName",
];

pub(super) const ACTIONS: &[Item] = &[
    ("off", "Выключить", "Off"),
    ("hint", "💡 Подсказка", "💡 Reminder"),
    ("warn", "⚠️ Варн", "⚠️ Warn"),
    ("kick", "Исключить", "Kick"),
    ("mute", "🔇 Мут", "🔇 Mute"),
    ("ban", "🚫 Бан", "🚫 Ban"),
    ("delete", "Только удалять", "Delete only"),
];

fn label(l: Lang, key: &str) -> &'static str {
    let f = find(key).expect("known profile field");
    l.pick(f.ru, f.en)
}

fn action(l: Lang, name: &str) -> &'static str {
    if name == "gate" {
        return l.pick("после приглашений", "after invites");
    }
    if name == "off" || name.is_empty() {
        return l.pick("выкл.", "off");
    }
    ACTIONS
        .iter()
        .find(|a| a.0 == name)
        .map_or("—", |a| l.pick(a.1, a.2))
}

fn script(code: &str, l: Lang) -> Option<&'static str> {
    let s = SCRIPTS.iter().find(|s| s.0 == code)?;
    Some(l.pick(s.1, s.2))
}

pub(super) fn penalty_info(code: &str, l: Lang) -> Option<(String, String)> {
    Some((
        format!("{} · {}", l.pick("Имя", "Name"), script(code, l)?),
        format!("nameFilter:{code}"),
    ))
}

pub(super) fn change(cfg: &Value, key: &str) -> Option<(Value, String)> {
    if key == "checkInvite.gate" {
        let mut out = cfg.clone();
        out["checkInvite"] = json!("gate");
        return Some((out, "action_checkInvite".into()));
    }
    let (page, op) = key.split_once('.')?;
    let code = page.strip_prefix("nameFilter:")?;
    script(code, Lang(false))?;
    if !cfg.is_object()
        || ![&cfg["nameRules"], &cfg["penalties"]]
            .iter()
            .all(|v| v.is_null() || v.is_object())
    {
        return None;
    }
    let mut out = cfg.clone();
    if op == "reset" {
        out["nameRules"][code] = Value::Null;
        out["penalties"][page] = Value::Null;
    } else if ACTIONS.iter().any(|a| a.0 == op) {
        out["nameRules"][code] = json!(op);
    } else {
        return None;
    }
    Some((out, page.into()))
}

impl Menu<'_> {
    fn check_summary(&self, key: &str) -> String {
        let l = self.lang;
        let cfg = self.config;
        if key == "nameFilter" {
            let count = SCRIPTS
                .iter()
                .filter(|(k, _, _)| crate::engine::name_action(cfg, k) != "off")
                .count();
            return format!("{} · {count}", label(l, key));
        }
        let status = action(l, cfg[key].as_str().unwrap_or("off"));
        format!("{} · {status}", label(l, key))
    }

    pub(super) fn checks_page(&self, page: &str) -> Option<Value> {
        let l = self.lang;
        let cfg = self.config;
        let toggle = |key: &str, on: bool, ru: &str, en: &str| {
            mark(
                self.btn(
                    "t",
                    &format!("{} {}", if on { "✓" } else { "○" }, l.pick(ru, en)),
                    key,
                ),
                on,
            )
        };
        let name = |k: &str| vec![self.go(&self.check_summary(k), &format!("action_{k}"))];
        let mut rows = vec![];
        let mut body;
        let back = match page {
            "checks" => {
                body = self.header(l.pick("🔎 Проверки участников", "🔎 Member checks"));
                for (title, keys) in [
                    (l.pick("Требования", "Requirements"), &PROFILE_KEYS[..5]),
                    (l.pick("Имя и фамилия", "Name filters"), &PROFILE_KEYS[5..]),
                ] {
                    let _ = write!(body, "\n\n<b>{title}</b>");
                    for k in keys {
                        let _ = write!(body, "\n{}", self.check_summary(k));
                    }
                }
                body.push_str(l.pick("\n\nПроверяю профиль при отправке сообщений. Отдельно можно включить проверку при входе и выбрать, удалять ли сообщения за нарушение этих правил.","\n\nI check profiles when members send messages. You can also check new arrivals and choose whether to remove messages that fail these rules."));
                rows.push(vec![
                    self.go(
                        l.pick("📋 Требования", "📋 Requirements"),
                        "check_requirements",
                    ),
                    self.go(l.pick("🔤 Фильтр имён", "🔤 Name filter"), "check_names"),
                ]);
                rows.push(vec![toggle(
                    "checkJoin",
                    cfg["checkJoin"] != false,
                    "Проверять при входе",
                    "Check on join",
                )]);
                rows.push(vec![toggle(
                    "checkDelete",
                    cfg["checkDelete"] == true,
                    "Удалять сообщения",
                    "Remove messages",
                )]);
                "main"
            }
            "check_requirements" => {
                body = self.header(l.pick("📋 Требования к участникам", "📋 Requirements"));
                body.push_str(l.pick("\n\nВыберите, что делать, если профиль не заполнен, нет подписки или участник ещё никого не пригласил. Подсказка объяснит, что исправить, без варна.","\n\nChoose what happens when profile details, subscriptions or invitations are missing. A reminder explains what to fix without issuing a warning."));
                rows.extend(PROFILE_KEYS[..5].iter().map(|k| name(k)));
                self.field_rows(find("reactionDelay")?, false, &mut body, &mut rows);
                "checks"
            }
            "check_names" => {
                body = self.header(l.pick("🔤 Фильтр имён", "🔤 Name filter"));
                body.push_str(l.pick("\n\nСверяю имя и фамилию с выбранными алфавитами и обоими списками запрещённых слов. Для обычных сообщений действуют отдельные настройки.","\n\nI check first and last names against the selected writing systems and both word lists. Message text has separate settings."));
                rows.extend(PROFILE_KEYS[5..].iter().map(|k| name(k)));
                "checks"
            }
            "action_nameFilter" => {
                body = self.header(l.pick("🔤 Алфавиты в имени", "🔤 Writing systems in names"));
                body.push_str(l.pick("\n\nДля каждого алфавита можно задать своё действие. Точкой отмечены отдельные правила. Если совпало несколько, я выберу самое строгое.","\n\nEach writing system can have its own action. A dot marks an override. Only the strongest matching action applies."));
                for &(code, ru, en) in SCRIPTS {
                    let status = action(l, crate::engine::name_action(cfg, code));
                    let dot = if cfg["nameRules"][code].is_string() {
                        " •"
                    } else {
                        ""
                    };
                    rows.push(vec![self.go(
                        &format!("{} · {status}{dot}", l.pick(ru, en)),
                        &format!("nameFilter:{code}"),
                    )]);
                }
                rows.push(vec![self.go(
                    l.pick(
                        "Общее правило для нескольких алфавитов",
                        "Default for selected writing systems",
                    ),
                    "name_defaults",
                )]);
                "check_names"
            }
            "name_defaults" => {
                body = self.header(l.pick("Общее правило для имён", "Default name rule"));
                body.push_str(l.pick("\n\nВыберите действие и отметьте алфавиты ниже. Индивидуальные правила сохранят приоритет.","\n\nChoose an action and select the writing systems below. Individual rules still take priority."));
                rows = self.choices("nameFilter", ACTIONS, &cfg["nameFilter"]);
                self.field_rows(find("nameAlphabets")?, false, &mut body, &mut rows);
                "action_nameFilter"
            }
            _ if page.starts_with("nameFilter:") => {
                let code = page.strip_prefix("nameFilter:")?;
                let (title, _) = penalty_info(code, l)?;
                body = self.header(&title);
                let current = crate::engine::name_action(cfg, code);
                body.push_str(l.pick("\n\nПроверяю буквы в имени и фамилии участника. Текст сообщений это правило не затрагивает.","\n\nThis rule checks the letters in a member's name only. It does not filter message text."));
                rows = self.choices(page, ACTIONS, &json!(current));
                rows.push(vec![self.btn(
                    "t",
                    l.pick("↺ Вернуть общее правило", "↺ Restore default"),
                    &format!("{page}.reset"),
                )]);
                "action_nameFilter"
            }
            _ => {
                let key = page.strip_prefix("action_")?;
                if !PROFILE_KEYS.contains(&key) {
                    return None;
                }
                body = self.header(label(l, key));
                let hint=match key{
                    "avatar"=>l.pick("Учитываю фотографии профиля, которые Telegram показывает боту. Скрытое фото может быть недоступно.","Only profile photos visible to the bot count. A private photo may be hidden."),
                    "subscription"=>l.pick("Добавьте каналы или группы в «Обязательных подписках». Пока список пуст, проверка не сработает.","Choose chats in Required memberships. The rule has no effect while the list is empty."),
                    "checkInvite"=>l.pick("Считаю добавленных участников, для которых Telegram сообщил, кто их пригласил. Приглашения ботов в зачёт не идут.","I count members when Telegram identifies who added them. Adding bots does not count."),
                    "checks"=>l.pick("Участник может задать публичное @имя в настройках Telegram.","Members can set a public @username in Telegram settings."),
                    "surname"=>l.pick("Проверяю, заполнено ли поле фамилии в профиле. Достаточно любого непустого значения.","I check whether the last name field is filled in. Any non-empty value counts."),
                    "spamName"=>l.pick("Слова беру из обоих списков группы, даже если проверка текста сообщений выключена.","I use both group word lists, even if message text checks are off."),
                    _=>return None,
                };
                let _=write!(body,"\n\n{hint}\n\n{}",l.pick("💡 Подсказка видна только участнику. Она не добавляет варн и не мешает входу.","💡 A reminder is visible only to the member. It does not add a warning or block entry."));
                rows = self.choices(key, ACTIONS, &cfg[key]);
                if key == "checkInvite" {
                    body.push_str(l.pick("\n\n<b>Сначала пригласить</b> действует только на тех, кто войдёт по ссылке. Пока новичок не добавит нужное число разных людей, я буду удалять его сообщения. Права Telegram останутся прежними. Срок проверки — до 30 дней. В группе нужно разрешить приглашения.", "\n\n<b>Invite before posting</b> applies only to new members joining via a link. I remove their messages until they add enough different people. Telegram permissions stay intact. This check lasts up to 30 days. The group must allow member invites."));
                    rows.push(vec![mark(
                        self.btn(
                            "t",
                            l.pick("Сначала пригласить", "Invite before posting"),
                            "checkInvite.gate",
                        ),
                        cfg[key] == "gate",
                    )]);
                    self.field_rows(find("inviteCount")?, false, &mut body, &mut rows);
                }
                if key == "spamName" {
                    "check_names"
                } else {
                    "check_requirements"
                }
            }
        };
        rows.push(self.footer(back));
        Some(screen(&body, rows))
    }
}
