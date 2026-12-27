//! Telegram messages shared by the private menu and the group settings.
use serde_json::{Value, json};

pub(super) type Rows = Vec<Vec<Value>>;

#[derive(Clone, Copy)]
pub(super) struct Lang(pub bool);

impl Lang {
    pub fn pick<'a>(self, ru: &'a str, en: &'a str) -> &'a str {
        if self.0 { en } else { ru }
    }

    fn go(self, ru: &str, en: &str, target: &str) -> Value {
        let suffix = self.pick("", "_en");
        button(self.pick(ru, en), format!("h:{target}{suffix}"))
    }
}

pub(super) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(super) fn button(text: &str, data: impl AsRef<str>) -> Value {
    json!({"text": text, "callback_data": data.as_ref()})
}

pub(super) fn screen(text: &str, rows: Rows) -> Value {
    json!({"text":text,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

fn link(text: &str, url: &str) -> Value {
    json!({"text":text,"url":url})
}

pub fn home(bot: &Value, en: bool) -> Value {
    let l = Lang(en);
    let username = bot["username"].as_str().unwrap_or_default();
    let name = escape(bot["first_name"].as_str().unwrap_or(username));
    let url = format!("https://t.me/{username}");
    let text = if en {
        format!(
            "👋 <b>Hello!</b>\n{name} helps you manage your groups safely.\n\n👉 Add me to a supergroup, make me an <b>administrator</b> and send /settings in the group.\n\n❓ Open /help to see commands and examples."
        )
    } else {
        format!(
            "👋 <b>Привет!</b>\n{name} поможет вам легко и безопасно управлять вашими группами!\n\n👉 Добавьте меня в супергруппу и сделайте меня <b>Администратором</b>, чтобы я сразу же начал действовать!\n\n❓ <b>КАКИЕ КОМАНДЫ?</b>\nНажмите /help, чтобы увидеть все команды и то, как они работают!"
        )
    };
    screen(
        &text,
        vec![
            vec![
                link(
                    l.pick("👥 Группа", "👥 Group"),
                    &format!(
                        "{url}?startgroup=true&admin=delete_messages+restrict_members+invite_users+pin_messages"
                    ),
                ),
                link(
                    l.pick("Канал 📢", "Channel 📢"),
                    &format!("{url}?startchannel&admin=post_messages"),
                ),
            ],
            vec![button(
                l.pick("⚙️ Мои группы", "⚙️ My groups"),
                "h:groups.0",
            )],
            vec![
                l.go("⛑ Поддержка", "⛑ Support", "support"),
                l.go("Информация 💬", "Information 💬", "info"),
            ],
            vec![button(
                l.pick("🇷🇺 Languages 🇷🇺", "🇬🇧 Languages 🇬🇧"),
                "h:languages",
            )],
        ],
    )
}

pub(super) fn roles(l: Lang) -> &'static str {
    l.pick(
        "<b>🎩 Роли пользователей</b>

Укажите ID или ответьте на сообщение. Например, <code>/role 123456 moderator</code>. Список назначений открывается командой <code>/list roles</code>.

Создайте роль в разделе «Разрешения» → «Свои роли» и выберите доступные команды. Выдать её можно через /info или командой <code>/role 123456 Редактор 2ч</code>. Для снятия отправьте <code>/unrole 123456 Редактор</code>.

<code>cofounder</code> — сооснователь, назначает владелец
<code>moderator</code> — наказания и предупреждения
<code>manager</code>, <code>cleaner</code> — удаление сообщений
<code>muter</code> — мут и снятие мута
<code>helper</code> — помощник команды
<code>free</code> — исключения из отдельных фильтров. Настройте их командой /free в ответ на сообщение участника.
<code>user</code> — снять роль

Назначить роль можно на время. Пример — <code>/mod 123456 2ч</code>. Команды /mod, /muter, /cleaner, /helper и /free сохраняют остальные назначения. Снимите одну роль командой с приставкой un, например /unmod. Все назначения видны в /listroles.",
        "<b>🎩 User roles</b>

Reply to a member or include an ID, e.g. <code>/role 123456 moderator</code>. Use <code>/list roles</code> to view assignments.

<code>cofounder</code> — appointed by the owner
<code>moderator</code> — sanctions and warnings
<code>manager</code>, <code>cleaner</code> — delete messages
<code>muter</code> — mute and unmute
<code>helper</code> — staff helper
<code>free</code> — exemptions from individual filters. Reply with /free to choose them.
<code>user</code> — remove the role

Use <code>/mod 123456 2h</code> for a temporary role. /mod, /muter, /cleaner, /helper and /free preserve other roles. Prefix a command with un to revoke one role, e.g. /unmod. See /listroles."
    )
}

pub fn help(page: &str) -> Value {
    let l = Lang(page.ends_with("_en"));
    let page = page.strip_suffix("_en").unwrap_or(page);
    let back = l.go("🔙 Вернуться к помощи", "🔙 Back to help", "main");
    let text = match page {
        "support"=>return screen(l.pick(
            "<b>⛑ Поддержка</b>\n\nЕсли бот не отвечает, откройте «Мои группы» и проверьте его права. Для разбора жалобы в группе ответьте на сообщение командой /report.\n\nОб ошибке в боте можно сообщить на GitHub. Обращение увидят все. Не публикуйте токены, личную переписку и ссылки в закрытые группы.",
            "<b>⛑ Support</b>\n\nIf the bot is not responding, open My groups and check its permissions. To report a group message, reply to it with /report.\n\nYou can report a bot issue on GitHub. Reports are public. Keep tokens, personal messages and private invites out of reports."),
            vec![
                vec![l.go("📖 Объяснение команд","📖 Command reference","main")],
                vec![l.go("🧠 Капча и страж","🧠 Captcha and guard","admission_help"), l.go("🛠 Права бота","🛠 Bot rights","rights_help")],
                vec![button(l.pick("⚙️ Мои группы","⚙️ My groups"),"h:groups.0")],
                vec![link(l.pick("Сообщить об ошибке","Report a bug"),"https://github.com/qorkq/tgmoder/issues/new")],
                vec![l.go("🔙 Назад","🔙 Back","home")]
            ]),
        "admission_help"=>l.pick(
            "<b>🧠 Капча и страж</b>\n\n<b>После вступления</b>\nОткройте /settings → «Капча». Включите проверку, выберите задание, время и наказание. Нажмите «Предпросмотр». Боту нужно право ограничивать участников.\n\n<b>До вступления</b>\nВ «Боте-страже» выберите правила или капчу. Проверьте подключение и право приглашать участников. Чтобы использовать мини-приложение на входе, назначьте бота стражем в Telegram. Для обычных заявок доступна проверка в личке.\n\nДля ссылки с заявками отправьте в группе <code>/link 1д заявка</code> и подтвердите создание.",
            "<b>🧠 Captcha and guard</b>\n\n<b>After joining</b>\nOpen /settings → Captcha. Select a challenge, time limit and penalty. Preview the challenge. The bot must be able to restrict members.\n\n<b>Before joining</b>\nOpen Guard bot, select rules or a challenge, and check its connection and invite rights. Assign this bot as the group guard in Telegram to use the Mini App. Ordinary join requests can be checked in private messages.\n\nTo require approval, send <code>/link 1d request</code> and confirm."),
        "rights_help"=>l.pick(
            "<b>🛠 Права бота</b>\n\nДобавьте бота в супергруппу и назначьте администратором.\n\n• Удаление сообщений — фильтры и очистка чата.\n• Блокировка пользователей — капча, мут, бан и исключение.\n• Пригласительные ссылки — приглашения и заявки.\n• Закрепление сообщений — команды закрепления.\n\nПосле изменения прав отправьте /reload в группе. Для личных отчётов откройте личный чат с ботом и нажмите /start.",
            "<b>🛠 Bot permissions</b>\n\nAdd the bot to a supergroup and promote it.\n\n• Delete messages for filters and cleanup.\n• Restrict members for captcha, mutes, kicks and bans.\n• Invite users for new links and join requests.\n• Pin messages for pin commands.\n\nRun /reload in the group after changing its rights. Start a private chat with /start to receive private reports."),
        "languages" => return screen("🇷🇺 Выберите язык · 🇬🇧 Choose a language", vec![vec![button("🇷🇺 Русский","h:home"),button("🇬🇧 English","h:home_en")]]),
        "pro" => return screen(l.pick("<b>Руководства Pro</b>\n\nНастройте уведомления команды и роли участников.", "<b>Pro guides</b>\n\nLearn how to configure staff notifications and member roles."), vec![
            vec![l.go("👷 Установить группу Персонала","👷 Set staff group","team")],
            vec![l.go("🎩 Роли пользователей","🎩 User roles","roles")],vec![back]
        ]),
        "basic" => l.pick(
            "<b>Базовые команды</b>

👮🏻 Для администраторов и модераторов
🕵🏻 Для администраторов

👮🏻 /reload обновляет список администраторов и их права.
🕵🏻 /settings открывает настройки группы, /lang меняет язык.
👑 /whosettings определяет, каким администраторам доступны настройки.
👑 /admin и /unadmin меняют права администратора Telegram после подтверждения в личке владельца.
👑 /backup отправляет в личку копию настроек, команд и волшебных стикеров. Перешлите её в группу для восстановления.
🕵🏻 /silence 15м включает полную тишину, /unsilence возвращает переписку.
🕵🏻 /protection 1ч усиливает проверку новичков, /unprotection завершает её досрочно.
📛 /blacklist в личке открывает общие чёрные списки. Подключить список можно из настроек группы в разделе «Блокировки».

👮🏻 /ban запрещает пользователю возвращаться в группу.
👮🏻 /mute разрешает только чтение.
👮🏻 /kick исключает участника с возможностью вернуться по ссылке.
👮🏻 /unban снимает блокировку.
👮🏻 /unmute возвращает право писать.
👮🏻 /rmute запрещает реакции, /runmute снимает запрет.
👮🏻 /rdel удаляет реакцию указанного участника с сообщения, /rdelall удаляет его последние реакции.

👮🏻 /info открывает карточку с ролями, предупреждениями и разрешениями.
👮🏻 /infopvt отправляет те же данные в личном чате.
◻️ /staff показывает команду группы.
◻️ /rules и /link показывают правила и ссылку группы.
👮🏻 /link создаёт приглашение с названием, сроком, лимитом или режимом одобрения.
👮🏻 /unlink отзывает приглашение после подтверждения. Ответьте на карточку ссылки.

Ответьте на сообщение участника или укажите его ID. Например, <code>/mute 15м флуд</code> в ответ на сообщение.",
            "<b>Basic commands</b>

👮🏻 Administrators and moderators
🕵🏻 Administrators

👮🏻 /reload refreshes administrator permissions.
🕵🏻 /settings opens group settings, /lang changes the language.
👑 /whosettings controls which administrators manage settings.
👑 /admin and /unadmin manage Telegram administrator rights after the owner confirms privately.
👑 /backup sends your settings, commands and magic stickers privately. Forward the message to a group to restore them.
🕵🏻 /silence 15m keeps the group quiet, /unsilence lets members post again.
🕵🏻 /protection 1h enables temporary join protection, /unprotection ends it early.
📛 /blacklist opens shared blacklists in private. Connect a list under Blocks in the group settings.
👮🏻 /ban prevents a member from rejoining.
👮🏻 /mute restricts a member to reading.
👮🏻 /kick removes a member who may rejoin later.
👮🏻 /unban lifts a ban.
👮🏻 /unmute restores posting.
👮🏻 /rmute blocks reactions, /runmute restores them.
👮🏻 /rdel removes a member’s reaction from the replied message, /rdelall removes their recent reactions.
👮🏻 /info shows member details.
👮🏻 /infopvt sends those details privately.
◻️ /staff lists group staff.
◻️ /rules and /link show the group rules and link.

Reply to a message or include the user ID. For example, reply with <code>/mute 15m flooding</code>."
        ),
        "advanced" => l.pick(
            "<b>Дополнительные команды</b>

<b>Управление предупреждениями</b>
👮🏻 /warn добавляет предупреждение. Пример со сроком — <code>/warn 42 1д флуд</code>.
👮🏻 /unwarn снимает одно предупреждение.
👮🏻 /warns показывает счётчик с кнопками −1, +1 и сброса.
🕵🏻 /delwarn, /delmute, /delban и /delkick удаляют сообщение после наказания автора.

🛃 /del удаляет сообщение, на которое вы ответили.
🛃 /logdel сохраняет копию в канале событий перед удалением.
🕵🏻 /delall и /delallgo отмечают начало и конец диапазона сообщений.
🕵🏻 /purge удаляет сообщения с выбранного до команды. Для последних 20 сообщений используйте <code>/multidel 20</code>.
◻️ /me отправляет ваши данные и сведения о группе в личный чат.
🕵🏻 /multisend в личном чате публикует сообщение в выбранных группах после подтверждения.
🕵🏻 /send публикует HTML от имени бота. Пример — <code>/send &lt;b&gt;Привет, мир!&lt;/b&gt;</code>
🕵🏻 /intervention передаёт запрос в группу персонала, если её подключил администратор.
🕵🏻 /personal создаёт команду, /reply — ответ на фразу. Пример — <code>/personal faq = Помощь для {MENTION}</code>.
🕵🏻 /commands открывает список персональных команд. /alias добавляет другое имя команде.
🕵🏻 /badd и /bdel меняют первый список слов, /b2add и /b2del — второй. /antiflood открывает настройки антифлуда.
◻️ /fileid в ответ на стикер или GIF показывает его ID.
🕵🏻 /block запрещает GIF, стикер или весь набор. /unblock снимает запрет.
🕵🏻 <code>/magic !mute 15м</code> в ответ на стикер или GIF назначает ему команду. Снять привязку можно через /unmagic.
🕵🏻 /topic_default выбирает текущую тему для уведомлений.
◻️ /translate en переводит текст или подпись из сообщения в ответе, если подключён локальный переводчик.

Для личных ответов сначала отправьте боту /start в личном чате.",
            "<b>Advanced commands</b>

/warn adds a warning.
/unwarn removes one warning.
/warns shows warnings.
/delwarn, /delmute, /delban and /delkick delete a message after taking action against its author.
/del deletes the message you replied to.
/logdel archives a copy in the log channel before deleting.
/delall and /delallgo mark the start and end of a range.
Reply with /purge to clear messages from that point, or use <code>/multidel 20</code> for the most recent 20.
/me sends your member and group details privately.
Send /multisend privately to publish a message to selected groups after confirmation.
/send posts formatted HTML as the bot, e.g. <code>/send &lt;b&gt;Hello!&lt;/b&gt;</code>
/intervention calls for help in the configured staff chat.
/fileid shows the ID of the sticker or GIF you replied to.
Reply with <code>/magic !mute 15m</code> to bind a command or /unmagic to remove it.
/topic_default sets the current topic for group notices.
/translate en translates the replied-to text or caption if a local translator is available.

Send /start in a private chat first to receive private replies."
        ),
        "expert" => l.pick(
            "<b>Команды для экспертов</b>

👮🏻 /mban, /mmute, /mkick, /munban и /munmute принимают до 20 участников. Например, <code>/mmute 123456, @user | 15м флуд</code>. Проверьте список и подтвердите действие.
👥 /geturl выдаёт ссылку на сообщение, на которое вы ответили.
🕵🏻 <code>/inactives 30</code> показывает в личке участников без сообщений за 30 дней.

<b>Закреплённые сообщения</b>
🕵🏻 /pin закрепляет сообщение в ответе или публикует и закрепляет ваш текст.
🕵🏻 /npin публикует закреп с уведомлением, /spin — тихо.
🕵🏻 /unpinall снимает все закрепления в текущей теме или группе после подтверждения.
👷🏻 /log отправляет копию сообщения в журнал.
🕵🏻 /editpin меняет текст закреплённого сообщения бота.
🕵🏻 /delpin удаляет закреплённое сообщение.
🕵🏻 /repin повторно закрепляет сообщение с уведомлением.
👥 /pinned находит последний закреп.

🕵🏻 /list отправляет в личку список участников и число их сообщений.
🕵🏻 <code>/list roles</code> показывает особые роли.
🕵🏻 /graphic показывает численность группы, вступления и выходы за 7, 14 или 30 дней. Пример — /graphic 7.
🕵🏻 /trend показывает динамику группы.
🕵🏻 /views добавляет счётчик просмотров через закрытый канал событий. Для статистики за неделю отправьте <code>/views 7</code>.

В статистику попадают события, которые получил бот.

<b>Игры</b>
👮🏻 /game запускает игру на двоих.
👮🏻 /dice бросает кубик. Укажите число от 2 до 4, чтобы узнать сумму нескольких бросков.
👮🏻 /slot запускает анимацию игрового автомата.
👮🏻 /lotteria выбирает случайного участника из известных боту в группе до 500 человек.",
            "<b>Expert commands</b>

/mban, /mmute, /mkick, /munban and /munmute accept up to 20 people. For example, <code>/mmute 123456, @user | 15m flooding</code>. Review the list before confirming.
/geturl links to the message you replied to.
<code>/inactives 30</code> lists users inactive for 30 days.

/pin pins a reply or posts and pins your text.
/npin notifies members. /spin pins silently.
/unpinall clears the current topic or group after confirmation.
/log copies a message to the event log.
/editpin edits a pinned bot message.
/delpin deletes the pinned message.
/repin pins it again with a notification.
/pinned links to the latest pin.

/list lists observed users and message counts.
<code>/list roles</code> lists special roles.
/graphic charts membership, joins and departures over 7, 14 or 30 days. Try /graphic 7.
/trend shows group growth.

Statistics start when the bot joins.

/game starts a two-player match.
/dice rolls a die. Roll 2 to 4 dice together to see their total.
/slot spins the Telegram slot machine.
/lotteria draws a random known member in groups of up to 500 people."
        ),
        "team" => l.pick(
            "<b>👷 Группа персонала</b>\n\nДобавьте бота в закрытую группу команды. Убедитесь, что он может там писать. В основной группе откройте /settings → 🆘 @Admin → «Группа персонала» и отправьте числовой ID закрытой группы.\n\nВключите приём жалоб, чтобы участники могли позвать команду через @admin или /report. Администраторы могут написать <code>/intervention нужна помощь</code> в ответ на сообщение.",
            "<b>👷 Staff group</b>\n\nAdd the bot to your private staff group and let it post there. In the moderated group, open /settings → 🆘 @Admin → Staff chat and enter the staff group’s numeric ID.\n\nEnable reports so members can call staff with @admin or /report. Administrators may reply with <code>/intervention please help</code>."
        ),
        "roles" => roles(l),
        "info" => l.pick(
            "<b>Информация</b>\n\nДайте боту права удалять сообщения, ограничивать участников, обрабатывать заявки и закреплять сообщения для соответствующих команд. Откройте /settings в группе.\n\nДля модерации сохраняются настройки группы, сведения об участниках, активность и предупреждения. Если администратор подключил журнал, копии удаляемых через /logdel сообщений попадают в этот канал.",
            "<b>Information</b>\n\nGrant permission to delete messages, restrict members, manage join requests and pin messages for the corresponding features. Open /settings in the group.\n\nThe bot stores group settings, member details, activity and warnings. Administrators may configure a log channel for /logdel copies."
        ),
        "clone" => l.pick(
            "<b>👾 Создать клон-бота</b>\n\n1. Создайте бота в @BotFather командой /newbot.\n2. Скачайте проект по кнопке ниже и следуйте инструкции в README.\n3. Укажите токен в настройках своей копии и запустите её на сервере.\n4. Добавьте бота в группу, назначьте администратором и отправьте /settings.\n\nНе пересылайте токен в чат.",
            "<b>👾 Create a clone</b>\n\n1. Create a bot with /newbot in @BotFather.\n2. Download the source code below and follow the README.\n3. Configure your token and run your copy on a server.\n4. Add the bot to a group, promote it and send /settings.\n\nNever send tokens in chat."
        ),
        _ => return screen(l.pick("Добро пожаловать в меню поддержки!", "Welcome to the help menu!"), vec![
            vec![l.go("💁🏻‍♂️ Основные","💁🏻‍♂️ Basic","basic"),l.go("Продвинутые 🙋🏻‍♂️","Advanced 🙋🏻‍♂️","advanced")],
            vec![l.go("🕵🏻 Эксперт","🕵🏻 Expert","expert"),l.go("Профессиональные 🤘🏻","Professional 🤘🏻","pro")],
            vec![l.go("👾 Создать клон-бота","👾 Create a clone","clone")],
            vec![l.go("🔙 Назад","🔙 Back","home")]
        ])
    };
    let mut rows = vec![];
    if page == "clone" {
        rows.push(vec![
            link("🤖 BotFather", "https://t.me/BotFather"),
            link(
                l.pick("Исходный код", "Source code"),
                "https://github.com/qorkq/tgmoder",
            ),
        ]);
    }
    rows.push(vec![match page {
        "rights_help" | "admission_help" => l.go("🔙 Поддержка", "🔙 Support", "support"),
        "roles" | "team" => l.go("🔙 Руководства Pro", "🔙 Pro guides", "pro"),
        "info" => l.go("🔙 Назад", "🔙 Back", "home"),
        _ => back,
    }]);
    screen(text, rows)
}
