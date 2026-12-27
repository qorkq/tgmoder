//! Telegram and web destinations from ordinary text, captions and entities.
//! No network requests are made here. Only the transport can confirm whether
//! a bare @name is a public group or channel.
use crate::engine::{items, visible};
use serde_json::Value;

/// Numeric IDs pin forwarded origins. Public links also require a live or
/// recently verified username-to-ID match before using this exception.
pub const SHARED: &[(i64, &str)] = &[
    (-1001005640892, "telegram"),
    (-1001224624669, "TelegramTips"),
    (-1001004276399, "BotNews"),
];

pub fn shared_id(name: &str) -> Option<i64> {
    SHARED
        .iter()
        .find(|(_, s)| s.eq_ignore_ascii_case(name))
        .map(|(id, _)| *id)
}

const TELEGRAM_HOSTS: [&str; 3] = ["t.me", "telegram.me", "telegram.dog"];

fn same_or_subdomain(host: &str, domain: &str) -> bool {
    !domain.is_empty()
        && (host == domain || host.strip_suffix(domain).is_some_and(|p| p.ends_with('.')))
}

fn valid_handle(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn bot_name(name: &str) -> bool {
    name.len() >= 5 && (name.ends_with("bot") || name == "botfather")
}

pub fn normalize_exception(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(s) = raw.strip_prefix('@') {
        return valid_handle(s).then(|| format!("t.me/{}", s.to_ascii_lowercase()));
    }
    let dest = Link::parse(raw, true)?;
    if dest.telegram
        && !dest.traversal()
        && let Some(name) = dest.account()
        && dest.bare_account()
    {
        return Some(format!("t.me/{name}"));
    }
    if let Some(hash) = dest.invite() {
        return Some(format!("t.me/+{hash}"));
    }
    Some(raw.to_owned())
}

/// Address suitable for getChat, without following arbitrary links. An invite
/// hash cannot be resolved this way and is never sent as a public username.
pub fn source_address(raw: &str) -> Option<Value> {
    let raw = raw.trim();
    if let Ok(id) = raw.parse::<i64>() {
        return (-9_007_199_254_740_991..0)
            .contains(&id)
            .then_some(Value::from(id));
    }
    if let Some(name) = raw.strip_prefix('@') {
        return valid_handle(name).then(|| Value::from(format!("@{}", name.to_ascii_lowercase())));
    }
    let link = Link::parse(raw, true)?;
    if let Some(id) = link.internal_id() {
        return Some(Value::from(id));
    }
    link.account().map(|name| Value::from(format!("@{name}")))
}

pub fn matches_public_name(chat: &Value, name: &str) -> bool {
    valid_handle(name)
        && matches!(chat["type"].as_str(), Some("supergroup" | "channel"))
        && chat["id"]
            .as_i64()
            .is_some_and(|id| (-9_007_199_254_740_991..0).contains(&id))
        && std::iter::once(&chat["username"])
            .chain(items(&chat["active_usernames"]))
            .filter_map(Value::as_str)
            .any(|s| s.eq_ignore_ascii_case(name))
}

/// A link exception is tied to the displayed address. For a private source,
/// only its internal message links are covered, never unknown invitations.
pub fn source_link(chat: &Value) -> Option<String> {
    if let Some(name) = chat["username"]
        .as_str()
        .filter(|n| matches_public_name(chat, n))
    {
        return Some(format!("t.me/{}", name.to_ascii_lowercase()));
    }
    let id = chat["id"].as_i64()?;
    if matches!(chat["type"].as_str(), Some("supergroup" | "channel"))
        && (-1_999_999_999_999..-1_000_000_000_000).contains(&id)
    {
        return Some(format!("t.me/c/{}", -id - 1_000_000_000_000));
    }
    None
}

pub fn telegram_exception(raw: &str) -> bool {
    raw.starts_with('@') || Link::parse(raw, true).is_some_and(|v| v.telegram)
}

#[derive(Clone)]
struct Link {
    host: String,
    path: String,
    telegram: bool,
}

fn query(raw: &str, key: &str) -> Option<String> {
    let mut fields =
        url::form_urlencoded::parse(raw.as_bytes()).filter(|(k, _)| k.eq_ignore_ascii_case(key));
    let found = fields.next()?.1.into_owned();
    fields.next().is_none().then_some(found)
}

impl Link {
    fn user(name: &str) -> Self {
        Self {
            host: "t.me".into(),
            path: name.to_ascii_lowercase(),
            telegram: true,
        }
    }

    fn parse(raw: &str, entity: bool) -> Option<Self> {
        let raw = raw
            .trim()
            .trim_end_matches(['.', '!', '?', ':', ')', ']', '}', '»']);
        let (scheme, address) = raw
            .split_once("://")
            .filter(|(s, _)| s.chars().all(|c| c.is_ascii_alphabetic()))
            .unwrap_or(("", raw));
        if scheme.eq_ignore_ascii_case("tg") {
            if let Some((kind, fields)) = address.split_once('?') {
                let fields = fields.split('#').next()?;
                match kind.trim_end_matches('/').to_ascii_lowercase().as_str() {
                    "resolve" => {
                        if let Some(name) = query(fields, "domain").filter(|s| valid_handle(s)) {
                            return Some(Self::user(&name));
                        }
                    }
                    "join" => {
                        if let Some(hash) = query(fields, "invite").filter(|s| valid_hash(s)) {
                            return Some(Self {
                                host: "t.me".into(),
                                path: format!("+{hash}"),
                                telegram: true,
                            });
                        }
                    }
                    "privatepost" => {
                        if let Some(channel) = query(fields, "channel")
                            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                        {
                            return Some(Self {
                                host: "t.me".into(),
                                path: format!("c/{channel}"),
                                telegram: true,
                            });
                        }
                    }
                    _ => {}
                }
            }
            return Some(Self {
                host: "tg:".into(),
                path: address.to_owned(),
                telegram: true,
            });
        }
        let end = address.find(['/', '?', '#', '\\']).unwrap_or(address.len());
        let authority = &address[..end];
        let path = address[end..].trim_start_matches('/').trim_end_matches('/');
        if !entity && scheme.is_empty() && authority.contains('@') {
            return None;
        }
        let host_port = authority.rsplit('@').next()?;
        let host = match host_port.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => h,
            _ => host_port,
        }
        .trim_end_matches('.')
        .to_lowercase();
        if host.is_empty() {
            return None;
        }
        if !entity && scheme.is_empty() {
            let (first, suffix) = host.rsplit_once('.')?;
            if first.is_empty()
                || suffix.chars().count() < 2
                || !suffix.chars().all(char::is_alphabetic)
                || !first
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '.'))
            {
                return None;
            }
        }
        let telegram = TELEGRAM_HOSTS
            .iter()
            .any(|suffix| same_or_subdomain(&host, suffix));
        Some(Self {
            host,
            path: path.into(),
            telegram,
        })
    }

    fn traversal(&self) -> bool {
        self.path.contains('\\')
            || self.path.split('/').any(|part| {
                matches!(
                    part.to_ascii_lowercase().as_str(),
                    ".." | "%2e%2e" | ".%2e" | "%2e."
                )
            })
    }

    fn primary(&self) -> bool {
        TELEGRAM_HOSTS.contains(&self.host.as_str())
    }

    fn parts(&self) -> impl Iterator<Item = &str> {
        self.path
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .split('/')
    }

    fn account(&self) -> Option<String> {
        if !self.telegram || self.traversal() {
            return None;
        }
        let name = if !self.primary() {
            TELEGRAM_HOSTS
                .into_iter()
                .find_map(|base| self.host.strip_suffix(base)?.strip_suffix('.'))?
        } else {
            let mut parts = self.parts();
            let head = parts.next()?;
            match head.to_ascii_lowercase().as_str() {
                "s" => parts.next()?,
                "c" | "joinchat" | "proxy" | "socks" | "addstickers" | "addemoji" | "share"
                | "iv" | "login" | "addlist" | "setlanguage" | "boost" | "bg" | "contact"
                | "invoice" | "giftcode" | "m" | "nft" | "confirmphone" | "addtheme"
                | "addstyle" | "apps" | "addcontact" | "wallet" => return None,
                _ => head,
            }
        };
        valid_handle(name).then(|| name.to_ascii_lowercase())
    }

    fn bare_account(&self) -> bool {
        if self.primary() {
            self.path == self.parts().next().unwrap_or_default()
        } else {
            self.path.is_empty()
        }
    }

    fn invite(&self) -> Option<&str> {
        if !self.primary() || self.traversal() {
            return None;
        }
        let mut parts = self.parts();
        let first = parts.next()?;
        let hash = if first.eq_ignore_ascii_case("joinchat") {
            parts.next()?
        } else {
            first.strip_prefix('+')?
        };
        (valid_hash(hash) && parts.next().is_none()).then_some(hash)
    }

    fn internal_id(&self) -> Option<i64> {
        if !self.primary() || self.traversal() {
            return None;
        }
        let mut p = self.parts();
        if p.next()? != "c" {
            return None;
        }
        let channel = p
            .next()?
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0 && *n < 1_000_000_000_000)?;
        Some(-(1_000_000_000_000 + channel as i64))
    }

    fn allowed(&self, exceptions: &[Value]) -> bool {
        if self.traversal() {
            return false;
        }
        exceptions.iter().filter_map(Value::as_str).any(|s| {
            let Some(other) = Self::parse(s, true) else {
                return false;
            };
            if self.telegram && other.telegram {
                if let Some(hash) = self.invite()
                    && other.invite() == Some(hash)
                {
                    return true;
                }
                if other.bare_account()
                    && let Some(name) = other.account()
                {
                    return self.account().is_some_and(|n| n == name);
                }
            }
            if other.path.is_empty() {
                return same_or_subdomain(&self.host, &other.host);
            }
            if self.host != other.host {
                return false;
            }
            self.path == other.path
                || self
                    .path
                    .strip_prefix(&other.path)
                    .is_some_and(|p| p.starts_with(['/', '?', '#']))
        })
    }
}

fn valid_hash(hash: &str) -> bool {
    (4..=128).contains(&hash.len())
        && hash
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[derive(Default)]
pub struct Scan {
    pub telegram: bool,
    pub telegram_url: bool,
    pub external: bool,
    pub mentions: u64,
    pub foreign_bot: bool,
    pub handles: Vec<String>,
    pub shared: Vec<String>,
    pub invites: Vec<String>,
}

struct Policy<'a> {
    cfg: &'a Value,
    group: &'a Value,
    confirmed: &'a Value,
    matched_shared: &'a Value,
    known_invites: &'a Value,
    bot: &'a str,
}
impl Policy<'_> {
    fn permits(&self, url: &Link) -> bool {
        if url.allowed(items(&self.cfg["allowedLinks"])) {
            return true;
        }
        if !url.telegram {
            return false;
        }
        if let Some(name) = url.account()
            && (self.group["username"]
                .as_str()
                .is_some_and(|s| name.eq_ignore_ascii_case(s))
                || items(&self.group["active_usernames"])
                    .iter()
                    .any(|s| s.as_str().is_some_and(|s| name.eq_ignore_ascii_case(s)))
                || name.eq_ignore_ascii_case(self.bot)
                || (self.cfg["sharedTelegram"] == true
                    && items(self.matched_shared).iter().any(|s| s == &name)))
        {
            return true;
        }
        if let Some(id) = url.internal_id()
            && self.group["id"] == id
        {
            return true;
        }
        if let Some(hash) = url.invite() {
            if items(self.known_invites).iter().any(|s| s == hash) {
                return true;
            }
            if [&self.cfg["link"], &self.group["invite_link"]]
                .into_iter()
                .filter_map(|v| v.as_str())
                .filter_map(|s| Link::parse(s, true))
                .any(|v| v.invite() == Some(hash))
            {
                return true;
            }
        }
        false
    }
}

impl Scan {
    fn link(&mut self, s: &str, entity: bool, policy: &Policy<'_>) {
        let Some(url) = Link::parse(s, entity) else {
            return;
        };
        if policy.permits(&url) {
            return;
        }
        if url.telegram {
            if policy.cfg["sharedTelegram"] == true
                && let Some(name) = url.account()
                && shared_id(&name).is_some()
                && !self.shared.contains(&name)
            {
                self.shared.push(name);
            }
            if let Some(hash) = url.invite()
                && !self.invites.iter().any(|s| s == hash)
                && self.invites.len() < 32
            {
                self.invites.push(hash.to_owned());
            }
            self.telegram_url = true;
            // The Telegram bot switch only controls the specialised rule.
            // A bare @name is never considered a URL by the general one.
            self.telegram |=
                policy.cfg["telegramBots"] != false || !url.account().is_some_and(|n| bot_name(&n));
        } else {
            self.external = true;
        }
    }

    fn handle(&mut self, raw: &str, policy: &Policy<'_>) {
        let Some(rest) = raw.strip_prefix('@') else {
            return;
        };
        let name = rest
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.len() < 4 || !valid_handle(&name) || policy.permits(&Link::user(&name)) {
            return;
        }
        if bot_name(&name) {
            self.telegram |=
                policy.cfg["telegramBots"] == true && policy.cfg["telegramNames"] == true;
        } else if policy.cfg["telegramNames"] == true {
            if items(policy.confirmed).iter().any(|s| s == &name) {
                self.telegram = true;
            } else if self.handles.len() < 8 && !self.handles.contains(&name) {
                self.handles.push(name);
            }
        }
    }
    fn command(&mut self, token: &str, username: &str) {
        if let Some((cmd, other)) = token
            .strip_prefix(crate::commands::PREFIXES)
            .and_then(|v| v.split_once('@'))
        {
            let name = other
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            if !cmd.is_empty()
                && cmd.chars().all(|c| c == '_' || c.is_alphanumeric())
                && !name.is_empty()
                && !name.eq_ignore_ascii_case(username)
            {
                self.foreign_bot = true;
            }
        }
    }

    fn inspect(raw: &str, clean: &str, entities: &Value, policy: &Policy<'_>) -> Self {
        let mut flags = Self::default();
        let mut mentions = 0;
        let mut named = 0;
        // Telegram counts entity offsets and lengths in UTF-16, not UTF-8 bytes.
        let mut units = None;
        for entity in items(entities) {
            match entity["type"].as_str().unwrap_or("") {
                "text_mention" => named += 1,
                "text_link" => {
                    if let Some(url) = entity["url"].as_str() {
                        flags.link(url, true, policy);
                    }
                }
                ty @ ("url" | "bot_command" | "mention") => {
                    if ty == "mention" {
                        mentions += 1;
                    }
                    let content =
                        units.get_or_insert_with(|| raw.encode_utf16().collect::<Vec<_>>());
                    let extract = || {
                        let pos = usize::try_from(entity["offset"].as_u64()?).ok()?;
                        let len = usize::try_from(entity["length"].as_u64()?).ok()?;
                        String::from_utf16(content.get(pos..pos.checked_add(len)?)?).ok()
                    };
                    if let Some(text) = extract() {
                        if ty == "url" {
                            flags.link(&text, true, policy);
                        } else if ty == "mention" {
                            flags.handle(&text, policy);
                        } else {
                            flags.command(&text, policy.bot);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut plain = 0;
        // A semicolon is also punctuation separating URLs in plain text.
        // Inspect a command at the start before splitting on that separator.
        if let Some(head) = clean
            .split_whitespace()
            .next()
            .filter(|s| s.starts_with(';'))
        {
            flags.command(head, policy.bot);
        }
        for token in clean.split(|c: char| c.is_whitespace() || "()[]{}<>\"'«»,;".contains(c)) {
            if token.starts_with(crate::commands::PREFIXES) && token.contains('@') {
                flags.command(token, policy.bot);
            } else if let Some(after) = token.strip_prefix('@') {
                if after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                    plain += 1;
                    flags.handle(token, policy);
                }
            } else if token.contains('.') || token.contains("://") {
                flags.link(token, false, policy);
            }
        }
        flags.mentions = (named + mentions).max(plain);
        flags
    }
}

pub fn scan(input: &Value, msg: &Value) -> Scan {
    let raw = msg["text"]
        .as_str()
        .or_else(|| msg["caption"].as_str())
        .unwrap_or_default();
    let entities = if msg["text"].is_string() {
        &msg["entities"]
    } else {
        &msg["caption_entities"]
    };
    let bot = input["username"]
        .as_str()
        .unwrap_or_default()
        .trim_start_matches('@');
    let group = if input["group"].is_object() {
        &input["group"]
    } else {
        &msg["chat"]
    };
    let policy = Policy {
        cfg: &input["config"],
        group,
        confirmed: &input["publicHandles"],
        matched_shared: &input["matchedShared"],
        known_invites: &input["ownInvites"],
        bot,
    };
    Scan::inspect(raw, &visible(raw), entities, &policy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::evaluate, settings};
    use serde_json::json;

    fn decision(text: &str, cfg: &Value) -> Value {
        evaluate(
            &json!({"config":cfg,"message":{"chat":{"id":-1001234567890_i64,"username":"ExampleGroup"},"text":text},"username":"OwnBot"}),
        )
    }

    #[test]
    fn internal_topics_bot_links_and_aliases_follow_their_own_controls() {
        let cfg = json!({"telegram":"warn","telegramBots":false,"allowedLinks":["t.me/SafeChat","t.me/+AbCdE"]});
        for link in [
            "t.me/ExampleGroup/5",
            "telegram.me/EXAMPLEGROUP",
            "https://examplegroup.t.me/15",
            "t.me/s/ExampleGroup/4",
            "https://t.me/c/1234567890/15/28",
            "tg://privatepost?post=1&channel=1234567890",
            "t.me/Third_Bot?start=abc",
            "tg://resolve?start=hello&domain=OtherBot",
            "tg://resolve?domain=ownbot",
            "https://t.me/joinchat/AbCdE",
            "tg://join?invite=AbCdE",
            "safechat.t.me/782",
            "tg://resolve?post=4&domain=SafeChat",
            "t.me/s/safechat/123",
        ] {
            assert!(decision(link, &cfg).is_null(), "{link}");
        }
        for link in [
            "t.me/examplegroupx",
            "t.me/c/1234000000/8",
            "https://false.t.me/ExampleGroup",
            "tg://privatepost?channel=1234555555&post=7",
            "t.me/safechat/../else",
            "tg://resolve?domain=SafeChat&domain=other",
            "t.me/+abcde",
            "t.me/examplegroup/%2E%2e/other",
            "t.me/somewhere/27",
            "https://t.me/SafeChat/34 t.me/foreign",
        ] {
            assert_eq!(decision(link, &cfg)["rule"], "telegram", "{link}");
        }
        let mut cfg = cfg;
        cfg["telegramBots"] = json!(true);
        assert_eq!(decision("t.me/Third_Bot", &cfg)["rule"], "telegram");
        assert!(decision("t.me/OwnBot", &cfg).is_null());
        assert!(decision("@Third_Bot", &cfg).is_null());
        cfg["telegramNames"] = json!(true);
        assert_eq!(decision("@Third_Bot", &cfg)["rule"], "telegram");
        assert!(decision("/start@Third_Bot", &cfg).is_null());
        assert!(decision("e-mail test@Third_Bot.net", &cfg).is_null());
    }

    #[test]
    fn bare_mentions_require_confirmed_telegram_chats_and_preserve_mention_limits() {
        let mut m = json!({"config":{"telegram":"mute","telegramNames":true,"allowedLinks":["t.me/allowed"]},
            "message":{"caption":"🙂@NewsNow, @friend @Allowed","caption_entities":[{"type":"mention","offset":2,"length":8}]}});
        let scan = scan(&m, &m["message"]);
        assert!(scan.handles.contains(&"newsnow".into()));
        assert!(!scan.handles.contains(&"allowed".into()));
        assert!(evaluate(&m).is_null());
        m["publicHandles"] = json!(["newsnow"]);
        assert_eq!(evaluate(&m)["action"], "mute");
        m["config"]["telegramNames"] = json!(false);
        assert!(evaluate(&m).is_null());
        m["config"]["mentions"] = json!("warn");
        m["config"]["maxMentions"] = json!(1);
        assert_eq!(evaluate(&m)["rule"], "mentions");
    }

    #[test]
    fn adding_and_removing_link_exceptions_never_replaces_the_other_category() {
        let mut cfg = settings::defaults();
        cfg["allowedLinks"] = json!(["example.com/news", "t.me/Trusted"]);
        let (next, page) = settings::change(
            &cfg,
            "allow_telegram_add",
            Some("@TRUSTED, @NewsFeed\nhttps://t.me/+AbCdE"),
        )
        .unwrap();
        assert_eq!(page, "allow_telegram");
        assert_eq!(
            next["allowedLinks"],
            json!([
                "example.com/news",
                "t.me/Trusted",
                "t.me/newsfeed",
                "t.me/+AbCdE"
            ])
        );
        assert!(settings::change(&next, "allow_telegram_add", Some("example.org")).is_err());
        assert!(settings::change(&next, "allow_links_add", Some("@News")).is_err());
        assert!(settings::change(&next, "allow_telegram_del", Some("@TRUSTED, @Unknown")).is_err());
        let (next, _) = settings::change(&next, "allow_telegram_del", Some("@TRUSTED")).unwrap();
        let (next, _) = settings::change(&next, "allow_links_add", Some("example.net")).unwrap();
        let (next, _) =
            settings::change(&next, "allow_links_del", Some("example.com/news")).unwrap();
        assert_eq!(
            next["allowedLinks"],
            json!(["t.me/newsfeed", "t.me/+AbCdE", "example.net"])
        );
        let page = settings::settings(&json!({"id":-1}), &next, "allow_links");
        assert!(!page.to_string().contains("AbCdE"));
        assert!(page.to_string().contains("example.net"));
    }

    #[test]
    fn link_deletion_is_independent_and_survives_legacy_actions() {
        for (rule, raw) in [
            ("links", "example.org"),
            ("telegram", "t.me/public_channel"),
        ] {
            let mut cfg = settings::defaults();
            cfg[rule] = json!("delete");
            assert_eq!(decision(raw, &cfg)["action"], "delete");
            let (cfg, _) = settings::change(&cfg, &format!("{rule}Delete"), None).unwrap();
            assert!(decision(raw, &cfg).is_null());
            let (cfg, _) = settings::change(&cfg, &format!("{rule}.warn"), None).unwrap();
            assert_eq!(decision(raw, &cfg)["delete"], false);
            let (cfg, _) = settings::change(&cfg, &format!("{rule}Delete"), None).unwrap();
            assert_eq!(decision(raw, &cfg)["delete"], true);
            let (cfg, _) = settings::change(&cfg, &format!("{rule}.off"), None).unwrap();
            assert_eq!(decision(raw, &cfg)["action"], "delete");
        }
    }

    #[test]
    fn shared_forward_exceptions_require_the_channel_id_not_the_name() {
        let mut sample = json!({"config":{"forward":"delete","sharedTelegram":true},"message":{"forward_origin":{
            "type":"channel","chat":{"id":SHARED[0].0,"username":"new_name","type":"channel"}}}});
        assert!(evaluate(&sample).is_null());
        sample["message"]["forward_origin"]["chat"] =
            json!({"id":-1122,"username":"telegram","type":"channel"});
        assert_eq!(evaluate(&sample)["rule"], "forward");
        sample["message"]["forward_origin"]["chat"]["id"] = json!(SHARED[0].0);
        sample["config"]["sharedTelegram"] = json!(false);
        assert_eq!(evaluate(&sample)["rule"], "forward");
    }
}
