//! Configuration schema, validation and Telegram inline keyboards.
//! The caller authenticates the administrator before reading or editing a group.
#[path = "checks_panel.rs"]
mod checks_panel;
pub use checks_panel::PROFILE_KEYS;
#[path = "content_panels.rs"]
mod content_panels;
pub use content_panels::word_prompt;
#[path = "extra_panels.rs"]
mod extra_panels;
#[path = "forwarding.rs"]
pub(crate) mod forwarding;
pub use forwarding::{channel_source, is_forwarded, source_chat};
#[path = "link_panels.rs"]
mod link_panels;
#[path = "night_panel.rs"]
mod night_panel;
#[path = "penalties.rs"]
pub(crate) mod penalties;
pub use penalties::penalty_example;
#[path = "report_panels.rs"]
mod report_panels;
#[path = "screens.rs"]
mod screens;
#[path = "text_panels.rs"]
mod text_panels;
use regex::Regex;
use screens::{Lang, Rows, button, escape, screen};
pub use screens::{help, home};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

type Item = (&'static str, &'static str, &'static str);
const MAIN: &[&[Item]] = &[
    &[
        ("rules", "📜 Правила", "📜 Rules"),
        ("spam", "📨 Антиспам", "📨 Anti-spam"),
    ],
    &[
        ("welcome", "💬 Приветствие", "💬 Welcome"),
        ("flood", "🗣 Антифлуд", "🗣 Anti-flood"),
    ],
    &[
        ("goodbye", "👋🏻 Прощание", "👋🏻 Goodbye"),
        ("alphabet", "🔤 Алфавиты", "🔤 Alphabets"),
    ],
    &[
        ("captcha", "🧠 Капча", "🧠 Captcha"),
        ("checks", "🔎 Профиль", "🔎 Profile checks"),
    ],
    &[
        ("admin", "🚩 Жалобы", "🚩 Reports"),
        ("block", "🔐 Блокировки", "🔐 Blocks"),
    ],
    &[
        ("media", "📎 Медиафайлы", "📎 Media"),
        ("porn", "🔞 Контент 18+", "🔞 Adult content"),
    ],
    &[
        ("warnings", "❗️ Предупреждения", "❗️ Warnings"),
        ("night", "🌒 Ночной режим", "🌒 Night mode"),
    ],
    &[
        ("mentions", "🛎 Упоминания", "🛎 Mentions"),
        ("link", "🔗 Ссылка группы", "🔗 Group link"),
    ],
    &[("guard", "🛡 Бот-страж", "🛡 Guard bot")],
    &[("approval", "📬 Заявки на вход", "📬 Join requests")],
    &[("delete", "🗑 Удаление сообщений", "🗑 Delete messages")],
];
const MORE: &[&[Item]] = &[
    &[("topics", "🗂 Темы", "🗂 Topics")],
    &[("words", "🔤 Запрещённые слова", "🔤 Banned words")],
    &[("repeat", "🗓 Публикации по расписанию", "🗓 Scheduled posts")],
    &[("users", "👥 Участники и роли", "👥 Members and roles")],
    &[(
        "hidden",
        "🎭 Сообщения от имени каналов",
        "🎭 Posting as a channel",
    )],
    &[(
        "discussion",
        "💬 Обсуждение публикаций",
        "💬 Channel discussions",
    )],
    &[(
        "custom",
        "💬 Команды и автоответы",
        "💬 Commands and replies",
    )],
    &[(
        "magic",
        "🎨 Стикеры и GIF как команды",
        "🎨 Sticker and GIF commands",
    )],
    &[("length", "📏 Длина сообщения", "📏 Message length")],
    &[("channels", "📢 Каналы", "📢 Channels")],
    &[
        ("permissions", "🗝 Права доступа", "🗝 Permissions"),
        ("log", "🔍 Канал событий", "🔍 Log channel"),
    ],
];
const ACTIONS: &[Item] = &[
    ("off", "❌ Выключено", "❌ Off"),
    ("delete", "🗑 Удалить", "🗑 Delete"),
    ("warn", "❗️ Варн", "❗️ Warn"),
    ("mute", "🔇 Мут", "🔇 Mute"),
    ("kick", "👢 Кик", "👢 Kick"),
    ("ban", "🚫 Бан", "🚫 Ban"),
];
const WARNING_ACTIONS: &[Item] = &[ACTIONS[0], ACTIONS[3], ACTIONS[4], ACTIONS[5]];
const SANCTIONS: &[Item] = &[ACTIONS[3], ACTIONS[4], ACTIONS[5]];
const APPROVAL: &[Item] = &[
    ("off", "❌ Не обрабатывать", "❌ Ignore"),
    ("auto", "✅ Принимать", "✅ Approve"),
    ("captcha", "🧠 Капча", "🧠 Captcha"),
    ("manual", "👤 Вручную", "👤 Manual"),
    ("decline", "⛔ Отклонять", "⛔ Decline"),
];
const SCRIPTS: &[Item] = &[
    ("arabic", "Арабский", "Arabic"),
    ("cyrillic", "Кириллица", "Cyrillic"),
    ("latin", "Латиница", "Latin"),
    ("chinese", "Китайский", "Chinese"),
    ("hebrew", "Иврит", "Hebrew"),
    ("devanagari", "Деванагари", "Devanagari"),
];
const MEDIA: &[Item] = &[
    ("photo", "Фото", "Photos"),
    ("video", "Видео", "Videos"),
    ("animation", "GIF", "GIFs"),
    ("sticker", "Стикеры", "Stickers"),
    ("video_note", "Кружки", "Video notes"),
    ("voice", "Голосовые", "Voice"),
    ("audio", "Музыка", "Audio"),
    ("document", "Файлы", "Files"),
    ("poll", "Опросы", "Polls"),
    ("dice", "Кости", "Dice"),
    ("contact", "Контакты", "Contacts"),
    ("location", "Геопозиция", "Locations"),
    ("venue", "Места", "Venues"),
    ("game", "Игры", "Games"),
];
pub type ServiceEvent = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);
pub const SERVICE_EVENTS: &[ServiceEvent] = &[
    (
        "deleteJoins",
        "👋 Вступления",
        "👋 Joins",
        &["new_chat_members"],
    ),
    (
        "deleteLeaves",
        "🚪 Выходы",
        "🚪 Departures",
        &["left_chat_member"],
    ),
    (
        "deletePhotoEvents",
        "🖼 Фото группы",
        "🖼 Group photo",
        &["new_chat_photo", "delete_chat_photo"],
    ),
    (
        "deleteTitleEvents",
        "✏️ Название",
        "✏️ Group name",
        &["new_chat_title"],
    ),
    (
        "deletePins",
        "📌 Закрепления",
        "📌 Pins",
        &["pinned_message"],
    ),
    (
        "deleteTopicEvents",
        "💬 Темы",
        "💬 Topics",
        &[
            "forum_topic_edited",
            "forum_topic_closed",
            "forum_topic_reopened",
            "general_forum_topic_hidden",
            "general_forum_topic_unhidden",
        ],
    ),
    (
        "deleteBoostEvents",
        "⚡ Бусты",
        "⚡ Boosts",
        &["boost_added"],
    ),
    (
        "deleteVoiceEvents",
        "🎙 Видеочаты",
        "🎙 Video chats",
        &[
            "video_chat_started",
            "video_chat_ended",
            "video_chat_scheduled",
            "video_chat_participants_invited",
        ],
    ),
    (
        "deleteTaskEvents",
        "☑️ Списки задач",
        "☑️ Checklists",
        &["checklist_tasks_added", "checklist_tasks_done"],
    ),
    (
        "deleteCommunityEvents",
        "👥 Сообщества",
        "👥 Communities",
        &[
            "community_chat_added",
            "community_chat_joined",
            "community_chat_removed",
        ],
    ),
    (
        "deleteTimerEvents",
        "⏳ Автоудаление",
        "⏳ Auto-delete",
        &["message_auto_delete_timer_changed"],
    ),
];

pub fn service_field(key: &str) -> Option<&'static str> {
    let name = key.strip_suffix("NoticeAfter")?;
    SERVICE_EVENTS.iter().find(|r| r.0 == name).map(|r| r.0)
}

pub const REPLY_TIMERS: &[&str] = &[
    "welcomeNoticeAfter",
    "goodbyeNoticeAfter",
    "rulesNoticeAfter",
    "customNoticeAfter",
    "autoNoticeAfter",
    "manualNoticeAfter",
];

pub fn suggested_timer(key: &str) -> Option<i64> {
    match key {
        "welcomeNoticeAfter" | "goodbyeNoticeAfter" | "rulesNoticeAfter" => Some(600),
        "customNoticeAfter" | "autoNoticeAfter" => Some(120),
        "manualNoticeAfter" => Some(300),
        _ => None,
    }
}

pub const TIMER_KINDS: &[(&str, &str, &str)] = &[
    ("text", "Текст", "Text"),
    ("photo", "Фото", "Photos"),
    ("video", "Видео", "Videos"),
    ("video_note", "Кружки", "Video notes"),
    ("animation", "GIF", "GIFs"),
    ("sticker", "Стикеры", "Stickers"),
    ("voice", "Голосовые", "Voice notes"),
    ("audio", "Музыка", "Audio"),
    ("document", "Файлы", "Files"),
    ("poll", "Опросы", "Polls"),
    ("dice", "Игры", "Games"),
    ("other", "Остальные", "Other"),
];
const LANGUAGES: &[Item] = &[
    ("ru", "🇷🇺 Русский", "🇷🇺 Русский"),
    ("en", "🇬🇧 English", "🇬🇧 English"),
];

#[derive(Clone, Copy)]
enum Kind {
    Toggle(bool),
    Choice(&'static [Item], &'static str),
    Multi(&'static [Item]),
    Number { initial: i64, min: i64, max: i64 },
    Time(&'static str),
    Text,
    Link,
    Chat,
    Ids,
    Domains,
    Words,
    Commands,
    Custom,
    Magic,
}
use Kind::*;

#[derive(Clone, Copy)]
struct Field {
    page: &'static str,
    key: &'static str,
    ru: &'static str,
    en: &'static str,
    kind: Kind,
}

const fn field(
    page: &'static str,
    key: &'static str,
    ru: &'static str,
    en: &'static str,
    kind: Kind,
) -> Field {
    Field {
        page,
        key,
        ru,
        en,
        kind,
    }
}
const fn number(initial: i64, min: i64, max: i64) -> Kind {
    Number { initial, min, max }
}
const PENALTY: Kind = Choice(ACTIONS, "off");
const ACCESS: &[Item] = &[
    ("off", "Никто", "Nobody"),
    ("admin", "Администраторы и модераторы", "Staff"),
    ("all", "Все", "Everyone"),
    ("private", "В личку", "Private"),
];
const REPORT_TO: &[Item] = &[
    ("off", "Никто", "Nobody"),
    ("owner", "Владелец", "Owner"),
    ("staff", "Чат модераторов", "Staff chat"),
];
const DISCUSSION: &[Item] = &[
    ("off", "Выкл", "Off"),
    ("unpin", "Открепить", "Unpin"),
    ("delete", "Удалить", "Delete"),
];
const NIGHT: &[Item] = &[
    ("off", "Выкл", "Off"),
    ("media", "Удалять медиа", "Delete media"),
    ("delete", "Полная тишина", "Silence"),
    ACTIONS[2],
    ACTIONS[3],
    ACTIONS[4],
    ACTIONS[5],
];
const FIELDS: &[Field] = &[
    field(
        "welcome",
        "welcomeOnce",
        "Приветствовать один раз",
        "Welcome once",
        Toggle(false),
    ),
    field(
        "welcome",
        "welcomeClean",
        "Удалять предыдущее приветствие",
        "Remove previous welcome",
        Toggle(false),
    ),
    field(
        "goodbye",
        "goodbyePrivate",
        "Отправлять в личку",
        "Send privately",
        Toggle(false),
    ),
    field(
        "goodbye",
        "goodbyeClean",
        "Удалять предыдущее прощание",
        "Remove previous goodbye",
        Toggle(false),
    ),
    field(
        "admin",
        "reportTo",
        "Получатель",
        "Recipient",
        Choice(REPORT_TO, "owner"),
    ),
    field(
        "admin",
        "notifyOwner",
        "Позвать владельца",
        "Mention owner",
        Toggle(false),
    ),
    field(
        "admin",
        "notifyAdmins",
        "Позвать администраторов",
        "Mention admins",
        Toggle(false),
    ),
    field(
        "admin_more",
        "reportReply",
        "Только в ответ",
        "Replies only",
        Toggle(false),
    ),
    field(
        "admin_more",
        "reportReason",
        "Причина обязательна",
        "Require a reason",
        Toggle(false),
    ),
    field(
        "admin_more",
        "reportClean",
        "Удалять после обработки",
        "Remove after review",
        Toggle(false),
    ),
    field(
        "length",
        "minLength",
        "Минимальная длина",
        "Minimum length",
        number(0, 0, 4096),
    ),
    field(
        "length",
        "lengthDelete",
        "Удалять сообщения",
        "Remove messages",
        Toggle(false),
    ),
    field(
        "words",
        "wordsDelete",
        "Удалять сообщения",
        "Remove messages",
        Toggle(true),
    ),
    field("words2", "words2", "Наказание", "Action", PENALTY),
    field(
        "words2",
        "words2Delete",
        "Удалять сообщения",
        "Remove messages",
        Toggle(true),
    ),
    field(
        "words2",
        "words2Profile",
        "Проверять имя и @username",
        "Check names and usernames",
        Toggle(false),
    ),
    field(
        "words2",
        "bannedWords2",
        "Второй список",
        "Second list",
        Words,
    ),
    field(
        "hidden",
        "channelDelete",
        "Удалять сообщения",
        "Remove messages",
        Toggle(false),
    ),
    field(
        "hidden",
        "exceptChannels",
        "Исключения",
        "Excluded channel IDs",
        Ids,
    ),
    field(
        "magic",
        "magicOn",
        "Волшебные стикеры",
        "Magic stickers",
        Toggle(true),
    ),
    field(
        "discussion",
        "discussionAction",
        "Публикации канала",
        "Channel posts",
        Choice(DISCUSSION, "off"),
    ),
    field(
        "comment",
        "commentOn",
        "Первый комментарий",
        "First comment",
        Toggle(false),
    ),
    field(
        "comment",
        "commentText",
        "Текст комментария",
        "Comment text",
        Text,
    ),
    field(
        "access",
        "requireChangeInfo",
        "Только с правом изменения профиля",
        "Require change info",
        Toggle(true),
    ),
    field(
        "anonymous",
        "anonBan",
        "Блокировка пользователей",
        "Ban members",
        Toggle(false),
    ),
    field(
        "anonymous",
        "anonPin",
        "Закрепление сообщений",
        "Pin messages",
        Toggle(false),
    ),
    field(
        "anonymous",
        "anonDelete",
        "Удаление сообщений",
        "Delete messages",
        Toggle(false),
    ),
    field(
        "anonymous",
        "anonPromote",
        "Назначение ролей бота",
        "Grant roles",
        Toggle(false),
    ),
    field(
        "command_access",
        "accessStaff",
        "/staff",
        "/staff",
        Choice(ACCESS, "all"),
    ),
    field(
        "command_access",
        "accessRules",
        "/rules",
        "/rules",
        Choice(ACCESS, "admin"),
    ),
    field(
        "command_access",
        "accessMe",
        "/me",
        "/me",
        Choice(ACCESS, "private"),
    ),
    field(
        "command_access",
        "accessTranslate",
        "/translate",
        "/translate",
        Choice(ACCESS, "all"),
    ),
    field(
        "command_access",
        "accessLink",
        "/link",
        "/link",
        Choice(ACCESS, "all"),
    ),
    field("lang", "lang", "Язык", "Language", Choice(LANGUAGES, "ru")),
    field("rules", "rules", "Текст правил", "Rules text", Text),
    field("spam", "links", "Внешние ссылки", "Web links", PENALTY),
    field(
        "spam",
        "telegram",
        "Ссылки Telegram",
        "Telegram links",
        PENALTY,
    ),
    field(
        "action_telegram",
        "telegramBots",
        "Ссылки на ботов",
        "Bot links",
        Toggle(false),
    ),
    field(
        "action_telegram",
        "telegramNames",
        "Проверять @имена каналов и групп",
        "Check public @names",
        Toggle(false),
    ),
    field(
        "action_telegram",
        "telegramDelete",
        "Удалять сообщения со ссылками Telegram",
        "Remove Telegram links",
        Toggle(false),
    ),
    field(
        "action_links",
        "linksAll",
        "Проверять все ссылки",
        "Check all links",
        Toggle(true),
    ),
    field(
        "action_links",
        "linksDelete",
        "Удалять сообщения со ссылками на сайты",
        "Remove web links",
        Toggle(false),
    ),
    field(
        "shared_telegram",
        "sharedTelegram",
        "Общий список каналов",
        "Shared channel list",
        Toggle(false),
    ),
    field("spam", "forward", "Пересылки", "Forwards", PENALTY),
    field("spam", "quote", "Цитаты", "Quotes", PENALTY),
    field(
        "action_quote",
        "quoteLocal",
        "Цитаты внутри группы",
        "Quotes within this group",
        Toggle(false),
    ),
    field(
        "action_quote",
        "quoteFormatting",
        "Оформление цитатой",
        "Block quote formatting",
        Toggle(false),
    ),
    field(
        "spam",
        "allowedLinks",
        "Разрешённые ссылки",
        "Allowed links",
        Domains,
    ),
    field(
        "welcome",
        "welcomeOn",
        "Приветствовать",
        "Welcome members",
        Toggle(false),
    ),
    field(
        "welcome",
        "welcome",
        "Текст приветствия",
        "Welcome text",
        Text,
    ),
    field(
        "flood",
        "floodLimit",
        "Сообщения",
        "Messages",
        number(5, 1, 100),
    ),
    field(
        "flood",
        "floodWindow",
        "Время, сек.",
        "Time, sec",
        number(3, 1, 300),
    ),
    field(
        "flood",
        "flood",
        "Наказание",
        "Action",
        Choice(ACTIONS, "delete"),
    ),
    field(
        "flood",
        "floodDelete",
        "Удалять сообщения",
        "Delete messages",
        Toggle(true),
    ),
    field(
        "flood",
        "floodAlbums",
        "Считать альбом за одно сообщение",
        "Count an album as one message",
        Toggle(true),
    ),
    field(
        "flood",
        "floodOnce",
        "Одно наказание за интервал",
        "One penalty per interval",
        Toggle(true),
    ),
    field(
        "goodbye",
        "goodbyeOn",
        "Прощаться",
        "Say goodbye",
        Toggle(false),
    ),
    field("goodbye", "goodbye", "Текст прощания", "Goodbye text", Text),
    field("alphabet", "alphabet", "Наказание", "Action", PENALTY),
    field(
        "alphabet",
        "alphabets",
        "Алфавиты",
        "Alphabets",
        Multi(SCRIPTS),
    ),
    field(
        "captcha",
        "captcha",
        "Капча при входе",
        "Challenge on join",
        Toggle(false),
    ),
    field(
        "captcha",
        "captchaTime",
        "Время на ответ, сек.",
        "Timeout, sec",
        number(180, 15, 1800),
    ),
    field(
        "captcha",
        "captchaAction",
        "При неудаче",
        "On failure",
        Choice(SANCTIONS, "mute"),
    ),
    field(
        "checks",
        "checkDelete",
        "Удалять сообщения нарушителей",
        "Remove messages that fail checks",
        Toggle(false),
    ),
    field(
        "checks",
        "checkJoin",
        "Проверять при входе",
        "Check on join",
        Toggle(true),
    ),
    field(
        "checks",
        "checks",
        "Нет @username",
        "Missing @username",
        Choice(checks_panel::ACTIONS, "off"),
    ),
    field(
        "checks",
        "reactionDelay",
        "Запрет реакций для новичков, сек.",
        "Reaction cooldown for newcomers, sec",
        number(0, 0, 31_536_000),
    ),
    field(
        "checks",
        "surname",
        "Нет фамилии",
        "No last name",
        Choice(checks_panel::ACTIONS, "off"),
    ),
    field(
        "checks",
        "avatar",
        "Нет фото профиля",
        "No profile picture",
        Choice(checks_panel::ACTIONS, "off"),
    ),
    field(
        "checks",
        "subscription",
        "Нет подписки",
        "Not subscribed",
        Choice(checks_panel::ACTIONS, "off"),
    ),
    field(
        "checks",
        "requiredChannel",
        "Канал для подписки",
        "Required channel",
        Chat,
    ),
    field(
        "checks",
        "nameFilter",
        "Алфавиты в имени",
        "Name scripts",
        Choice(checks_panel::ACTIONS, "off"),
    ),
    field(
        "checks",
        "nameAlphabets",
        "Алфавиты в имени",
        "Name scripts",
        Multi(SCRIPTS),
    ),
    field(
        "checks",
        "spamName",
        "Спам в имени",
        "Spam in name",
        Choice(checks_panel::ACTIONS, "off"),
    ),
    field(
        "checks",
        "checkInvite",
        "Не приглашены участники",
        "Too few invites",
        Choice(checks_panel::ACTIONS, "off"),
    ),
    field(
        "checks",
        "inviteCount",
        "Сколько пригласить",
        "Required invites",
        number(1, 1, 100),
    ),
    field(
        "admin",
        "reports",
        "Принимать жалобы",
        "Receive reports",
        Toggle(true),
    ),
    field("admin", "staffChat", "Чат модераторов", "Staff chat", Chat),
    field("block", "blacklist", "Чёрный список", "Blacklist", Ids),
    field(
        "block",
        "lockJoin",
        "Запретить вход",
        "Block new members",
        Toggle(false),
    ),
    field(
        "block",
        "lockLeave",
        "Бан вышедших",
        "Ban members who leave",
        Toggle(false),
    ),
    field(
        "block",
        "lockRejoin",
        "Бан за выход в течение 60 сек.",
        "Ban if leaving within 60 sec",
        Toggle(false),
    ),
    field(
        "block",
        "lockMass",
        "Блокировать массовый вход",
        "Block mass joins",
        Toggle(false),
    ),
    field(
        "block",
        "massLimit",
        "Порог массового входа",
        "Join threshold",
        number(4, 2, 1000),
    ),
    field(
        "block",
        "blockBots",
        "Запретить добавление ботов",
        "Block adding bots",
        Toggle(true),
    ),
    field(
        "block",
        "block",
        "Чужие команды",
        "Other bots’ commands",
        PENALTY,
    ),
    field(
        "block",
        "repeated",
        "Повтор текста",
        "Duplicate text",
        PENALTY,
    ),
    field("media", "media", "Наказание", "Action", PENALTY),
    field(
        "media",
        "mediaTypes",
        "Типы медиа",
        "Media types",
        Multi(MEDIA),
    ),
    field("porn", "porn", "Наказание", "Action", PENALTY),
    field(
        "porn",
        "scanMedia",
        "Проверять изображения и видео",
        "Scan images and videos",
        Toggle(false),
    ),
    field(
        "porn",
        "pornThreshold",
        "Порог срабатывания, %",
        "Score threshold, %",
        number(95, 50, 100),
    ),
    field(
        "warnings",
        "warnLimit",
        "Лимит предупреждений",
        "Warning limit",
        number(3, 1, 100),
    ),
    field(
        "warnings",
        "warnAction",
        "По достижении лимита",
        "At limit",
        Choice(WARNING_ACTIONS, "mute"),
    ),
    field(
        "warnings",
        "warnDuration",
        "Срок наказания за предупреждения",
        "Penalty duration at the warning limit",
        number(0, 0, 31_536_000),
    ),
    field(
        "warnings",
        "autoWarnDuration",
        "Срок автоматического предупреждения",
        "Automatic warning expiry",
        number(0, 0, 31_536_000),
    ),
    field(
        "warnings",
        "duration",
        "Срок автоматических наказаний",
        "Default duration of automatic penalties",
        number(3600, 0, 31_536_000),
    ),
    field(
        "warnings",
        "silent",
        "Без уведомлений в группе",
        "Silent automatic actions",
        Toggle(false),
    ),
    field(
        "night",
        "night",
        "Наказание",
        "Action",
        Choice(NIGHT, "off"),
    ),
    field("night", "nightStart", "Начало", "Start", Time("23:00")),
    field("night", "nightEnd", "Окончание", "End", Time("09:00")),
    field(
        "night",
        "nightNotices",
        "Сообщать о начале и конце",
        "Announce start and end",
        Toggle(true),
    ),
    field(
        "night",
        "nightDays",
        "Дни недели",
        "Weekdays",
        number(127, 1, 127),
    ),
    field(
        "night",
        "timezone",
        "Смещение от UTC, ч.",
        "UTC offset, h",
        number(3, -12, 14),
    ),
    field(
        "mention_alerts",
        "notifyMentions",
        "Отправлять в личку",
        "Notify in private",
        Toggle(false),
    ),
    field("mentions", "mentions", "Наказание", "Action", PENALTY),
    field(
        "mentions",
        "maxMentions",
        "Лимит упоминаний",
        "Mention limit",
        number(3, 0, 100),
    ),
    field("link", "link", "Ссылка группы", "Group URL", Link),
    field("guard", "botGuard", "Бот-страж", "Guard bot", Toggle(false)),
    field(
        "guard",
        "guardRules",
        "Показать правила",
        "Show rules",
        Toggle(false),
    ),
    field(
        "guard",
        "guardCaptcha",
        "Решить пример",
        "Math challenge",
        Toggle(false),
    ),
    field(
        "guard",
        "guardWelcome",
        "Приветствие в личку",
        "Private welcome",
        Toggle(false),
    ),
    field(
        "approval",
        "approval",
        "Заявки",
        "Join requests",
        Choice(APPROVAL, "off"),
    ),
    field(
        "delete_edited",
        "deleteEdited",
        "Удалять после изменения",
        "Delete after editing",
        Toggle(false),
    ),
    field(
        "delete_edited",
        "deleteLateEdits",
        "Поздние правки",
        "Late edits",
        Toggle(false),
    ),
    field(
        "delete_edited",
        "editHints",
        "Подсказки к правкам",
        "Editing tips",
        Toggle(false),
    ),
    field(
        "delete_edited",
        "editDelay",
        "Срок исправления, сек.",
        "Editing window, seconds",
        number(60, 1, 172800),
    ),
    field(
        "delete_service",
        "deleteJoins",
        "Вход в группу",
        "Joins",
        Toggle(false),
    ),
    field(
        "delete_service",
        "deleteLeaves",
        "Выход из группы",
        "Departures",
        Toggle(false),
    ),
    field(
        "delete_service",
        "deletePins",
        "Закрепление сообщения",
        "Pins",
        Toggle(false),
    ),
    field(
        "delete_service",
        "deleteProfileEvents",
        "Название и фото",
        "Title and photo",
        Toggle(false),
    ),
    field(
        "delete_service",
        "deleteVoiceEvents",
        "Видеочаты",
        "Video chats",
        Toggle(false),
    ),
    field(
        "delete_service",
        "deleteTopicEvents",
        "Изменения тем",
        "Topic updates",
        Toggle(false),
    ),
    field(
        "delete_service",
        "deleteBoostEvents",
        "Бусты",
        "Boosts",
        Toggle(false),
    ),
    field(
        "delete_service",
        "deleteTimerEvents",
        "Изменения автоудаления",
        "Auto-delete settings",
        Toggle(false),
    ),
    field(
        "delete_types",
        "timerIgnore",
        "Исключения из таймера",
        "Timer exceptions",
        Multi(TIMER_KINDS),
    ),
    field(
        "delete_timer",
        "timerProtectStaff",
        "Не трогать персонал и исключения",
        "Protect staff and exempt members",
        Toggle(true),
    ),
    field(
        "delete_timer",
        "timerIgnoreChannels",
        "Оставлять сообщения от каналов",
        "Keep posts sent as channels",
        Toggle(false),
    ),
    field(
        "delete_timer",
        "deleteAfter",
        "Таймер в секундах, 0 для отключения",
        "Delay in seconds, 0 to disable",
        number(0, 0, 172800),
    ),
    field(
        "delete_welcome",
        "welcomeNoticeAfter",
        "Таймер приветствия, сек.",
        "Welcome timer, seconds",
        number(0, 0, 172800),
    ),
    field(
        "delete_goodbye",
        "goodbyeNoticeAfter",
        "Таймер прощания, сек.",
        "Farewell timer, seconds",
        number(0, 0, 172800),
    ),
    field(
        "delete_rules",
        "rulesNoticeAfter",
        "Таймер правил, сек.",
        "Rules timer, seconds",
        number(0, 0, 172800),
    ),
    field(
        "delete_custom",
        "customNoticeAfter",
        "Таймер своих команд, сек.",
        "Custom command timer, seconds",
        number(0, 0, 172800),
    ),
    field(
        "delete_manual",
        "manualNoticeAfter",
        "Таймер ответа на команду, сек.",
        "Manual penalty timer, seconds",
        number(0, 0, 172800),
    ),
    field(
        "delete_manual",
        "manualSilent",
        "Скрывать ответы на ручные наказания",
        "Hide manual penalty notices",
        Toggle(false),
    ),
    field(
        "delete_automatic",
        "autoNoticeAfter",
        "Таймер автоматического уведомления, сек.",
        "Automatic penalty timer, seconds",
        number(0, 0, 172800),
    ),
    field(
        "delete_bulk",
        "deleteLimit",
        "Количество сообщений",
        "Message count",
        number(20, 1, 100),
    ),
    field(
        "delete",
        "deleteService",
        "Удалять служебные",
        "Delete service messages",
        Toggle(false),
    ),
    field(
        "delete",
        "deleteCommands",
        "Удалять команды",
        "Delete commands",
        Toggle(false),
    ),
    field(
        "delete",
        "keepMessages",
        "Оставлять сообщения нарушителей",
        "Keep offending messages",
        Toggle(false),
    ),
    field(
        "topics",
        "topicIds",
        "Закрытые темы",
        "Restricted topics",
        Ids,
    ),
    field("words", "words", "Наказание", "Action", PENALTY),
    field(
        "words",
        "bannedWords",
        "Слова и фразы",
        "Words and phrases",
        Words,
    ),
    field(
        "repeat",
        "repeatText",
        "Текст публикации",
        "Message text",
        Text,
    ),
    field(
        "repeat",
        "repeatMinutes",
        "Интервал, мин.",
        "Interval, min",
        number(60, 1, 43200),
    ),
    field(
        "hidden",
        "hideUsers",
        "Скрывать данные",
        "Hide details",
        Toggle(false),
    ),
    field(
        "discussion",
        "discussionOnly",
        "Только комментарии",
        "Comments only",
        Toggle(false),
    ),
    field(
        "custom",
        "custom",
        "Персональные команды",
        "Custom commands",
        Custom,
    ),
    field("magic", "magic", "Привязки", "Bindings", Magic),
    field("length", "length", "Наказание", "Action", PENALTY),
    field(
        "length",
        "maxLength",
        "Максимум символов",
        "Character limit",
        number(2000, 0, 4096),
    ),
    field(
        "channels",
        "channel",
        "От имени канала",
        "Posted as a channel",
        PENALTY,
    ),
    field(
        "permissions",
        "adminOnly",
        "Только для администраторов",
        "Admins only",
        Commands,
    ),
    field("log", "logChat", "Канал событий", "Log channel", Chat),
];

impl Kind {
    fn initial(self) -> Value {
        match self {
            Toggle(v) => Value::Bool(v),
            Number { initial, .. } => initial.into(),
            Choice(_, v) | Time(v) => v.into(),
            Chat => 0.into(),
            Text | Link => "".into(),
            Custom | Magic => json!({}),
            Multi(_) | Ids | Domains | Words | Commands => json!([]),
        }
    }

    fn clearable(self) -> bool {
        !matches!(self, Number { .. } | Toggle(_) | Choice(..) | Time(_))
    }
}

pub fn comment_ready(config: &Value) -> bool {
    config["commentText"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
        || config["attachments"]["commentText"].is_object()
        || config["formatting"]["commentText"]["article"].is_object()
        || config["buttons"]["commentText"]
            .as_array()
            .is_some_and(|b| !b.is_empty())
}

pub fn defaults() -> Value {
    Value::Object(
        FIELDS
            .iter()
            .map(|f| (f.key.to_owned(), f.kind.initial()))
            .chain([("massWindow".to_owned(), json!(2))])
            .collect(),
    )
}

fn find(key: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.key == key)
}

pub fn field_label(key: &str) -> Option<String> {
    if let Some(name) = service_field(key) {
        let label = SERVICE_EVENTS.iter().find(|e| e.0 == name)?.1;
        return Some(format!("Служебные сообщения → {label}"));
    }
    let field = find(key)?;
    let parent = MAIN
        .iter()
        .chain(MORE.iter())
        .flat_map(|row| row.iter())
        .find(|(page, _, _)| *page == field.page)
        .map(|(_, title, _)| *title);
    Some(if let Some(page) = parent {
        format!("{page} → {}", field.ru)
    } else {
        field.ru.to_owned()
    })
}

fn short(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let mut result: String = text.chars().take(max - 1).collect();
        result.push('…');
        result
    } else {
        text.to_owned()
    }
}

fn display(value: &Value, l: Lang) -> String {
    let result = match value {
        Value::Array(values) => values
            .iter()
            .map(|v| display(v, l))
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(entries) => entries
            .iter()
            .map(|(k, v)| format!("{k} = {}", display(v, l)))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => value.to_string(),
    };
    if result.is_empty() {
        l.pick("Не задано", "Not set").into()
    } else {
        result
    }
}

impl Field {
    fn hint(&self, l: Lang) -> Option<String> {
        let s = match self.kind {
            Toggle(_) | Choice(..) | Multi(_) => return None,
            Number {..} if self.key=="reactionDelay"=>l.pick("Сколько времени после вступления нельзя оставлять реакции? От 30 секунд до 365 дней, например 15м. Для отключения укажите 0.", "Block reactions after joining for 30 seconds to 365 days, e.g. 15m. Enter 0 to turn it off."),
            Number {..} if matches!(self.key,"warnDuration"|"autoWarnDuration"|"duration") => l.pick("Укажите срок от 30 секунд до 365 дней, например 2ч 30м. Для бессрочного действия отправьте 0.", "Send a duration between 30 seconds and 365 days, such as 2h 30m. Send 0 for no expiry."),
            Number {min,max,..} => return Some(if l.0 { format!("Enter an integer from {min} to {max}.") } else { format!("Введите целое число от {min} до {max}.") }),
            Time(_) => l.pick("Введите время в формате ЧЧ:ММ, например 22:30.", "Enter a time in HH:MM format, e.g. 22:30."),
            Chat if self.key == "requiredChannel" => l.pick("Пришлите ID канала, например -1001234567890. Для проверки подписки назначьте бота администратором канала.", "Send the channel ID, e.g. -1001234567890. Make the bot a channel administrator to check subscriptions."),
            Chat => l.pick("Пришлите ID группы или канала, например -1001234567890. Боту нужны права отправлять сообщения.", "Send a group or channel ID, e.g. -1001234567890. Allow the bot to post there."),
            Link => l.pick("Пришлите ссылку https://t.me/… на группу или приглашение.", "Send a group URL or an invite link starting with https://t.me/."),
            Text if matches!(self.key, "welcome"|"goodbye"|"rules"|"commentText") => l.pick("Пришлите текст с оформлением Telegram, HTML или статью. Доступны {MENTION}, {NAME}, {SURNAME}, {FULLNAME}, {USERNAME}, {ID}, {GROUP} и {CHATID}.", "Send formatted text, Telegram HTML or a rich message. Use {MENTION}, {NAME}, {SURNAME}, {FULLNAME}, {USERNAME}, {ID}, {GROUP} and {CHATID}."),
            Text => l.pick("Пришлите текст одним сообщением.", "Send the text in one message."),
            Domains => l.pick("Пришлите домены или ссылки через запятую, например example.org, t.me/example.", "Send domains or links separated by commas, e.g. example.org, t.me/example."),
            Words => l.pick("До 100 фраз по 100 символов. Разделяйте запятыми или переносами строк. Для точного совпадения возьмите фразу в двойные кавычки. Знак (+) заменяет один или несколько символов без пробелов, (*) — любой фрагмент, в том числе пустой. Свяжите обязательные слова через &&.", "Up to 100 entries of 100 characters each. Use (+) for one or more non-space characters, (*) for any gap, && to require multiple words and double quotes for a full match."),
            Commands => l.pick("Укажите команды без слэша через запятую, например staff, link, admin.", "List command names without the slash, separated by commas, e.g. staff, link, admin."),
            Ids if self.key=="exceptChannels" => l.pick("Отправьте отрицательные ID каналов через запятую. Этот список заменит все текущие исключения для сообщений от каналов. Чтобы очистить список, отправьте «-».","Enter negative channel IDs separated by commas. This replaces all current sender exceptions. Send - to clear the list."),
            Ids => l.pick("Отправьте до 100 числовых ID через запятую.", "Send up to 100 numeric IDs separated by commas."),
            Custom => l.pick("До 50 строк по образцу /site = Наш сайт example.org. Каждая команда на новой строке.", "Up to 50 entries, one per line. Example — /site = Our website is example.org"),
            Magic => l.pick("До 50 строк по образцу file_unique_id = /mute 30м спам. Новый список заменяет предыдущий.", "Up to 50 entries such as file_unique_id = /mute 30m spam. Each list replaces the previous one."),
        };
        Some(s.into())
    }

    fn parse(&self, input: &str) -> Option<Value> {
        static TIME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^([01][0-9]|2[0-3]):[0-5][0-9]$").unwrap());
        static GROUP_LINK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^https://(t\.me|telegram\.me)/([A-Za-z][A-Za-z0-9_]{2,31}|(\+|joinchat/)[A-Za-z0-9_-]{4,128})/?$").unwrap()
        });
        static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(https?://)?[\p{L}0-9-]+(\.[\p{L}0-9-]+)+(/[^\s,]*)?$").unwrap()
        });
        let text = input.trim();
        if text.is_empty() || text.encode_utf16().count() > 4096 {
            return None;
        }
        if text == "-" && self.kind.clearable() {
            return Some(self.kind.initial());
        }
        let next = match self.kind {
            Text => text.into(),
            Time(_) if TIME.is_match(text) => text.into(),
            Link if GROUP_LINK.is_match(text) => text.into(),
            Number { min, max, .. } => text
                .parse::<i64>()
                .ok()
                .filter(|n| (min..=max).contains(n))?
                .into(),
            Chat => text
                .parse::<i64>()
                .ok()
                .filter(|n| (-9_007_199_254_740_991..=0).contains(n))?
                .into(),
            Ids => {
                let max = if self.key == "topicIds" {
                    i32::MAX as u64
                } else {
                    9_007_199_254_740_991
                };
                let mut ids = Vec::new();
                for token in text
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|s| !s.is_empty())
                {
                    let id = token.parse::<i64>().ok()?;
                    if (self.key == "exceptChannels") != (id < 0)
                        || !(1..=max).contains(&id.unsigned_abs())
                    {
                        return None;
                    }
                    if !ids.contains(&id) {
                        ids.push(id)
                    }
                    if ids.len() > 100 {
                        return None;
                    }
                }
                if ids.is_empty() {
                    return None;
                }
                json!(ids)
            }
            Domains | Commands | Words | Multi(_) => {
                let mut values = Vec::new();
                let parts: Vec<_> = if matches!(self.kind, Words) {
                    crate::word_rules::entries(text)
                } else {
                    text.split([',', '\n'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect()
                };
                for token in parts {
                    let s = if matches!(self.kind, Domains) {
                        crate::link_policy::normalize_exception(token)?
                    } else {
                        token.to_lowercase()
                    };
                    let valid = match self.kind {
                        Domains => s.len() <= 255 && DOMAIN.is_match(&s),
                        Commands => valid_name(&s),
                        Words => crate::word_rules::valid(&s),
                        Multi(options) => options.iter().any(|o| o.0 == s),
                        _ => false,
                    };
                    if !valid {
                        return None;
                    }
                    let s = if matches!(self.kind, Commands) {
                        crate::commands::canonical(&s).to_string()
                    } else {
                        s
                    };
                    if !values.contains(&s) {
                        values.push(s)
                    }
                    if values.len() > 100 {
                        return None;
                    }
                }
                if values.is_empty() {
                    return None;
                }
                json!(values)
            }
            Custom | Magic => parse_bindings(text, matches!(self.kind, Magic))?,
            _ => return None,
        };
        Some(next)
    }
}

fn valid_name(s: &str) -> bool {
    (1..=32).contains(&s.chars().count()) && s.chars().all(|c| c == '_' || c.is_alphanumeric())
}

fn parse_bindings(text: &str, magic: bool) -> Option<Value> {
    let mut result = Map::new();
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let (key, value) = line.split_once('=')?;
        let (key, value) = (key.trim(), value.trim());
        let (key, value) = if magic {
            let cmd = value.strip_prefix('/').unwrap_or(value);
            if !(1..=128).contains(&key.len())
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || !valid_name(cmd.split_whitespace().next()?)
            {
                return None;
            }
            (key.to_owned(), cmd)
        } else {
            let key = key.strip_prefix('/').unwrap_or(key).to_lowercase();
            if !valid_name(&key) {
                return None;
            }
            (key, value)
        };
        if value.is_empty()
            || result.len() >= 50
            || result.contains_key(&key)
            || matches!(key.as_str(), "constructor" | "prototype" | "__proto__")
        {
            return None;
        }
        result.insert(key, value.into());
    }
    (!result.is_empty()).then_some(Value::Object(result))
}

pub fn human_duration(mut value: i64, en: bool) -> String {
    if value == 0 {
        return if en {
            "Permanent"
        } else {
            "Бессрочно"
        }
        .to_owned();
    }
    let mut parts = Vec::new();
    for (unit, ru, eng) in [
        (86400, "д", "d"),
        (3600, "ч", "h"),
        (60, "мин", "min"),
        (1, "с", "s"),
    ] {
        if value >= unit {
            parts.push(format!("{} {}", value / unit, if en { eng } else { ru }));
            value %= unit
        }
    }
    parts.join(" ")
}

pub fn prompt(key: &str, config: &Value) -> Option<String> {
    if service_field(key).is_some() && config["deleteService"] != true {
        return Some(Lang(config["lang"]=="en").pick(
            "Через сколько удалить уведомление Telegram? Укажите от 1 секунды до 48 часов, например 30с или 5м. Отправьте 0, чтобы оставлять уведомления. Отмена — /cancel.",
            "When should the Telegram notice be removed? Send 1 second to 48 hours, e.g. 30s or 5m. Send 0 to keep notices or /cancel to go back.").into());
    }
    if let Some(prompt) = link_panels::prompt(key, config) {
        return Some(prompt);
    }
    if key == "timezone" {
        return Some(Lang(config["lang"]=="en").pick(
            "Пришлите город, например Казань, название часового пояса (Europe/Rome) или смещение от UTC (от −12 до +14, например +5:30).\n\nВ личном чате можно выбрать точку на карте. В настройках сохраню только часовой пояс.\n\nДля отмены — /cancel.",
            "Send a city such as Kazan, a time zone like Europe/Rome, or a UTC offset from −12 to +14 (for example +5:30).\n\nIn private you can also send a map pin. Only the time zone will be saved in settings.\n\nUse /cancel to go back."
        ).into());
    }
    if let Some(prompt) = crate::bindings::responses::prompt(config, key) {
        return Some(prompt);
    }
    if let Some(request) = penalties::prompt(key, config) {
        return Some(request);
    }
    if let Some(request) = crate::bindings::prompt(key) {
        return Some(request);
    }
    let f = find(key)?;
    let l = Lang(config["lang"] == "en");
    if matches!(key, "minLength" | "maxLength") {
        let value = config.get(key).cloned().unwrap_or_else(|| f.kind.initial());
        let shown = content_panels::length_label(value.as_u64().unwrap_or(0), l);
        return Some(format!("{} · {shown}\n\n{}", l.pick(f.ru, f.en), l.pick(
            "Пришлите число от 1 до 4096. Чтобы снять эту границу, отправьте 0. Для отмены — /cancel.",
            "Send a number from 1 to 4096, or 0 to remove this limit. Cancel with /cancel."
        )));
    }
    if key == "editDelay" {
        return Some(l.pick("Сколько времени дать на правку? Введите от 1 секунды до 48 часов, например 45с или 10м. Отмена — /cancel.", "How long can members edit a post? Send 1 second to 48 hours, e.g. 45s or 10m. Cancel with /cancel.").into());
    }
    if REPLY_TIMERS.contains(&key) {
        return Some(l.pick("Через какое время удалить ответ бота? Укажите от 1 секунды до 48 часов, например 10, 5м или 2ч. Введите 0, чтобы оставлять ответы в чате. Для отмены — /cancel.","When should the bot delete the notice? Choose between 1 second and 48 hours, e.g. 10, 5m or 2h. Send 0 to keep notices or /cancel to go back.").into());
    }
    let hint = f.hint(l)?;
    let clear = if f.kind.clearable() {
        l.pick(" Для очистки отправьте «-».", " Send “-” to clear.")
    } else {
        ""
    };
    let current = config.get(key).cloned().unwrap_or_else(|| f.kind.initial());
    let displayed = if matches!(key, "warnDuration" | "autoWarnDuration" | "duration") {
        human_duration(current.as_i64().unwrap_or_default(), l.0)
    } else {
        short(&display(&current, l), 1500)
    };
    Some(format!(
        "{}\n\n{hint}{clear}\n\n{} — {}\n\n{}",
        l.pick(f.ru, f.en),
        l.pick("Сейчас", "Current value"),
        displayed,
        l.pick("/cancel для отмены.", "/cancel to go back.")
    ))
}

const FLOOD_PRESETS: [i64; 12] = [2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 15, 20];

fn removes_flood(config: &Value) -> bool {
    match config["flood"].as_str() {
        Some("off") => false,
        Some("delete") => true,
        _ => config["floodDelete"] != false,
    }
}

pub fn change(config: &Value, key: &str, value: Option<&str>) -> Result<(Value, String), String> {
    let (base, op) = key.split_once('.').unwrap_or((key, ""));
    if let Some(field) = service_field(base) {
        let stale = "Настройки изменились. Откройте служебные сообщения заново.";
        if config["deleteService"] == true {
            return Err(stale.into());
        }
        let seconds = match (op, value) {
            ("now" | "off", None) => 0,
            ("10" | "30" | "60" | "120" | "300" | "600", None) => op.parse::<i64>().unwrap(),
            ("", Some(raw)) => crate::commands::timer_seconds(raw)
                .filter(|v| (0..=172800).contains(v))
                .ok_or("Укажите задержку от 1 секунды до 48 часов или 0.")?,
            _ => return Err(stale.into()),
        };
        let mut next = config.clone();
        next[field] = json!(op == "now");
        next[base] = json!(seconds);
        return Ok((next, "delete_service".into()));
    }
    if let Some(mode) = key.strip_prefix("editMode.") {
        if value.is_some() || !matches!(mode, "off" | "late" | "all") {
            return Err("Выберите режим проверки правок заново.".into());
        }
        let mut next = config.clone();
        next["deleteEdited"] = json!(mode == "all");
        next["deleteLateEdits"] = json!(mode == "late");
        return Ok((next, "delete_edited".into()));
    }
    if key == "timezone"
        && let Some(s) = value
    {
        let zones = crate::zone::lookup(s);
        let l = Lang(config["lang"] == "en");
        return match zones.as_slice(){
            [zone]=>Ok((zone.apply(config),"timezone".into())),
            []=>Err(l.pick("Не нашёл этот часовой пояс. Попробуйте другой город или смещение, например UTC+3.","I couldn't identify that time zone. Try another city or an offset such as UTC+3.").into()),
            _=>Err(l.pick("Такое название встречается в нескольких поясах. Пришлите название нужного пояса или точку на карте в личном чате.","There is more than one match. Send the time zone name or a map pin in private.").into())
        };
    }
    if let Some(raw) = value
        && let Some(changed) = link_panels::adjust(config, key, raw)
    {
        return changed;
    }
    if value.is_none()
        && let Some(changed) = checks_panel::change(config, key)
    {
        return Ok(changed);
    }
    if value.is_none()
        && let Some(changed) = night_panel::change(config, key)
    {
        return changed;
    }
    if key.starts_with("period:") {
        return penalties::change(config, key, value);
    }
    if let Some(result) = crate::bindings::change(config, key, value) {
        return result;
    }
    const BAD: &str = "Параметр недоступен. Откройте /settings заново.";
    if value.is_none()
        && let Some(data) =
            forwarding::change(config, key).or_else(|| content_panels::change(config, key))
    {
        return Ok(data);
    }
    let (id, item) = key
        .split_once('.')
        .map_or((key, None), |(id, item)| (id, Some(item)));
    let f = find(id).ok_or(BAD)?;
    let current = config.get(id).cloned().unwrap_or_else(|| f.kind.initial());
    let next = match (value, item, f.kind) {
        (None, Some(n), Number { .. }) if matches!(id, "minLength" | "maxLength") => {
            let v = n
                .parse::<u64>()
                .ok()
                .filter(|v| *v == 0 || content_panels::length_presets(id).contains(v))
                .ok_or(BAD)?;
            json!(v)
        }
        (None, Some(n), Number { .. }) if matches!(id, "floodLimit" | "floodWindow") => {
            let value = n
                .parse::<i64>()
                .ok()
                .filter(|v| FLOOD_PRESETS.contains(v))
                .ok_or(BAD)?;
            json!(value)
        }
        (None, Some(n), Number { .. })
            if id == "deleteAfter" && matches!(n, "0" | "10" | "60" | "600" | "3600" | "86400") =>
        {
            json!(n.parse::<i64>().unwrap())
        }
        (None, Some(n), Number { .. }) if n.starts_with("switch") => {
            let default = suggested_timer(id).ok_or(BAD)?;
            let previous = n
                .strip_prefix("switch")
                .and_then(|v| v.parse::<i64>().ok())
                .ok_or(BAD)?;
            let hidden = (id == "manualNoticeAfter" && config["manualSilent"] == true)
                || (id == "autoNoticeAfter" && config["silent"] == true);
            if hidden || previous != config[id].as_i64().unwrap_or_default() {
                return Err(Lang(config["lang"] == "en")
                    .pick(
                        "Настройки изменились. Откройте таймеры заново.",
                        "Settings changed. Reopen reply timers.",
                    )
                    .to_owned());
            }
            let mut result = config.clone();
            result[id] = json!(if previous > 0 { 0 } else { default });
            return Ok((result, "delete_notices".into()));
        }
        (None, Some(n), Number { .. })
            if REPLY_TIMERS.contains(&id)
                && matches!(
                    n,
                    "0" | "5" | "15" | "30" | "60" | "120" | "300" | "600" | "1800" | "3600"
                ) =>
        {
            json!(n.parse::<i64>().unwrap())
        }
        (Some(raw), None, Number { .. }) if id == "deleteAfter" || REPLY_TIMERS.contains(&id) => {
            let seconds = crate::commands::timer_seconds(raw)
                .filter(|n| (0..=172800).contains(n))
                .ok_or("Укажите время от 1 секунды до 48 часов, например 45, 5м или 1ч. Для отключения введите 0.")?;
            json!(seconds)
        }
        (None, Some(n), Number { .. })
            if id == "editDelay" && matches!(n, "60" | "300" | "900" | "3600") =>
        {
            json!(n.parse::<i64>().unwrap())
        }
        (Some(raw), None, Number { .. }) if id == "editDelay" => json!(
            crate::commands::timer_seconds(raw)
                .filter(|n| (1..=172800).contains(n))
                .ok_or("Укажите время от 1 секунды до 48 часов.")?
        ),
        (None, Some(n), Number { .. })
            if id == "warnLimit" && matches!(n, "2" | "3" | "4" | "5" | "6") =>
        {
            json!(n.parse::<i64>().unwrap())
        }
        (Some(raw), None, Number { .. })
            if matches!(
                id,
                "warnDuration" | "autoWarnDuration" | "duration" | "reactionDelay"
            ) =>
        {
            json!(
                crate::commands::duration_seconds(raw)
                    .ok_or("Укажите 0 или срок от 30 секунд до 365 дней.")?
            )
        }
        (Some(text), None, _) => f.parse(text).ok_or_else(|| {
            format!(
                "Значение не подходит. {}",
                f.hint(Lang(false)).as_deref().unwrap_or(BAD)
            )
        })?,
        (None, Some(on @ ("on" | "off")), Toggle(_)) => Value::Bool(on == "on"),
        (None, None, Toggle(default)) => {
            let on = if id == "floodDelete" {
                removes_flood(config)
            } else {
                current.as_bool().unwrap_or(default)
            };
            Value::Bool(!on)
        }
        (None, Some(name), Choice(options, _)) if options.iter().any(|o| o.0 == name) => {
            name.into()
        }
        (None, None, Choice(options, _)) => {
            let index = options
                .iter()
                .position(|o| current == o.0)
                .map_or(0, |i| (i + 1) % options.len());
            options[index].0.into()
        }
        (None, Some(name), Multi(options)) if options.iter().any(|o| o.0 == name) => {
            let mut list = current.as_array().cloned().unwrap_or_default();
            if list.iter().any(|v| v == name) {
                list.retain(|v| v != name);
            } else {
                list.push(name.into());
            }
            Value::Array(list)
        }
        _ => return Err(BAD.into()),
    };
    let mut result = config.as_object().cloned().ok_or(BAD)?;
    result.insert(id.into(), next.clone());
    if matches!(id, "manualNoticeAfter" | "autoNoticeAfter") {
        result.insert(
            if id == "autoNoticeAfter" {
                "silent"
            } else {
                "manualSilent"
            }
            .into(),
            json!(false),
        );
    }
    if matches!(id, "nightStart" | "nightEnd") && result.get("nightStart") == result.get("nightEnd")
    {
        return Err(Lang(config["lang"]=="en").pick("Начало и конец должны отличаться. Чтобы снять ограничения, выключите ночной режим.", "Start and end must differ. Turn off night mode to remove restrictions.").into());
    }
    if matches!(id, "links" | "telegram" | "linksDelete" | "telegramDelete") {
        let rule = id.strip_suffix("Delete").unwrap_or(id);
        let k = format!("{rule}Delete");
        let remove = if id == k {
            item.map_or_else(
                || !crate::engine::filter_action(config, rule).1,
                |s| s == "on",
            )
        } else {
            next == "delete" || crate::engine::filter_action(config, rule).1
        };
        if result.get(rule).is_some_and(|v| v == "delete") {
            result.insert(rule.into(), json!("off"));
        }
        result.insert(k, json!(remove));
        return Ok((Value::Object(result), format!("action_{rule}")));
    }
    if id == "reportTo" {
        result.insert("reports".into(), json!(next != "off"));
    }
    if matches!(id, "minLength" | "maxLength") {
        let min = result.get("minLength").and_then(Value::as_u64).unwrap_or(0);
        let max = result
            .get("maxLength")
            .and_then(Value::as_u64)
            .unwrap_or(2000);
        if max != 0 && min > max {
            return Err(Lang(config["lang"] == "en")
                .pick(
                    "Минимальная длина не может превышать максимальную.",
                    "The minimum length cannot exceed the maximum.",
                )
                .into());
        }
    }
    // Deletion and the sanction are independent controls on the flood screen.
    if id == "flood" || id == "floodDelete" {
        let delete = if id == "floodDelete" {
            next == true
        } else {
            next == "delete" || removes_flood(config)
        };
        if matches!(
            result.get("flood").and_then(Value::as_str),
            None | Some("off" | "delete")
        ) {
            result.insert(
                "flood".into(),
                Value::from(if delete { "delete" } else { "off" }),
            );
        }
        result.insert("floodDelete".into(), Value::Bool(delete));
    }
    if id == "nameFilter" {
        return Ok((Value::Object(result), "name_defaults".into()));
    }
    if PROFILE_KEYS.contains(&id) {
        return Ok((Value::Object(result), format!("action_{id}")));
    }
    Ok((
        Value::Object(result),
        match id {
            "forward" => "action_forward",
            "quote" => "action_quote",
            "inviteCount" => "action_checkInvite",
            "nameAlphabets" => "name_defaults",
            "reactionDelay" => "check_requirements",
            _ => f.page,
        }
        .into(),
    ))
}

fn description(page: &str, l: Lang) -> &'static str {
    let (ru, en) = match page {
        "rules" => (
            "Правила группы доступны участникам по команде /rules.",
            "Members can read these rules with /rules.",
        ),
        "spam" => (
            "Выберите тип сообщения, чтобы настроить действие при нарушении.",
            "Select a message type to configure how violations are handled.",
        ),
        "welcome" => (
            "Сообщение для новых участников группы.",
            "A message to greet new group members.",
        ),
        "goodbye" => (
            "Сообщение после выхода участника из группы.",
            "A message after a member leaves the group.",
        ),
        "flood" => (
            "Считаю сообщения каждого участника отдельно. Удаление можно включить и без наказания.",
            "I count messages for each sender separately. Removal can be enabled without a penalty.",
        ),
        "alphabet" => (
            "Выберите письменности, которые нужно фильтровать.",
            "Choose writing systems to filter.",
        ),
        "captcha" => (
            "Установите срок для ответа и действие при неудаче.",
            "Set a deadline and choose what happens if the check fails.",
        ),
        "checks" => (
            "Назначьте действие для каждой проверки. Для проверки имени используются выбранные алфавиты и список запрещённых слов.",
            "Choose an action for each check. Name checks use the selected scripts and the banned words list.",
        ),
        "admin" => (
            "Разрешите участникам вызвать команду группы с помощью @admin или /report. Для /intervention укажите чат команды.",
            "Allow members to call moderators with @admin or /report. Set the staff chat for /intervention.",
        ),
        "block" => (
            "Выберите, кого пускать в группу и что делать при резком росте числа вступлений. Для разового усиления проверок откройте «Временную защиту».",
            "Choose who can join and how to handle a surge of new members. Use Raid protection to temporarily tighten checks.",
        ),
        "media" => (
            "Выберите типы вложений, на которые будет действовать ограничение.",
            "Select the types of attachment to restrict.",
        ),
        "porn" => (
            "Фильтр 18+ проверяет текст, подписи и имена файлов. Можно включить локальную проверку фото, стикеров, GIF и кадров видео. Чем выше порог, тем реже срабатывает фильтр. Модель может ошибаться. Для начала выберите предупреждение.",
            "The adult filter checks text, captions and file names. You can also scan photos, stickers, GIFs and sampled video frames locally. A higher threshold flags fewer files. The model can make mistakes. Start with a warning.",
        ),
        "warnings" => (
            "Задайте санкцию после последнего предупреждения. Срок применяется к автоматическим ограничениям.",
            "Set the sanction at the warning limit. Duration applies to automatic restrictions.",
        ),
        "night" => (
            "Ограничение действует с начала до конца интервала в часовом поясе группы.",
            "Restrict messages during this interval in the group’s time zone.",
        ),
        "mentions" => (
            "Ограничьте количество упоминаний в одном сообщении.",
            "Limit mentions per message.",
        ),
        "link" => (
            "Участники получат эту ссылку по команде /link. Для закрытой группы укажите приглашение. Администратор с правом приглашать участников по команде /link откроет редактор дополнительной ссылки.",
            "Members can use /link to get this URL. Use an invite link for a private group.",
        ),
        "guard" => (
            "Бот-страж проверяет заявки на вступление в личном чате с новым участником. Выберите, что увидит участник перед одобрением.",
            "The guard checks join requests in a private conversation. Choose what applicants see before approval.",
        ),
        "approval" => (
            "Выберите, как обрабатывать заявки на вступление. Боту нужны права приглашать участников.",
            "Choose how to handle join requests. The bot needs permission to invite members.",
        ),
        "delete" => (
            "Управляйте удалением служебных сообщений, команд и сообщений нарушителей.",
            "Manage cleanup of service messages, commands and violations.",
        ),
        "topics" => (
            "В выбранных темах обычные участники не смогут оставлять сообщения.",
            "Messages from regular members in selected topics will be removed.",
        ),
        "words" => (
            "Добавьте слова и фразы, которые нельзя публиковать в группе.",
            "Enter words and phrases that must not be posted in the group.",
        ),
        "repeat" => (
            "Бот будет публиковать сообщение через заданный интервал. Очистите текст, чтобы остановить публикации.",
            "The bot will post this message at the chosen interval. Clear the text to stop posting.",
        ),
        "users" => (
            "Назначайте роли командой <code>/role ID moderator</code>. Снять роль — <code>/role ID user</code>. Список ролей — <code>/list roles</code>. Список неактивных — <code>/inactives 30</code>.",
            "Assign roles with <code>/role ID moderator</code>. Use <code>/role ID user</code> to remove a role, <code>/list roles</code> to list roles and <code>/inactives 30</code> to find inactive members.",
        ),
        "anonymous" => (
            "Если подпись анонимного администратора уникальна, бот проверяет его права в Telegram. Для остальных действуют настройки ниже.",
            "With a unique custom title, an anonymous admin uses their current Telegram permissions. These defaults apply to missing or duplicate titles.",
        ),
        "hidden" => (
            "Скрывать персональные данные участников в /staff и /info от пользователей без прав администратора.",
            "Hide personal details in /staff and /info from users without administrator privileges.",
        ),
        "discussion" => (
            "В группе обсуждения разрешить только комментарии под публикациями канала.",
            "Only allow comments under channel posts in the discussion group.",
        ),
        "custom" => (
            "Каждая команда возвращает указанный текст. Новый список заменяет предыдущий.",
            "Each custom command sends its configured text. A new list replaces the old one.",
        ),
        "magic" => (
            "Ответьте командой /fileid на стикер или GIF, затем свяжите его ID с командой. Для модерации отправьте стикер в ответ на сообщение нарушителя. Права проверяются как у обычной команды.",
            "Reply to a sticker or GIF with /fileid, then bind the ID to a command. To moderate, send the sticker in reply to a message. Normal permissions apply.",
        ),
        "length" => (
            "Ограничьте длину текста и подписей к медиа.",
            "Limit the length of messages and media captions.",
        ),
        "channels" => (
            "Настройте обработку сообщений от имени каналов.",
            "Manage messages posted on behalf of channels. A permanent Telegram sender ban affects all channels of the same owner. During a temporary restriction the bot deletes new posts from the selected channel only.",
        ),
        "permissions" => (
            "Ограничьте доступ к отдельным командам. Остальные команды сохранят обычные требования к ролям.",
            "Make selected commands admin-only. All other commands keep their normal role requirements.",
        ),
        "log" => (
            "Укажите закрытый канал для событий модерации и копий сообщений по команде /logdel.",
            "Choose a private channel for moderation events and message copies saved with /logdel.",
        ),
        _ => ("", ""),
    };
    l.pick(ru, en)
}

struct Menu<'a> {
    chat_id: i64,
    group: String,
    lang: Lang,
    config: &'a Value,
}

impl Menu<'_> {
    fn btn(&self, op: &str, label: &str, key: &str) -> Value {
        button(label, format!("{op}:{}:{key}", self.chat_id))
    }
    fn go(&self, label: &str, key: &str) -> Value {
        self.btn("s", label, key)
    }
    fn close(&self) -> Value {
        button(
            self.lang.pick("✅ Закрыть", "✅ Close"),
            format!("x:{}", self.chat_id),
        )
    }
    fn back(&self, page: &str) -> Value {
        self.go(self.lang.pick("◀️ Назад", "◀️ Back"), page)
    }
    fn footer(&self, page: &str) -> Vec<Value> {
        vec![self.back(page), self.close()]
    }

    fn header(&self, label: &str) -> String {
        format!("<b>{label}</b>\n{}", self.group)
    }

    fn root(&self, more: bool) -> Value {
        let l = self.lang;
        let items = if more { MORE } else { MAIN };
        let mut rows: Rows = items
            .iter()
            .map(|row| {
                row.iter()
                    .map(|&(key, ru, en)| self.go(l.pick(ru, en), key))
                    .collect()
            })
            .collect();
        let lang = self.go(l.pick("🌐 Язык", "🌐 Language"), "lang");
        rows.push(if more {
            vec![self.back("main"), self.close(), lang]
        } else {
            vec![
                lang,
                self.close(),
                self.go(l.pick("Ещё ›", "More ›"), "more"),
            ]
        });
        let title = self.header(if more {
            l.pick("Другие настройки", "More settings")
        } else {
            l.pick("Настройки чата", "Chat settings")
        });
        let state = |key: &str| {
            if self.config[key] == true {
                "✅"
            } else {
                "○"
            }
        };
        let details = if more {
            l.pick(
                "Здесь можно распределить права, задать расписание и подключить канал событий.",
                "Manage access, schedule posts and connect a log channel.",
            )
            .to_owned()
        } else {
            format!(
                "{} {}   ·   {} {}",
                state("captcha"),
                l.pick("Капча", "Captcha"),
                state("botGuard"),
                l.pick("Бот-страж", "Guard bot")
            )
        };
        screen(&format!("{title}\n\n{details}"), rows)
    }

    fn choices(&self, key: &str, choices: &[Item], current: &Value) -> Rows {
        choices
            .chunks(2)
            .map(|row| {
                row.iter()
                    .map(|&(value, ru, en)| {
                        let mark = match current.as_array() {
                            Some(items) if items.iter().any(|v| v == value) => "✅ ",
                            Some(_) => "▫️ ",
                            None if current == value => "✓ ",
                            None => "",
                        };
                        self.btn(
                            "t",
                            &format!("{mark}{}", self.lang.pick(ru, en)),
                            &format!("{key}.{value}"),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    fn flood_number(&self, field: &str) -> Value {
        let l = self.lang;
        let limit = field == "floodLimit";
        let current = self.config[field]
            .as_i64()
            .unwrap_or(if limit { 5 } else { 3 });
        let (title, hint) = if limit {
            (
                l.pick("💬 Порог антифлуда", "💬 Message threshold"),
                l.pick(
                    "На каком сообщении применить правило? Можно ввести своё число от 1 до 100.",
                    "Which message triggers the rule? You can enter a number from 1 to 100.",
                ),
            )
        } else {
            (l.pick("⏱ Интервал антифлуда","⏱ Time window"),l.pick("За сколько секунд считать сообщения одного участника? Можно ввести от 1 до 300 секунд.","How many seconds should I look back for each sender? Enter between 1 and 300 seconds."))
        };
        let mut rows: Rows = FLOOD_PRESETS
            .chunks(4)
            .map(|row| {
                row.iter()
                    .map(|n| {
                        let label = if *n == current {
                            format!("✓ {n}")
                        } else {
                            n.to_string()
                        };
                        content_panels::mark(
                            self.btn("t", &label, &format!("{field}.{n}")),
                            *n == current,
                        )
                    })
                    .collect()
            })
            .collect();
        rows.push(vec![self.btn(
            "e",
            l.pick("✏️ Ввести число", "✏️ Enter a number"),
            field,
        )]);
        rows.push(self.footer("flood"));
        screen(
            &format!(
                "{}\n\n{hint}\n\n{} · <b>{current}</b>",
                self.header(title),
                l.pick("Сейчас", "Current value")
            ),
            rows,
        )
    }

    fn flood(&self, text: &str) -> Value {
        let l = self.lang;
        let limit = self.config["floodLimit"].as_i64().unwrap_or(5);
        let window = self.config["floodWindow"].as_i64().unwrap_or(3);
        let flood = self.config["flood"].as_str().unwrap_or("delete");
        let delete = if removes_flood(self.config) {
            "✅"
        } else {
            "❌"
        };
        let action = |name: &str, ru: &str, en: &str| {
            let mark = if flood == name || (name == "off" && flood == "delete") {
                "✓ "
            } else {
                ""
            };
            self.btn(
                "t",
                &format!("{mark}{}", l.pick(ru, en)),
                &format!("flood.{name}"),
            )
        };
        let summary = if l.0 {
            format!("The rule applies from message {limit} within {window} seconds.")
        } else {
            format!("Правило сработает на {limit}-м сообщении за {window} с.")
        };
        let body = if flood == "off" {
            format!(
                "{text}\n\n{}",
                l.pick("Сейчас антифлуд выключен.", "Anti-flood is off.")
            )
        } else {
            format!("{text}\n\n<b>{summary}</b>")
        };
        let toggle = |key: &str, ru: &str, en: &str| {
            self.btn(
                "t",
                &format!(
                    "{} {}",
                    if self.config[key] != false {
                        "✓"
                    } else {
                        "○"
                    },
                    l.pick(ru, en)
                ),
                key,
            )
        };
        screen(
            &body,
            vec![
                vec![
                    self.btn(
                        "s",
                        &format!("{} · {limit}", l.pick("Сообщения", "Messages")),
                        "floodLimit",
                    ),
                    self.btn(
                        "s",
                        &format!(
                            "{} · {window} {}",
                            l.pick("Время", "Time"),
                            l.pick("сек.", "sec")
                        ),
                        "floodWindow",
                    ),
                ],
                vec![
                    action("off", "Без наказания", "No penalty"),
                    action("warn", "Предупреждение", "Warn"),
                ],
                vec![
                    action("kick", "Исключить", "Kick"),
                    action("mute", "Ограничить", "Mute"),
                    action("ban", "Заблокировать", "Ban"),
                ],
                vec![self.btn(
                    "t",
                    &format!(
                        "{delete} {}",
                        l.pick("Удалять сообщения", "Delete messages")
                    ),
                    "floodDelete",
                )],
                vec![toggle(
                    "floodAlbums",
                    "Альбом за одно сообщение",
                    "Count albums as one",
                )],
                vec![toggle(
                    "floodOnce",
                    "Одно наказание за интервал",
                    "One penalty per interval",
                )],
                self.footer("main"),
            ],
        )
    }

    fn field_rows(&self, f: &Field, nested: bool, text: &mut String, rows: &mut Rows) {
        let l = self.lang;
        let label = l.pick(f.ru, f.en);
        let current = self
            .config
            .get(f.key)
            .cloned()
            .unwrap_or_else(|| f.kind.initial());
        match f.kind {
            Toggle(_) => {
                let state = if current == true {
                    l.pick("✅ Да", "✅ Yes")
                } else {
                    l.pick("❌ Нет", "❌ No")
                };
                rows.push(vec![self.btn("t", &format!("{label} · {state}"), f.key)]);
            }
            Choice(options, _) => {
                let &(_, ru, en) = options
                    .iter()
                    .find(|o| current == o.0)
                    .unwrap_or(&options[0]);
                let state = if forwarding::has_overrides(self.config, f.key) {
                    l.pick("По источнику", "By source")
                } else {
                    l.pick(ru, en)
                };
                if nested {
                    rows.push(vec![
                        self.go(&format!("{label} · {state}"), &format!("action_{}", f.key)),
                    ]);
                } else {
                    text.push_str(&format!("\n\n<b>{label}</b> — {state}"));
                    rows.extend(self.choices(f.key, options, &current));
                }
            }
            Multi(options) => rows.extend(self.choices(f.key, options, &current)),
            _ => {
                let shown = if matches!(f.kind, Chat) && current == 0 {
                    l.pick("Не задано", "Not set").to_owned()
                } else {
                    display(&current, l)
                };
                let caption = if shown.chars().count() > 24
                    || shown.contains('\n')
                    || current.is_array()
                    || current.is_object()
                {
                    text.push_str(&format!(
                        "\n\n<b>{label}</b>\n{}",
                        escape(&short(&shown, 380))
                    ));
                    format!("✏️ {label}")
                } else {
                    format!("✏️ {label} · {shown}")
                };
                rows.push(vec![self.btn("e", &caption, f.key)]);
            }
        }
    }

    fn render(&self, page: &str) -> Value {
        let l = self.lang;
        if let Some(view) = self.checks_page(page) {
            return view;
        }
        if matches!(page, "floodLimit" | "floodWindow") {
            return self.flood_number(page);
        }
        if let Some(view) = self.anti_spam(page) {
            return view;
        }
        if let Some(view) = self.forwarding(page) {
            return view;
        }
        for show in [
            report_panels::render,
            night_panel::render,
            content_panels::render,
            extra_panels::render,
            crate::bindings::render,
        ] {
            if let Some(view) = show(self.chat_id, self.config, page) {
                return view;
            }
        }
        if let Some(view) = text_panels::render(self.chat_id, self.config, page) {
            return view;
        }
        if page == "roles" {
            return screen(screens::roles(l), vec![self.footer("users")]);
        }
        if page == "lang" {
            let mut rows = self.choices("lang", LANGUAGES, &Value::from(l.pick("ru", "en")));
            rows.push(vec![
                self.go(l.pick("🌍 Часовой пояс", "🌍 Time zone"), "timezone"),
            ]);
            rows.push(self.footer("main"));
            return screen(
                &self.header(l.pick(
                    "Выберите язык меню группы",
                    "Choose the group menu language",
                )),
                rows,
            );
        }
        if let Some(f) = page.strip_prefix("action_").and_then(find)
            && let Choice(options, _) = f.kind
        {
            let current = self
                .config
                .get(f.key)
                .cloned()
                .unwrap_or_else(|| f.kind.initial());
            let mut rows = self.choices(f.key, options, &current);
            let body = self.header(l.pick(f.ru, f.en));
            rows.push(self.footer(f.page));
            return screen(&body, rows);
        }
        let section = [("main", MAIN), ("more", MORE)]
            .into_iter()
            .find_map(|(parent, items)| {
                items
                    .iter()
                    .flat_map(|row| row.iter())
                    .find(|o| o.0 == page)
                    .map(|o| (parent, l.pick(o.1, o.2)))
            });
        let Some((parent, title)) = section else {
            return self.root(page == "more");
        };
        let mut text = format!("{}\n\n{}", self.header(title), description(page, l));
        if page == "flood" {
            return self.flood(&text);
        }
        let mut rows = vec![];
        let controls = FIELDS.iter().filter(|f| f.page == page);
        let nested = controls
            .clone()
            .filter(|f| matches!(f.kind, Choice(..)))
            .count()
            > 1;
        for f in controls {
            self.field_rows(f, nested, &mut text, &mut rows);
        }
        if page == "block" {
            rows.insert(
                0,
                vec![self.go(
                    l.pick("🛡 Временная защита", "🛡 Raid protection"),
                    "protection",
                )],
            );
        }
        if page == "users" {
            rows.push(vec![
                self.go(l.pick("🗝 Права доступа", "🗝 Permissions"), "permissions"),
                self.go(
                    l.pick("🎭 Сообщения от имени каналов", "🎭 Posting as a channel"),
                    "hidden",
                ),
            ]);
            rows.push(vec![
                self.go(l.pick("🎩 Роли пользователей", "🎩 User roles"), "roles"),
            ]);
        }
        rows.push(self.footer(parent));
        screen(&text, rows)
    }
}

pub fn settings(chat: &Value, config: &Value, page: &str) -> Value {
    let lang = Lang(config["lang"] == "en");
    let chat_id = chat["id"].as_i64().unwrap_or_default();
    let title = chat["title"]
        .as_str()
        .map(escape)
        .unwrap_or_else(|| chat_id.to_string());
    let group = format!("💬 {title}");
    if let Some(view) = penalties::render(chat_id, config, page) {
        return view;
    }
    let base = Menu {
        chat_id,
        group,
        lang,
        config,
    }
    .render(page);
    penalties::decorate(base, chat_id, config, page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, VecDeque};

    #[test]
    fn permission_overrides_apply_to_all_aliases() {
        let (config, _) = change(
            &defaults(),
            "adminOnly",
            Some("мут, mute, admin, жалоба, report"),
        )
        .unwrap();
        assert_eq!(config["adminOnly"], json!(["mute", "admin", "report"]));
    }

    fn chat() -> Value {
        json!({"id":-1001234567890123_i64, "title":"<script> & Группа"})
    }

    fn callbacks(view: &Value) -> Vec<&str> {
        assert_eq!(view["parse_mode"], "HTML");
        let text = view["text"].as_str().unwrap();
        assert!(!text.contains("<script>"));
        assert!((1..=4096).contains(&text.encode_utf16().count()));
        let mut results = Vec::new();
        for row in view["reply_markup"]["inline_keyboard"].as_array().unwrap() {
            let buttons = row.as_array().unwrap();
            assert!((1..=8).contains(&buttons.len()));
            for b in buttons {
                assert!(!b["text"].as_str().unwrap().trim().is_empty());
                if let Some(url) = b["url"].as_str() {
                    assert!(url.starts_with("https://"));
                } else {
                    let data = b["callback_data"].as_str().unwrap();
                    assert!((1..=64).contains(&data.len()), "{data}");
                    results.push(data);
                }
            }
        }
        assert!((1..=100).contains(&results.len()));
        results
    }

    #[test]
    fn private_menu_links_to_our_bot_and_source() {
        let bot = json!({"username":"OurBot","first_name":"<script> & Бот"});
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::from(["home".to_string()]);
        while let Some(page) = queue.pop_front() {
            if !seen.insert(page.clone()) {
                continue;
            }
            let view = match page.as_str() {
                "home" | "home_en" => home(&bot, page == "home_en"),
                _ => help(&page),
            };
            for data in callbacks(&view) {
                queue.push_back(data.strip_prefix("h:").unwrap().into());
            }
        }
        for page in [
            "home",
            "basic",
            "advanced",
            "expert",
            "pro",
            "team",
            "roles",
            "info",
            "clone",
            "support",
            "admission_help",
            "rights_help",
        ] {
            assert!(
                seen.contains(page) && seen.contains(&format!("{page}_en")),
                "{page}"
            );
        }
        assert!(
            home(&bot, false)
                .to_string()
                .contains("https://t.me/OurBot?startgroup")
        );
        assert!(
            help("clone")
                .to_string()
                .contains("https://github.com/qorkq/tgmoder")
        );
        assert!(help("basic").to_string().contains("/ban"));
        assert!(help("advanced").to_string().contains("/intervention"));
        assert!(help("expert").to_string().contains("/inactives"));
        assert!(help("roles").to_string().contains("/role"));
    }

    fn example(key: &str) -> &'static str {
        match key {
            "staffChat" | "logChat" | "requiredChannel" => "-1001234567890",
            "link" => "https://t.me/+fufu2343",
            "nightStart" | "nightEnd" => "19:30",
            "allow_telegram_add" => "@Example",
            "allow_links_add" => "example.org",
            "allowedLinks" => "example.org, t.me/Example",
            "exceptChannels" => "-10012345, -10098765",
            "topicIds" | "blacklist" => "1, 23",
            "custom" => "/site = hello",
            "magic" => "a_B123 = /mute 15m reason",
            "adminOnly" => "admin,link",
            "timezone" | "inviteCount" | "floodLimit" => "3",
            "rules" => "<script> Мои правила </script>",
            _ => "60",
        }
    }

    #[test]
    fn walk_every_settings_section_and_validate_its_buttons() {
        for lang in ["ru", "en"] {
            let mut cfg = defaults();
            cfg["lang"] = lang.into();
            let original = cfg.clone();
            let mut seen = BTreeSet::new();
            let mut queue = VecDeque::from(["main".to_owned()]);
            let mut keys = BTreeSet::new();
            let mut sections = BTreeSet::new();
            while let Some(page) = queue.pop_front() {
                if !seen.insert(page.clone()) {
                    continue;
                }
                let view = settings(&chat(), &cfg, &page);
                for data in callbacks(&view) {
                    let mut parts = data.splitn(3, ':');
                    let ty = parts.next().unwrap();
                    assert_eq!(parts.next(), Some("-1001234567890123"));
                    if ty == "x" {
                        continue;
                    }
                    let key = parts.next().unwrap();
                    assert!(parts.next().is_none());
                    if ty == "s" {
                        queue.push_back(key.to_owned());
                        if matches!(page.as_str(), "main" | "more")
                            && !matches!(key, "main" | "more" | "lang")
                        {
                            sections.insert(key.to_owned());
                        }
                    } else {
                        let value = match ty {
                            "trust" => {
                                assert_eq!((page.as_str(), key), ("hidden", "s.page.0"));
                                continue;
                            }
                            "v" => {
                                assert!(matches!(
                                    key.split_once('.').unwrap().1,
                                    "text" | "media" | "buttons" | "all"
                                ));
                                continue;
                            }
                            "m" | "b" => {
                                assert!(matches!(
                                    key,
                                    "rules" | "welcome" | "goodbye" | "repeatText" | "commentText"
                                ));
                                continue;
                            }
                            "a" | "d" => {
                                assert!(matches!(key, "bannedWords" | "bannedWords2"));
                                continue;
                            }
                            "e" if key.starts_with("bind_") => {
                                assert!(prompt(key, &cfg).is_some());
                                continue;
                            }
                            "e" => {
                                assert!(prompt(key, &cfg).is_some(), "{key}");
                                Some(example(key))
                            }
                            "t" => None,
                            _ => panic!("Unknown button {data}"),
                        };
                        let (updated, dest) =
                            change(&cfg, key, value).unwrap_or_else(|e| panic!("{data} — {e}"));
                        keys.insert(key.split('.').next().unwrap().to_owned());
                        callbacks(&settings(&chat(), &updated, &dest));
                    }
                }
            }
            assert_eq!(sections.len(), 31);
            assert!(keys.len() >= 55, "{lang}: {keys:?}");
            for key in [
                "rules",
                "floodLimit",
                "warnLimit",
                "captcha",
                "logChat",
                "welcomeOn",
                "maxLength",
                "reportTo",
            ] {
                assert!(keys.contains(key), "missing {key} in {lang}");
            }
            assert_eq!(cfg, original);
        }
    }

    #[test]
    fn deleting_flood_and_penalizing_are_independent() {
        let mut cfg = defaults();
        assert_eq!(cfg["flood"], "delete");
        assert_eq!(cfg["floodLimit"], 5);
        assert_eq!(cfg["floodWindow"], 3);
        let view = settings(&chat(), &cfg, "flood");
        let rows = &view["reply_markup"]["inline_keyboard"];
        assert_eq!(rows[0][0]["text"], "Сообщения · 5");
        assert_eq!(rows[0][1]["text"], "Время · 3 сек.");
        assert_eq!(rows[1][0]["text"], "✓ Без наказания");
        assert_eq!(rows[2][1]["text"], "Ограничить");
        assert_eq!(rows[3][0]["text"], "✅ Удалять сообщения");
        for (key, action, delete) in [
            ("floodDelete", "off", false),
            ("flood.mute", "mute", false),
            ("floodDelete", "mute", true),
            ("flood.off", "delete", true),
            ("floodDelete", "off", false),
            ("floodDelete", "delete", true),
        ] {
            cfg = change(&cfg, key, None).unwrap().0;
            assert_eq!(cfg["flood"], action);
            assert_eq!(cfg["floodDelete"], delete);
        }
    }

    #[test]
    fn checks_and_guard_are_independent() {
        let mut cfg = defaults();
        assert_eq!(cfg["checkJoin"], true);
        assert_eq!(cfg["inviteCount"], 1);
        for key in ["guardCaptcha", "guardRules", "guardWelcome", "botGuard"] {
            cfg = change(&cfg, key, None).unwrap().0;
            assert_eq!(cfg[key], true);
            assert_eq!(cfg["blockBots"], true);
        }
        cfg = change(&cfg, "blockBots", None).unwrap().0;
        assert_eq!(cfg["blockBots"], false);
        for key in [
            "lockJoin",
            "lockLeave",
            "lockRejoin",
            "lockMass",
            "blockBots",
        ] {
            cfg = change(&cfg, key, None).unwrap().0;
            assert_eq!(cfg[key], true);
        }
        for key in [
            "quote",
            "checks",
            "surname",
            "avatar",
            "subscription",
            "nameFilter",
            "spamName",
            "checkInvite",
        ] {
            cfg = change(&cfg, &format!("{key}.warn"), None).unwrap().0;
            assert_eq!(cfg[key], "warn");
        }
        cfg = change(&cfg, "nameAlphabets.arabic", None).unwrap().0;
        assert_eq!(cfg["nameAlphabets"], json!(["arabic"]));
        assert_eq!(cfg["alphabets"], json!([]));
        assert_eq!(
            change(&cfg, "nameAlphabets.arabic", None).unwrap().0["nameAlphabets"],
            json!([])
        );
    }

    #[test]
    fn editing_preserves_case_and_rejects_malformed_values() {
        let cfg = defaults();
        for (key, text, expected) in [
            ("allowedLinks", "t.me/+AbCd", json!(["t.me/+AbCd"])),
            (
                "magic",
                "abc = /mute 30м спам",
                json!({"abc":"mute 30м спам"}),
            ),
            (
                "custom",
                "/TEST = hello\n/usr = мир",
                json!({"test":"hello","usr":"мир"}),
            ),
            ("blacklist", "3, 5 3\n7", json!([3, 5, 7])),
            (
                "requiredChannel",
                "-1001234567890",
                json!(-1001234567890_i64),
            ),
        ] {
            let updated = change(&cfg, key, Some(text)).unwrap().0;
            assert_eq!(updated[key], expected);
            assert_eq!(change(&updated, key, Some("-")).unwrap().0[key], cfg[key]);
        }
        for key in [
            "__proto__",
            "warnAction.bad",
            "flood.unknown",
            "nameAlphabets.bad",
            "mediaTypes.constructor",
            "rules",
            "lang.de",
        ] {
            assert!(change(&cfg, key, None).is_err(), "{key}");
        }
        for (key, value) in [
            ("magic", "__proto__ = warn"),
            ("custom", "prototype = hi"),
            ("link", "javascript:alert(1)"),
            ("magic", "abc = "),
            ("rules", ""),
            ("logChat", "123"),
            ("nightStart", "25:90"),
            ("maxLength", "-1"),
            ("topicIds", "3 NO"),
            ("requiredChannel", "666"),
            ("blacklist", "-100"),
            ("blacklist", "9007199254740993"),
            ("inviteCount", "0"),
            ("checkJoin", "yes"),
        ] {
            assert!(change(&cfg, key, Some(value)).is_err(), "{key}");
        }
        assert!(prompt("constructor", &cfg).is_none());
    }
}
