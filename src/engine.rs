//! Pure moderation decisions. The caller handles staff exemptions, storage and
//! side effects. One update produces at most one sanction, even for many matches.
use crate::settings::forwarding;
use serde_json::{Value, json};

pub(crate) fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(crate) fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !matches!(c,
                '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
                '\u{2060}'..='\u{2069}' | '\u{feff}'
            )
        })
        .collect()
}

fn script(c: char) -> &'static str {
    match c as u32 {
        0x0041..=0x005a
        | 0x0061..=0x007a
        | 0xc0..=0x024f
        | 0x1e00..=0x1eff
        | 0xff21..=0xff3a
        | 0xff41..=0xff5a => "latin",
        0x400..=0x52f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => "cyrillic",
        0x600..=0x6ff
        | 0x750..=0x77f
        | 0x870..=0x8ff
        | 0xfb50..=0xfdff
        | 0xfe70..=0xfeff
        | 0x1ee00..=0x1eeff => "arabic",
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af => "chinese",
        0x590..=0x5ff | 0xfb1d..=0xfb4f => "hebrew",
        0x900..=0x97f | 0xa8e0..=0xa8ff => "devanagari",
        0x980..=0x9ff => "bengali",
        _ => "",
    }
}

fn scripts(s: &str) -> Vec<&'static str> {
    let mut result = Vec::with_capacity(7);
    for c in s.chars().filter(|c| c.is_alphabetic()) {
        let kind = script(c);
        if !kind.is_empty() && !result.contains(&kind) {
            result.push(kind);
        }
    }
    result
}

pub(crate) fn name_action<'a>(cfg: &'a Value, kind: &str) -> &'a str {
    if let Some(action) = cfg["nameRules"][kind].as_str() {
        return action;
    }
    if items(&cfg["nameAlphabets"]).iter().any(|key| key == kind) {
        return cfg["nameFilter"].as_str().unwrap_or("off");
    }
    "off"
}

fn profile_delete(cfg: &Value, action: &str) -> bool {
    action == "delete"
        || (action != "off"
            && cfg["checkDelete"]
                .as_bool()
                .unwrap_or(cfg["keepMessages"] != true))
}

use crate::word_rules::blocked as blocked_word;

// Only inspect textual labels available to the bot. This is not a vision model.
fn adult_label(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("18+")
        || lower.contains('🔞')
        || lower.split(|c: char| !c.is_alphabetic()).any(|word| {
            word.starts_with("порно")
                || word.starts_with("porn")
                || matches!(
                    word,
                    "xxx"
                        | "nsfw"
                        | "onlyfans"
                        | "xvideos"
                        | "xhamster"
                        | "hentai"
                        | "хентай"
                        | "эротика"
                        | "nudes"
                        | "секс"
                        | "sex"
                        | "сексвидео"
                )
        })
}

fn profile_checks(input: &Value, mut hit: impl FnMut(&'static str, &'static str)) {
    let user = &input["message"]["from"];
    let config = &input["config"];
    if input["inviteGate"] == true && config["checkInvite"] == "gate" && input["join"] != true {
        hit("entryInvites", "Ещё не выполнено условие по приглашениям");
    }
    if user["username"].as_str().unwrap_or("").trim().is_empty() {
        hit("checks", filter_reason("checks"));
    }
    let surname = user["last_name"].as_str().unwrap_or("").trim();
    if surname.is_empty() {
        hit("surname", filter_reason("surname"));
    }
    if input["hasAvatar"] == false {
        hit("avatar", filter_reason("avatar"));
    }
    if input["subscribed"] == false {
        hit("subscription", filter_reason("subscription"));
    }
    if input["invited"]
        .as_u64()
        .is_some_and(|n| n < config["inviteCount"].as_u64().unwrap_or(1))
    {
        hit("checkInvite", filter_reason("checkInvite"));
    }
    let profile_words = config["words2Profile"] == true
        && !items(&config["bannedWords2"]).is_empty()
        && (active(config, "words2") || filter_action(config, "words2").1);
    if active(config, "spamName") || profile_words {
        let name = visible(&format!(
            "{} {}",
            user["first_name"].as_str().unwrap_or(""),
            surname
        ));
        if profile_words {
            let handle = user["username"]
                .as_str()
                .unwrap_or("")
                .trim()
                .trim_start_matches('@');
            if blocked_word(&name, &config["bannedWords2"])
                || (!handle.is_empty()
                    && crate::word_rules::blocked_handle(
                        &visible(&format!("@{handle}")),
                        &config["bannedWords2"],
                    ))
            {
                hit("words2", "Запрещённое слово в профиле");
            }
        }
        if active(config, "spamName")
            && (blocked_word(&name, &config["bannedWords"])
                || blocked_word(&name, &config["bannedWords2"]))
        {
            hit("spamName", filter_reason("spamName"));
        }
    }
}

fn active(config: &Value, rule: &str) -> bool {
    !matches!(config[rule].as_str(), None | Some("off"))
}

/// These controls split the sanction from deletion. A stored `delete` from an
/// older version still means deletion without a separate punishment.
pub(crate) fn filter_action<'a>(cfg: &'a Value, rule: &str) -> (&'a str, bool) {
    let action = cfg[rule].as_str().unwrap_or("off");
    if action == "delete" {
        return ("off", true);
    }
    let delete = match rule {
        "words" => cfg["wordsDelete"]
            .as_bool()
            .unwrap_or(cfg["keepMessages"] != true),
        "words2" => cfg["words2Delete"] != false,
        "length" => cfg["lengthDelete"] == true,
        "channel" => cfg["channelDelete"] == true,
        "links" | "telegram" => cfg[format!("{rule}Delete")]
            .as_bool()
            .unwrap_or(action != "off" && cfg["keepMessages"] != true),
        _ => false,
    };
    (action, delete)
}

fn night_media(msg: &Value) -> bool {
    let mut media = false;
    media_kinds(msg, |kind| {
        // Do not classify text with special formatting, capitals, an inline
        // bot attribution or a custom emoji as a media attachment.
        media |= !matches!(
            kind,
            "caps" | "spoiler" | "emoji" | "custom_emoji" | "guest_bot" | "via_bot"
        );
    });
    media || msg["sticker"].is_object()
}

fn blocked_attachment(msg: &Value, config: &Value) -> bool {
    let Some(entries) = config["blockedMedia"].as_object().filter(|v| !v.is_empty()) else {
        return false;
    };
    ["sticker", "animation"].into_iter().any(|kind| {
        let file = &msg[kind];
        file["file_unique_id"]
            .as_str()
            .is_some_and(|id| entries.contains_key(&format!("file:{id}")))
            || (kind == "sticker"
                && file["set_name"].as_str().is_some_and(|set| {
                    entries.contains_key(&format!("pack:{}", set.to_ascii_lowercase()))
                }))
    })
}

/// A representative rejection reason when a rule covers multiple cases.
pub(crate) fn filter_reason(rule: &str) -> &'static str {
    match rule {
        "checks" => "У участника нет имени пользователя",
        "surname" => "Не указана фамилия",
        "avatar" => "Нет фотографии профиля",
        "subscription" => "Нет обязательной подписки",
        "checkInvite" => "Приглашено недостаточно участников",
        "spamName" => "Запрещённое слово в имени",
        "quote" => "Цитата из другого чата",
        "repeated" => "Повтор сообщения",
        "porn" => "Нежелательный контент 18+",
        "flood" => "Слишком много сообщений подряд",
        "forward" => "Пересылка из другого чата",
        "telegram" => "Ссылка Telegram",
        "mentions" => "Слишком много упоминаний",
        "block" => "Команда другого бота",
        "links" => "Ссылка на сайт",
        "words" => "Запрещённое слово",
        "words2" => "Запрещённое слово из второго списка",
        "alphabet" => "Запрещённый алфавит",
        "media" => "Запрещённый тип медиа",
        "nameFilter" => "Запрещённый алфавит в имени",
        "length" => "Превышена длина сообщения",
        _ => "Нарушение правил группы",
    }
}

fn message_checks(input: &Value, msg: &Value, mut hit: impl FnMut(&'static str, &'static str)) {
    let config = &input["config"];
    let raw = msg["text"]
        .as_str()
        .or_else(|| msg["caption"].as_str())
        .unwrap_or("");
    let clean = visible(raw);
    let active = |rule: &str| active(config, rule);
    let entities = if msg["text"].is_string() {
        &msg["entities"]
    } else {
        &msg["caption_entities"]
    };

    let media = || std::iter::once(msg).chain(items(&msg["article_media"]));
    let late_edit = input["edited"] == true
        && config["deleteLateEdits"] == true
        && msg["date"]
            .as_i64()
            .zip(msg["edit_date"].as_i64())
            .is_some_and(|(sent, edited)| {
                sent > 0
                    && edited.saturating_sub(sent)
                        >= config["editDelay"].as_i64().unwrap_or(60).clamp(1, 172800)
            });
    if input["edited"] == true && config["deleteEdited"] == true {
        hit("edited", "Изменение сообщения");
    } else if late_edit && media().any(night_media) {
        hit("edited", "Поздняя правка сообщения с вложением");
    }
    if media().any(|m| blocked_attachment(m, config)) {
        hit("blockedMedia", "Заблокированный стикер, набор или GIF");
    }
    if msg["sender_chat"]["type"] == "channel"
        && msg["is_automatic_forward"] != true
        && !items(&config["exceptChannels"]).contains(&msg["sender_chat"]["id"])
    {
        hit("channel", "Сообщение от имени канала");
    }
    if msg["message_thread_id"].is_number()
        && items(&config["topicIds"]).contains(&msg["message_thread_id"])
    {
        hit("topics", "Публикации в этой теме запрещены");
    }
    if config["discussionOnly"] == true && input["isDiscussion"] != true {
        hit(
            "discussionOnly",
            "Разрешены только комментарии к публикациям канала",
        );
    }
    let external = forwarding::quote_source(msg).is_some();
    if external {
        hit("quote", filter_reason("quote"));
    }
    if active("quote") {
        let local = !external
            && config["quoteLocal"] != false
            && (msg["external_reply"].is_object() || msg["quote"].is_object());
        let formatted = config["quoteFormatting"] != false
            && items(entities).iter().any(|e| {
                matches!(
                    e["type"].as_str(),
                    Some("blockquote" | "expandable_blockquote")
                )
            });
        // The sender's own block formatting remains subject to the general
        // rule even when the external reply is from an allowed source.
        if local || formatted {
            hit(
                "quoteLocal",
                if local {
                    "Цитата внутри группы"
                } else {
                    "Текст оформлен как цитата"
                },
            );
        }
    }
    if input["duplicate"] == true {
        hit("repeated", filter_reason("repeated"));
    }
    if active("porn")
        && (input["nsfw"] == true
            || adult_label(&clean)
            || media().any(|m| {
                ["document", "video", "animation", "audio"]
                    .iter()
                    .filter_map(|ty| m[*ty]["file_name"].as_str())
                    .any(|file| adult_label(&visible(file)))
            }))
    {
        hit("porn", filter_reason("porn"));
    }
    if input["edited"] != true
        && input["floodCount"].as_u64().unwrap_or(0)
            >= config["floodLimit"].as_u64().unwrap_or(5).max(1)
    {
        hit("flood", filter_reason("flood"));
    }
    if active("night")
        && crate::night::Window::new(config).active(input["now"].as_i64().unwrap_or(0))
        && (config["night"] != "media" || night_media(msg))
    {
        hit("night", "Действует ночной режим");
    }
    if forwarding::is_forwarded(msg) {
        hit("forward", filter_reason("forward"));
    }
    if !raw.is_empty() && (active("length") || config["lengthDelete"] == true) {
        let max = config["maxLength"].as_u64().unwrap_or(2000);
        if max != 0 && raw.chars().count() as u64 > max {
            hit("length", filter_reason("length"));
        } else if (clean.chars().count() as u64) < config["minLength"].as_u64().unwrap_or(0) {
            hit("length", "Сообщение слишком короткое");
        }
    }
    for (rule, list, reason) in [
        ("words", "bannedWords", filter_reason("words")),
        ("words2", "bannedWords2", filter_reason("words2")),
    ] {
        if !items(&config[list]).is_empty()
            && (active(rule) || filter_action(config, rule).1)
            && blocked_word(&clean, &config[list])
        {
            hit(rule, reason);
        }
    }
    if ["links", "telegram", "mentions", "block"]
        .iter()
        .any(|r| active(r))
        || config["linksDelete"] == true
        || config["telegramDelete"] == true
        || late_edit
    {
        let flags = crate::link_policy::scan(input, msg);
        if late_edit && (flags.external || flags.telegram_url) {
            hit("edited", "Поздняя правка сообщения со ссылкой");
        }
        if flags.telegram {
            hit("telegram", filter_reason("telegram"));
        }
        if flags.external || (config["linksAll"] == true && flags.telegram_url) {
            hit(
                "links",
                if flags.external {
                    filter_reason("links")
                } else {
                    "Ссылки в этой группе запрещены"
                },
            );
        }
        if flags.mentions > config["maxMentions"].as_u64().unwrap_or(3) {
            hit("mentions", filter_reason("mentions"));
        }
        if flags.foreign_bot {
            hit("block", filter_reason("block"));
        }
    }
}

/// Read old shared actions without migrating or rewriting unrelated settings.
/// An explicit per-item "off" is distinct from an absent override.
pub(crate) fn content_rule<'a>(cfg: &'a Value, rule: &str, kind: &str) -> (&'a str, bool) {
    let (overrides, legacy) = if rule == "alphabet" {
        (&cfg["alphabetRules"], items(&cfg["alphabets"]))
    } else {
        (&cfg["mediaRules"], items(&cfg["mediaTypes"]))
    };
    let selected = &overrides[kind];
    if let Some(action) = selected["action"].as_str() {
        return (action, selected["delete"] == true);
    }
    let included = legacy.iter().any(|key| {
        key == kind
            || match kind {
                "animated_sticker" => key == "sticker",
                "live_photo" => key == "photo",
                _ => false,
            }
    });
    if !included {
        return ("off", false);
    }
    let action = cfg[rule].as_str().unwrap_or("off");
    match action {
        "off" => ("off", false),
        "delete" => ("off", true),
        other => (other, cfg["keepMessages"] != true),
    }
}

// Telegram doesn't flag animations rendered by the client for a lone emoji.
// Recognize single emoji sequences and avoid matching ordinary sentences.
fn emoji_only(text: &str) -> bool {
    let mut needs_symbol = true;
    for c in text.trim().chars() {
        if needs_symbol {
            if !matches!(c as u32, 0x1f300..=0x1faff | 0x2600..=0x27bf | 0x231a..=0x231b | 0x23e9..=0x23f3)
            {
                return false;
            }
            needs_symbol = false;
        } else if c == '\u{200d}' {
            needs_symbol = true;
        } else if !matches!(c as u32, 0xfe0f | 0x1f3fb..=0x1f3ff) {
            return false;
        }
    }
    !needs_symbol
}

fn all_caps(text: &str) -> bool {
    let mut upper = 0;
    for c in text.chars() {
        if c.is_lowercase() {
            return false;
        }
        if c.is_uppercase() {
            upper += 1;
        }
    }
    upper >= 5
}

fn media_kinds(msg: &Value, mut emit: impl FnMut(&'static str)) {
    let has = |key: &str| !msg[key].is_null();
    for field in [
        "story",
        "widget",
        "via_bot",
        "contact",
        "rich_message",
        "video",
        "live_photo",
        "animation",
        "voice",
        "audio",
        "video_note",
        "dice",
        "poll",
        "checklist",
        "game",
    ] {
        if has(field) {
            emit(field);
        }
    }
    if has("guest_bot_caller_user") || has("guest_bot_caller_chat") {
        emit("guest_bot");
    }
    if [
        "giveaway",
        "giveaway_created",
        "giveaway_completed",
        "giveaway_winners",
    ]
    .iter()
    .any(|field| has(field))
    {
        emit("giveaway");
    }
    if [
        "invoice",
        "successful_payment",
        "refunded_payment",
        "paid_media",
    ]
    .iter()
    .any(|field| has(field))
    {
        emit("payment");
    }
    if has("location") || has("venue") {
        emit("location");
    }
    if has("venue") {
        emit("venue");
    }
    if has("media_group_id") {
        emit("album");
    }
    // Bot API mirrors a GIF into document and a Live Photo into photo for
    // compatibility. Each still has its own setting in the new media panel.
    if has("document") && !has("animation") {
        emit("document");
    }
    if has("photo") && !has("live_photo") {
        emit("photo");
    }
    if has("sticker") {
        let s = &msg["sticker"];
        emit(if s["type"] == "custom_emoji" {
            "custom_emoji"
        } else if s["is_animated"] == true || s["is_video"] == true {
            "animated_sticker"
        } else {
            "sticker"
        });
    }
    let mut custom = false;
    for entity in items(&msg["entities"])
        .iter()
        .chain(items(&msg["caption_entities"]))
    {
        match entity["type"].as_str() {
            Some("custom_emoji") => custom = true,
            Some("spoiler") => emit("spoiler"),
            _ => {}
        }
    }
    if custom {
        emit("custom_emoji");
    }
    if msg["has_media_spoiler"] == true {
        emit("media_spoiler");
    }
    if let Some(text) = msg["text"].as_str().or_else(|| msg["caption"].as_str()) {
        if all_caps(text) {
            emit("caps");
        }
        if !custom && emoji_only(text) {
            emit("emoji");
        }
    }
}

#[derive(Default)]
struct Decision<'a> {
    weight: u8,
    kind: &'static str,
    rule: &'static str,
    action: &'a str,
    reason: &'static str,
    delete: bool,
}

impl<'a> Decision<'a> {
    fn add(&mut self, rule: &'static str, action: &'a str, reason: &'static str, delete: bool) {
        let action = if action == "off" && delete {
            "delete"
        } else {
            action
        };
        let weight = match action {
            "ban" => 6,
            "kick" => 5,
            "mute" => 4,
            "warn" => 3,
            "hint" => 2,
            "delete" => 1,
            _ => return,
        };
        // All matching rules may request deletion. Only the strongest rule
        // chooses the participant sanction and the reason shown to the group.
        self.delete |= delete || action == "delete";
        if weight > self.weight {
            self.weight = weight;
            self.kind = "";
            self.rule = rule;
            self.action = action;
            self.reason = reason;
        }
    }

    fn name_rules(&mut self, user: &Value, cfg: &'a Value) {
        if !active(cfg, "nameFilter") && !cfg["nameRules"].is_object() {
            return;
        }
        let name = format!(
            "{} {}",
            user["first_name"].as_str().unwrap_or_default(),
            user["last_name"].as_str().unwrap_or_default()
        );
        for kind in scripts(&name) {
            let action = name_action(cfg, kind);
            let before = self.weight;
            self.add(
                "nameFilter",
                action,
                filter_reason("nameFilter"),
                profile_delete(cfg, action),
            );
            if self.weight > before {
                self.kind = kind;
            }
        }
    }

    fn content(&mut self, msg: &Value, cfg: &'a Value) {
        if active(cfg, "media") || cfg["mediaRules"].is_object() {
            media_kinds(msg, |kind| {
                let (action, delete) = content_rule(cfg, "media", kind);
                let previous = self.weight;
                self.add("media", action, filter_reason("media"), delete);
                if self.weight > previous {
                    self.kind = kind;
                }
            });
        }
        if active(cfg, "alphabet") || cfg["alphabetRules"].is_object() {
            let text = msg["text"]
                .as_str()
                .or_else(|| msg["caption"].as_str())
                .unwrap_or_default();
            for name in scripts(text) {
                let (action, delete) = content_rule(cfg, "alphabet", name);
                let previous = self.weight;
                self.add("alphabet", action, filter_reason("alphabet"), delete);
                if self.weight > previous {
                    self.kind = name;
                }
            }
        }
    }
}

pub fn evaluate(input: &Value) -> Value {
    let config = &input["config"];
    let mut best = Decision::default();
    let msg = &input["message"];
    let mut hit = |rule: &'static str, reason: &'static str| {
        if rule == "entryInvites" {
            best.add(rule, "hint", reason, true);
            return;
        }
        if matches!(rule, "quote" | "forward") {
            let origin = if rule == "quote" {
                forwarding::quote_source(msg)
            } else {
                forwarding::origin(msg)
            };
            if let Some(source) = origin
                && !source.trusted(config, rule)
            {
                let (action, delete) = forwarding::policy(config, rule, source.kind);
                let before = best.weight;
                best.add(rule, action, reason, delete);
                if best.weight > before {
                    best.kind = source.kind;
                }
            }
            return;
        }
        let rule = if rule == "quoteLocal" { "quote" } else { rule };
        if matches!(
            rule,
            "length" | "words" | "words2" | "channel" | "links" | "telegram"
        ) {
            let (action, delete) = filter_action(config, rule);
            best.add(rule, action, reason, delete);
            return;
        }
        let action = match rule {
            "flood" if input["floodQuiet"] == true && config["floodOnce"] == true => {
                if config["floodDelete"] != false {
                    "delete"
                } else {
                    "off"
                }
            }
            "flood" => config[rule].as_str().unwrap_or("delete"),
            "night" if config["night"] == "media" => "delete",
            "topics" | "discussionOnly" | "blockedMedia" | "edited" => "delete",
            _ => config[rule].as_str().unwrap_or("off"),
        };
        let delete = action != "off"
            && if crate::settings::PROFILE_KEYS.contains(&rule) {
                profile_delete(config, action)
            } else if rule == "flood" {
                config["floodDelete"] != false
            } else {
                config["keepMessages"] != true
            };
        best.add(rule, action, reason, delete);
    };
    let join = input["join"] == true;
    let check_profile = (!join || config["checkJoin"] != false)
        && msg["from"].is_object()
        && msg["sender_chat"].is_null();
    if check_profile {
        profile_checks(input, &mut hit);
    }
    if !join {
        let visible = crate::article::projected(msg);
        message_checks(input, &visible, &mut hit);
        best.content(&visible, config);
        for attachment in items(&visible["article_media"]) {
            best.content(attachment, config);
        }
    }
    if check_profile {
        best.name_rules(&msg["from"], config);
    }
    let Decision {
        rule,
        action,
        reason,
        delete,
        ..
    } = best;
    if rule.is_empty() {
        return Value::Null;
    }
    let mut hit = json!({"rule":rule,"action":action,"reason":reason,"delete":delete});
    crate::settings::penalties::apply(config, &mut hit, best.kind);
    hit
}

#[cfg(test)]
mod tests {
    use super::*;
    fn decision(message: Value, config: Value) -> Value {
        evaluate(&json!({"message":message, "config":config, "username":"GuardBot"}))
    }

    #[test]
    fn only_flood_on_fifth_message_is_enabled_by_default() {
        let mut input = json!({"message":{"text":"t.me/forbidden","from":{}}, "config":{},
            "now":0,"isNew":true,"duplicate":true,"nsfw":true,"floodCount":4});
        assert!(evaluate(&input).is_null());
        input["floodCount"] = json!(5);
        assert_eq!(evaluate(&input)["rule"], "flood");
        assert_eq!(evaluate(&input)["action"], "delete");
        input["config"] = json!({"floodDelete":false,"keepMessages":true});
        assert_eq!(evaluate(&input)["delete"], true);
        input["config"]["flood"] = json!("off");
        assert!(evaluate(&input).is_null());
    }

    #[test]
    fn captions_and_hidden_links_use_real_destinations() {
        let cfg =
            json!({"links":"warn", "telegram":"mute","allowedLinks":["example.com","t.me/safe"]});
        for link in [
            "https://EXAMPLE.COM:443/news",
            "https://a.example.com",
            "https://t.me/safe/2",
            "https://t.me/SAFE?start=2",
            "tg://resolve?domain=safe",
        ] {
            let msg =
                json!({"caption":"👍 сайт","caption_entities":[{"type":"text_link","url":link}]});
            assert_eq!(decision(msg, cfg.clone()), Value::Null, "{link}");
        }
        for link in [
            "https://badexample.com",
            "https://example.com@evil.com",
            "https://example.com.evil.com",
        ] {
            let msg =
                json!({"caption":"👍 сайт","caption_entities":[{"type":"text_link","url":link}]});
            assert_eq!(decision(msg, cfg.clone())["rule"], "links", "{link}");
        }
        for link in [
            "t.me/unsafe",
            "https://t.me/safe_extra",
            "https://t.me/safe/../other",
            "https://other.t.me/safe",
            "tg://resolve?domain=unsafe",
            "telegram.me/test",
        ] {
            assert_eq!(
                decision(json!({"text":link}), cfg.clone())["rule"],
                "telegram",
                "{link}"
            );
        }
        let msg = json!({"text":"👍t.me/test", "entities":[{"type":"url","offset":2,"length":9}]});
        assert!(decision(json!({"text":"Т.е. ничего?"}), cfg.clone()).is_null());
        assert_eq!(decision(msg, cfg)["rule"], "telegram");
    }

    #[test]
    fn mentions_and_commands() {
        let config = json!({"mentions":"warn","maxMentions":1,"block":"delete"});
        assert_eq!(
            decision(json!({"text":"/ping@GUARDBOT @someone"}), config.clone()),
            Value::Null
        );
        assert_eq!(
            decision(json!({"text":"/ping@OtherBot"}), config.clone())["rule"],
            "block"
        );
        assert_eq!(
            decision(json!({"text":".бан@OtherBot"}), config.clone())["rule"],
            "block"
        );
        assert!(decision(json!({"text":".mute@GuardBot"}), config.clone()).is_null());
        assert_eq!(
            decision(json!({"text":"@first @second"}), config.clone())["rule"],
            "mentions"
        );
        let text =
            json!({"text":"@first Alice","entities":[{"type":"mention"},{"type":"text_mention"}]});
        assert_eq!(decision(text, config)["rule"], "mentions");
    }

    #[test]
    fn flood_edits_repeats_and_priority() {
        let mut data = json!({"config":{"flood":"mute", "repeated":"delete", "duration":300,
                    "keepMessages":true, "words":"ban", "bannedWords":["казино"]}, "message":{"text":"привет"}, "floodCount":4});
        assert!(evaluate(&data).is_null());
        data["floodCount"] = json!(5);
        assert_eq!(evaluate(&data)["action"], "mute");
        assert_eq!(evaluate(&data)["seconds"], 300);
        assert_eq!(evaluate(&data)["delete"], true);
        data["config"]["floodDelete"] = json!(false);
        assert_eq!(evaluate(&data)["delete"], false);
        data["edited"] = json!(true);
        assert!(evaluate(&data).is_null());
        data["duplicate"] = json!(true);
        assert_eq!(evaluate(&data)["rule"], "repeated");
        assert_eq!(evaluate(&data)["delete"], true);
        data["message"]["text"] = json!("КаЗИ\u{200b}нО");
        assert_eq!(evaluate(&data)["rule"], "words");
        assert_eq!(evaluate(&data)["delete"], true);
        data["duplicate"] = json!(false);
        assert_eq!(evaluate(&data)["delete"], false);
    }

    #[test]
    fn deletion_survives_stronger_sanctions_in_either_order() {
        let msg = json!({"forward_origin":{}, "text":"https://example.org"});
        for (forward, links, winning_rule) in
            [("warn", "delete", "forward"), ("delete", "warn", "links")]
        {
            let cfg = json!({"forward":forward,"links":links,"keepMessages":true});
            let result = decision(msg.clone(), cfg);
            assert_eq!(result["rule"], winning_rule);
            assert_eq!(result["action"], "warn");
            assert_eq!(result["delete"], true);
        }
        let keep = decision(
            msg,
            json!({"forward":"warn","links":"mute","keepMessages":true}),
        );
        assert_eq!(keep["action"], "mute");
        assert_eq!(keep["delete"], false);
    }

    #[test]
    fn mandatory_deletion_and_independent_flood_toggle_survive_other_matches() {
        let mut input = json!({
            "message":{"message_thread_id":9,"text":"https://example.org"},
            "config":{"topicIds":[9],"links":"ban","keepMessages":true,
                      "flood":"warn","floodDelete":false},
            "floodCount":5
        });
        for (topic, remove, expected) in [(9, false, true), (10, false, false), (10, true, true)] {
            input["message"]["message_thread_id"] = topic.into();
            input["config"]["floodDelete"] = remove.into();
            let result = evaluate(&input);
            assert_eq!(result["action"], "ban");
            assert_eq!(result["rule"], "links");
            assert_eq!(result["delete"], expected);
        }
        input["config"]["flood"] = "off".into();
        assert_eq!(evaluate(&input)["delete"], false);
    }

    #[test]
    fn night_is_local_and_end_exclusive() {
        let mut v = json!({"message":{},"config":{"night":"delete"}});
        for (now, active) in [
            (0, true),
            (3 * 3600 + 3599, true),
            (4 * 3600, false),
            (19 * 3600, false),
            (20 * 3600, true),
        ] {
            v["now"] = json!(now);
            assert_eq!(!evaluate(&v).is_null(), active, "{now}");
        }
        v["config"] = json!({"night":"warn","nightStart":"08:15","nightEnd":"09:00","timezone":-5});
        v["now"] = json!(13 * 3600 + 15 * 60);
        assert_eq!(evaluate(&v)["rule"], "night");
        v["now"] = json!(14 * 3600);
        assert!(evaluate(&v).is_null());
    }

    #[test]
    fn alphabet_length_and_media() {
        for (c, a) in [
            ("Я", "cyrillic"),
            ("好", "chinese"),
            ("é", "latin"),
            ("م", "arabic"),
            ("ש", "hebrew"),
            ("भ", "devanagari"),
        ] {
            assert_eq!(
                decision(
                    json!({"caption":c}),
                    json!({"alphabet":"warn","alphabets":[a]})
                )["rule"],
                "alphabet"
            );
        }
        let config = json!({"length":"delete","maxLength":2,"media":"mute","mediaTypes":["document","voice"]});
        assert!(decision(json!({"text":"😀я"}), config.clone()).is_null());
        assert_eq!(
            decision(json!({"caption":"😀яя"}), config.clone())["rule"],
            "length"
        );
        assert!(decision(json!({"animation":{},"document":{}}), config.clone()).is_null());
        assert_eq!(decision(json!({"voice":{}}), config)["rule"], "media");
    }

    #[test]
    fn checks_and_channels() {
        let mut input = json!({"config":{"channel":"warn","checks":"kick","forward":"delete","porn":"ban"},
            "message":{"from":{},"sender_chat":{"type":"channel"},"forward_origin":{}}});
        assert_eq!(evaluate(&input)["rule"], "channel");
        input["message"]["is_automatic_forward"] = json!(true);
        assert_eq!(evaluate(&input)["rule"], "forward");
        input["message"]
            .as_object_mut()
            .unwrap()
            .remove("sender_chat");
        assert_eq!(evaluate(&input)["rule"], "checks");
        input["nsfw"] = json!(true);
        assert_eq!(evaluate(&input)["rule"], "porn");
    }

    #[test]
    fn second_list_profile_check_is_opt_in_and_respects_its_own_sanction() {
        let mut input = json!({"config":{"bannedWords":["слово"],"bannedWords2":["@casino","покупка фото"],"words2":"mute","words2Delete":false,
          "penalties":{"words2":{"mute":120,"reason":"Проверьте имя"}}},"join":true,
          "message":{"from":{"first_name":"Имя","username":"Casino01"},"text":"привет"}});
        assert!(evaluate(&input).is_null());
        input["config"]["words2Profile"] = json!(true);
        let hit = evaluate(&input);
        assert_eq!(hit["rule"], "words2");
        assert_eq!(hit["action"], "mute");
        assert_eq!(hit["seconds"], 120);
        assert_eq!(hit["delete"], false);
        assert_eq!(hit["reason"], "Проверьте имя");
        input["message"]["from"] = json!({"first_name":"Поку\u{200b}пка","last_name":"ФОТО"});
        assert_eq!(evaluate(&input)["rule"], "words2");
        input["config"]["checkJoin"] = json!(false);
        assert!(evaluate(&input).is_null());
        input["join"] = json!(false);
        input["config"]["words2"] = json!("off");
        assert!(evaluate(&input).is_null());
        input["config"]["words2Delete"] = json!(true);
        assert_eq!(evaluate(&input)["action"], "delete");
        input["message"]["sender_chat"] = json!({"id":-1111});
        assert!(evaluate(&input).is_null());
        input["message"] = json!({"from":{"first_name":"слово","username":"clean"}});
        assert!(evaluate(&input).is_null());
    }

    #[test]
    fn joins_are_separate_from_message_moderation() {
        let mut input = json!({"config":{"checks":"warn","night":"ban","words":"ban","bannedWords":["spam"]},
            "message":{"text":"spam","from":{"first_name":"A"}},"join":true,"floodCount":500});
        assert_eq!(evaluate(&input)["rule"], "checks");
        input["config"]["checkJoin"] = json!(false);
        assert!(evaluate(&input).is_null());
        input["join"] = json!(false);
        input["message"]["text"] = json!("обычное сообщение");
        input["now"] = json!(36000);
        assert_eq!(evaluate(&input)["rule"], "checks");
        input["message"]["from"]["username"] = json!("User");
        assert_eq!(evaluate(&input)["rule"], "flood");
    }

    #[test]
    fn profile_criteria_are_independent_and_require_known_results() {
        let mut input = json!({"message":{"from":{"first_name":"Иван","username":"u"}},
            "config":{"avatar":"warn","subscription":"kick","checkInvite":"mute"}});
        assert!(evaluate(&input).is_null());
        input["hasAvatar"] = json!(false);
        assert_eq!(evaluate(&input)["rule"], "avatar");
        input["invited"] = json!(0);
        assert_eq!(evaluate(&input)["rule"], "checkInvite");
        input["invited"] = json!(1);
        assert_eq!(evaluate(&input)["rule"], "avatar");
        input["config"]["inviteCount"] = json!(2);
        assert_eq!(evaluate(&input)["rule"], "checkInvite");
        input["subscribed"] = json!(false);
        assert_eq!(evaluate(&input)["rule"], "subscription");
        input["config"] = json!({"surname":"kick"});
        assert_eq!(evaluate(&input)["rule"], "surname");
        input["message"]["from"]["last_name"] = json!("ИсПыТАНИЕ");
        assert!(evaluate(&input).is_null());
        input["config"] = json!({"nameFilter":"warn","nameAlphabets":["cyrillic"]});
        assert_eq!(evaluate(&input)["rule"], "nameFilter");
        input["config"] = json!({"spamName":"ban","bannedWords":["испытание"]});
        assert_eq!(evaluate(&input)["rule"], "spamName");
    }

    #[test]
    fn quote_topics_and_discussion() {
        for msg in [
            json!({"external_reply":{}}),
            json!({"quote":{"text":"..."}}),
            json!({"text":"...","entities":[{"type":"blockquote"}]}),
            json!({"caption":"...","caption_entities":[{"type":"expandable_blockquote"}]}),
        ] {
            assert_eq!(decision(msg, json!({"quote":"delete"}))["rule"], "quote");
        }
        let mut input = json!({"message":{"message_thread_id":12},"config":{"topicIds":[12,15]}});
        assert_eq!(evaluate(&input)["rule"], "topics");
        input["message"]["message_thread_id"] = json!(14);
        assert!(evaluate(&input).is_null());
        input["config"]["discussionOnly"] = json!(true);
        assert_eq!(evaluate(&input)["rule"], "discussionOnly");
        input["isDiscussion"] = json!(true);
        assert!(evaluate(&input).is_null());
    }

    #[test]
    fn local_adult_filter_checks_labels_without_downloading_media() {
        let cfg = json!({"porn":"delete"});
        for msg in [
            json!({"text":"🔞"}),
            json!({"caption":"18+"}),
            json!({"document":{"file_name":"video_XXX_2026.mp4"}}),
            json!({"video":{"file_name":"ПОРНО.mp4"}}),
        ] {
            assert_eq!(decision(msg, cfg.clone())["rule"], "porn");
        }
        assert!(decision(json!({"text":"Секстант в Essex","photo":[{}]}), cfg).is_null());
    }
}
