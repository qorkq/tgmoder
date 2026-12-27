//! Parsing and access checks are deliberately independent of Telegram I/O.
use serde_json::{Value, json};

pub const PREFIXES: [char; 4] = ['/', '!', '.', ';'];

const MAX_DURATION: u32 = 365 * 86_400;

pub fn canonical(name: &str) -> &str {
    match name {
        "старт" => "start",
        "перевод" | "перевести" | "trad" => "translate",
        "помощь" | "команды" => "help",
        "поддержка" => "support",
        "модер" | "мод" => "mod",
        "снятьмод" => "unmod",
        "роль" => "role",
        "снятьроль" => "unrole",
        "мутер" | "ограничитель" => "muter",
        "снятьмутера" => "unmuter",
        "помощник" => "helper",
        "снятьпомощника" => "unhelper",
        "очиститель" => "cleaner",
        "снятьочистителя" => "uncleaner",
        "сооснователь" => "cofounder",
        "снятьсооснователя" => "uncofounder",
        "роли" => "listroles",
        "настройки" | "параметры" | "config" => "settings",
        "обновить" => "reload",
        "статус" | "диагностика" => "status",
        "группы" => "groups",
        "владелец" | "groupspro" => "ownedgroups",
        "рассылка" => "multisend",
        "чс" | "bl" => "blacklist",
        "копия" | "бэкап" => "backup",
        "восстановить" => "restore",
        "язык" | "language" => "lang",
        "chimpostazioni" | "доступ" => "whosettings",
        "молчание" | "silenzio" => "silence",
        "голос" | "unsilenzio" => "unsilence",
        "защита" | "protezione" | "antiraid" => "protection",
        "снятьзащиту" | "unprotezione" | "unantiraid" => "unprotection",
        "бан" | "забанить" => "ban",
        "mban" | "мбан" => "multiban",
        "mmute" | "ммут" => "multimute",
        "mkick" | "мкик" => "multikick",
        "munban" | "мразбан" => "multiunban",
        "munmute" | "мразмут" => "multiunmute",
        "разбан" | "разбанить" => "unban",
        "мут" | "замутить" | "ро" | "ro" => "mute",
        "размут" | "размутить" | "снятьмут" | "unro" => "unmute",
        "кик" | "кикнуть" | "исключить" => "kick",
        "варн" | "пред" | "предупреждение" => "warn",
        "разварн" | "анварн" | "снятьварн" => "unwarn",
        "варны" | "преды" | "предупреждения" => "warns",
        "делварн" | "дв" => "delwarn",
        "рмут" | "мутреакций" => "rmute",
        "рразмут" | "размутреакций" => "runmute",
        "рдел" => "rdel",
        "рделвсе" => "rdelall",
        "делбан" | "дбан" => "delban",
        "делмут" | "дмут" => "delmute",
        "делкик" | "дкик" => "delkick",
        "удалить" | "дел" => "del",
        "remove" | "удалитькоманду" => "unpersonal",
        "создатькоманду" => "personal",
        "антифлуд" => "antiflood",
        "блок" => "block",
        "снятьблок" => "unblock",
        "логдел" => "logdel",
        "лог" => "log",
        "открепитьвсе" => "unpinall",
        "purge" | "mdel" | "очистить" => "multidel",
        "инфо" | "кто" => "info",
        "инфолс" => "infopvt",
        "админы" | "администраторы" | "модеры" => "staff",
        "жалоба" | "репорт" => "report",
        "админ" | "promote" => "admin",
        "снятьадмина" | "demote" => "unadmin",
        "я" | "профиль" => "me",
        "правила" => "rules",
        "ссылка" => "link",
        "отозватьссылку" => "unlink",
        "закреп" | "закрепить" => "pin",
        "откреп" | "открепить" => "unpin",
        "список" => "list",
        "муты" => "mutelist",
        "баны" => "banlist",
        "warnlist" => "warns",
        "списокварнов" => "ammoniti",
        "топ" => "top10",
        "идчата" => "chatid",
        "статистика" => "trend",
        "график" => "graphic",
        "игра" | "игры" => "game",
        "кости" | "кубик" => "dice",
        "слот" => "slot",
        "жребий" | "лотерея" | "lottery" => "lotteria",
        "свобода" | "свободный" => "free",
        "несвободный" => "unfree",
        "отмена" => "cancel",
        _ => name,
    }
}

fn first(s: &str) -> (&str, &str) {
    match s.split_once(char::is_whitespace) {
        Some((head, tail)) => (head, tail.trim_start()),
        None => (s, ""),
    }
}

pub fn duration_unit(unit: &str) -> Option<u32> {
    // Preserve case for Latin M (month) and m (minute).
    if unit == "M" {
        return Some(2_592_000);
    }
    Some(match unit.to_lowercase().as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" | "с" | "сек" | "секунда" | "секунды"
        | "секунд" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" | "м" | "мин" | "минута" | "минуты"
        | "минут" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" | "ч" | "час" | "часа" | "часов" => {
            3_600
        }
        "d" | "day" | "days" | "д" | "день" | "дня" | "дней" | "сутки" | "суток" => {
            86_400
        }
        "w" | "week" | "weeks" | "н" | "нед" | "неделя" | "недели" | "недель" => {
            604_800
        }
        "mo" | "month" | "months" | "мес" | "месяц" | "месяца" | "месяцев" => {
            2_592_000
        }
        "y" | "year" | "years" | "г" | "год" | "года" | "лет" => MAX_DURATION,
        _ => return None,
    })
}

// Time is optional. Reject a malformed duration rather than silently issuing
// a permanent sanction. Telegram treats very short / very long bans as permanent.
pub fn duration(tail: &str) -> Option<(u32, &str)> {
    read_duration(tail, 30)
}

fn read_duration(mut tail: &str, minimum: u32) -> Option<(u32, &str)> {
    let mut total = 0u32;
    let mut found = false;
    loop {
        if tail.starts_with(['-', '+', '−', '.', ','])
            && tail.chars().nth(1).is_some_and(char::is_numeric)
        {
            return None;
        }
        if !tail.starts_with(|c: char| c.is_numeric()) {
            break;
        }
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let amount = tail[..digits].parse::<u32>().ok()?;
        let piece = tail[digits..].trim_start();
        let end = piece
            .find(|c: char| !c.is_alphabetic())
            .unwrap_or(piece.len());
        let factor = duration_unit(&piece[..end])?;
        total = total.checked_add(amount.checked_mul(factor)?)?;
        found = true;
        tail = &piece[end..];
        if let Some(next) = tail.strip_prefix(',') {
            tail = next.trim_start();
            if !tail.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            continue;
        }
        if !tail.is_empty() && !tail.starts_with(|c: char| c.is_ascii_digit() || c.is_whitespace())
        {
            return None;
        }
        tail = tail.trim_start();
    }
    if found && !(minimum..=MAX_DURATION).contains(&total) {
        return None;
    }
    Some((total, tail))
}

pub fn duration_seconds(value: &str) -> Option<i64> {
    parse_seconds(value, 30)
}

// Short delays are valid for message cleanup. Never use them for restrictions.
pub(crate) fn timer_seconds(value: &str) -> Option<i64> {
    parse_seconds(value, 1)
}

fn parse_seconds(value: &str, minimum: u32) -> Option<i64> {
    let value = value.trim();
    if matches!(value, "0" | "off" | "выкл" | "навсегда") {
        return Some(0);
    }
    if let Ok(seconds) = value.parse::<u32>() {
        return (minimum..=MAX_DURATION)
            .contains(&seconds)
            .then_some(i64::from(seconds));
    }
    let (seconds, rest) = read_duration(value, minimum)?;
    (seconds > 0 && rest.is_empty()).then_some(i64::from(seconds))
}

fn is_handle(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub fn parse(input: &Value) -> Value {
    let text = input["text"].as_str().unwrap_or("").trim();
    let Some(body) = text.strip_prefix(PREFIXES) else {
        return Value::Null;
    };
    let (head, args) = first(body);
    let name = match head.split_once('@') {
        Some((cmd, bot)) => {
            let mine = input["username"]
                .as_str()
                .unwrap_or("")
                .trim_start_matches('@');
            if !is_handle(bot) || !bot.eq_ignore_ascii_case(mine) {
                return Value::Null;
            }
            cmd
        }
        None => head,
    };
    if name.is_empty()
        || name.chars().count() > 32
        || !name.chars().all(|c| c == '_' || c.is_alphanumeric())
    {
        return Value::Null;
    }
    let lower = name.to_lowercase();
    let name = canonical(&lower);
    let (arg, rest) = first(args);
    let timed = matches!(
        name,
        "ban" | "mute" | "rmute" | "delban" | "delmute" | "warn" | "delwarn"
    );
    let id = (!arg.is_empty() && arg.bytes().all(|c| c.is_ascii_digit()))
        || (matches!(
            name,
            "ban" | "unban" | "kick" | "mute" | "unmute" | "warn" | "unwarn" | "warns"
        ) && arg
            .strip_prefix('-')
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())));
    let by_reply = (timed || role_shortcut(name).is_some() || matches!(name, "role" | "unrole"))
        && input["hasReply"].as_bool() == Some(true);
    let (target, tail) = if (id && !by_reply) || arg.strip_prefix('@').is_some_and(is_handle) {
        (arg, rest)
    } else {
        ("", args)
    };
    let time = if timed {
        duration(tail)
    } else {
        Some((0, tail))
    };
    let (seconds, reason) = time.unwrap_or((0, tail));
    json!({
        "name": name, "args": args, "target": target, "seconds": seconds,
        "reason": reason, "invalidDuration": time.is_none()
    })
}

/// The boolean is true only for commands that remove an existing role.
pub fn role_shortcut(name: &str) -> Option<(&'static str, bool)> {
    let (base, remove) = name.strip_prefix("un").map_or((name, false), |s| (s, true));
    let role = match base {
        "cofounder" => "cofounder",
        "mod" => "moderator",
        "muter" => "muter",
        "manager" => "manager",
        "helper" => "helper",
        "cleaner" => "cleaner",
        "free" => "free",
        _ => return None,
    };
    Some((role, remove))
}

pub fn allowed(input: &Value) -> Value {
    let role = input["role"].as_str().unwrap_or("user");
    let name = input["name"].as_str().unwrap_or("");
    let admin = matches!(role, "owner" | "admin" | "cofounder");
    let permitted = match name {
        "start" | "help" | "support" | "cancel" | "rules" | "link" | "me" | "staff" | "geturl"
        | "pinned" | "report" | "fileid" | "translate" => true,
        "reload" | "info" | "infopvt" | "ban" | "kick" | "unban" | "warn" | "unwarn" | "warns"
        | "multiban" | "multikick" | "multiunban" | "dice" | "slot" | "lotteria" | "game" => {
            admin || role == "moderator"
        }
        "mute" | "unmute" | "rmute" | "runmute" | "multimute" | "multiunmute" => {
            admin || matches!(role, "moderator" | "muter")
        }
        "rdel" | "rdelall" => admin || matches!(role, "moderator" | "manager" | "cleaner"),
        "log" => admin || matches!(role, "moderator" | "manager" | "cleaner"),
        "npin" | "spin" | "unpinall" => admin,
        "del" | "logdel" => admin || matches!(role, "manager" | "cleaner"),
        "personal" | "alias" | "unalias" | "unpersonal" | "reply" | "unreply" | "commands"
        | "antiflood" | "badd" | "bdel" | "b2add" | "b2del" => admin,
        "block" | "unblock" | "protection" | "unprotection" | "silence" | "unsilence" => admin,
        "mutelist" => admin || matches!(role, "moderator" | "muter"),
        "banlist" => admin || role == "moderator",
        "ammoniti" | "top10" | "views" | "addviews" | "chatid" => admin,
        "cofounder" | "uncofounder" | "admin" | "unadmin" => role == "owner",
        "whosettings" | "backup" => matches!(role, "owner" | "cofounder"),
        "restore" | "multisend" | "blacklist" => admin,
        "status" | "umh" | "pro" | "unpro" | "groups" | "ownedgroups" => admin,
        "lang" | "unlink" => admin,
        _ if role_shortcut(name).is_some() => admin,
        "role" | "unrole" | "listroles" | "settings" | "pvtconfig" | "delwarn" | "delban"
        | "delmute" | "delkick" | "send" | "intervention" | "inactives" | "pin" | "editpin"
        | "delpin" | "repin" | "unpin" | "list" | "graphic" | "trend" | "magic" | "unmagic"
        | "topic_default" | "topic_captcha" | "topic_welcome" | "delall" | "delallgo"
        | "multidel" => admin,
        _ => false,
    };
    Value::Bool(permitted)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cmd(text: &str) -> Value {
        parse(&json!({"text": text, "username": "OurBot"}))
    }

    #[test]
    fn management_shortcuts_preserve_admin_access() {
        for (command, expected) in [
            ("диагностика", "status"),
            ("статус", "status"),
            ("группы", "groups"),
            ("groupspro", "ownedgroups"),
            ("umh", "umh"),
            ("pro", "pro"),
            ("unpro", "unpro"),
        ] {
            let name = &cmd(&format!("/{command}@OurBot"))["name"];
            assert_eq!(name, expected);
            for (role, granted) in [
                ("admin", true),
                ("owner", true),
                ("moderator", false),
                ("user", false),
            ] {
                assert_eq!(allowed(&json!({"name": name, "role": role})), granted);
            }
        }
    }

    #[test]
    fn command_scope_and_aliases() {
        for s in [
            "hello /mute",
            "/ban@other_bot 1",
            "/ban@@OurBot 1",
            " / ban",
            ".",
            "/!test",
        ] {
            assert_eq!(cmd(s), Value::Null, "{s}");
        }
        assert_eq!(
            cmd("/BaN@ourBOT 123456 2д4ч30м флуд"),
            json!({
                "name":"ban", "target":"123456", "seconds":189000, "reason":"флуд",
                "args":"123456 2д4ч30м флуд", "invalidDuration":false
            })
        );
        assert_eq!(cmd("!МУТ @Anyone 1 ч 5 минут грубость")["seconds"], 3900);
        assert_eq!(cmd(".мут 15m\nпричина")["reason"], "причина");
        assert_eq!(cmd("/myTEAM_2")["name"], "myteam_2");
        assert_eq!(cmd("/pin 2h exam")["args"], "2h exam");
        assert_eq!(cmd("/ban @a спам")["seconds"], 0);
        assert_eq!(cmd("/ban @a спам")["invalidDuration"], false);
        assert_eq!(cmd("/ban @a спам")["reason"], "спам");
    }

    #[test]
    fn compact_and_spelled_durations_are_equivalent() {
        let c = cmd("/ban @user 3 months, 2 days, 12 hours, 4 minutes, 34 seconds bot");
        assert_eq!(c["seconds"], 3 * 2_592_000 + 2 * 86_400 + 43_200 + 274);
        assert_eq!(c["reason"], "bot");
        assert_eq!(
            cmd("/mute 42 1 месяц 1 неделя 30 секунд")["seconds"],
            3_196_830
        );
        assert_eq!(cmd("/mute @user 30s")["seconds"], 30);
        assert_eq!(cmd("/mute @user 1M")["seconds"], 30 * 86_400);
        assert_eq!(cmd("/mute @user 1m")["seconds"], 60);
        assert_eq!(
            cmd("/ban @user 1M 3d 2h 4m spam")["seconds"],
            33 * 86_400 + 2 * 3600 + 4 * 60
        );
        assert_eq!(cmd("/ban @user 1М")["seconds"], 60);
        assert_eq!(duration_seconds("12M5d"), Some(365 * 86_400));
        assert_eq!(duration_seconds("13M"), None);
        assert_eq!(cmd("/mute @user 29s")["invalidDuration"], true);
        assert_eq!(cmd("/mute @user 1d, 2bad")["invalidDuration"], true);
    }

    #[test]
    fn malformed_durations_do_not_become_forever() {
        for t in [
            "0m",
            "5",
            "1.5h",
            ".5h",
            "20s",
            "2ч5",
            "555555555555555h",
            "-3d",
            "30х",
            "2m30z",
            "366d",
            "99999999w",
            "1d -2h",
        ] {
            let c = cmd(&format!("/mute @u {t}"));
            assert_eq!(c["invalidDuration"], true, "{t}");
        }
        assert_eq!(cmd("/ban @u 365d")["seconds"], MAX_DURATION);
        assert_eq!(cmd("/ban @u 60s")["seconds"], 60);
        let c = parse(&json!({"text": "/mute 20", "hasReply":true}));
        assert_eq!(c["invalidDuration"], true);
    }

    #[test]
    fn dot_commands_keep_target_duration_and_required_role() {
        let c = cmd(".МУТ@OurBot 123456 2ч15м реклама");
        assert_eq!(c["target"], "123456");
        assert_eq!(c["seconds"], 8100);
        assert_eq!(c["reason"], "реклама");
        assert_eq!(allowed(&json!({"role":"user","name":c["name"]})), false);
        assert_eq!(allowed(&json!({"role":"muter","name":c["name"]})), true);
        assert!(cmd(".ban@AnotherBot 123456 30d").is_null());
        assert_eq!(cmd(".ban @target 35000d")["invalidDuration"], true);
    }

    #[test]
    fn access_is_by_command_not_a_single_staff_flag() {
        for (role, name, expected) in [
            ("owner", "pin", true),
            ("admin", "delwarn", true),
            ("moderator", "delwarn", false),
            ("moderator", "ban", true),
            ("muter", "ban", false),
            ("muter", "mute", true),
            ("manager", "logdel", true),
            ("cleaner", "settings", false),
            ("user", "geturl", true),
            ("user", "fileid", true),
            ("free", "warn", false),
            ("user", "info", false),
            ("user", "unknown", false),
        ] {
            assert_eq!(
                allowed(&json!({ "name": name, "role": role })),
                expected,
                "{role} {name}"
            );
        }
    }
}
