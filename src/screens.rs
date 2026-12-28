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
    let title = match bot["mirror_of"].as_str() {
        Some(original) => {
            let label = l.pick("Официальное зеркало", "Official mirror of");
            let original = escape(original);
            format!("<b>{name}</b>\n{label} @{original}")
        }
        None => format!("<b>{name}</b>"),
    };
    let text = if en {
        format!(
            "{title}\n\nI can screen new members, remove spam and send reports to your moderators.\n\n<b>Connect a group</b>\nAdd me as an administrator, then send /settings in the group. You can manage each group separately here.\n\nUse /help for commands and examples."
        )
    } else {
        format!(
            "{title}\n\nЯ помогаю проверять новичков, удалять спам и передавать жалобы модераторам.\n\n<b>Как подключить группу</b>\nДобавьте меня в чат, назначьте администратором и отправьте там /settings.\n\nЕсли я уже в группе, откройте её настройки ниже. Примеры команд есть в /help."
        )
    };
    screen(
        &text,
        vec![
            vec![link(
                l.pick("➕ Добавить в группу", "➕ Add to a group"),
                &format!(
                    "{url}?startgroup=true&admin=delete_messages+restrict_members+invite_users+pin_messages"
                ),
            )],
            vec![
                button(l.pick("⚙️ Мои группы", "⚙️ My groups"), "h:groups.0"),
                l.go("📖 Команды", "📖 Commands", "main"),
            ],
            vec![link(
                l.pick("📣 Добавить в канал", "📣 Add to a channel"),
                &format!("{url}?startchannel&admin=post_messages"),
            )],
            vec![
                l.go("🛠 Помощь", "🛠 Help", "support"),
                l.go("ℹ️ О боте", "ℹ️ About", "info"),
            ],
            vec![button(
                l.pick("🌐 Язык · Language", "🌐 Language · Язык"),
                "h:languages",
            )],
        ],
    )
}

pub(super) fn roles(l: Lang) -> &'static str {
    l.pick(
        "<b>Кто за что отвечает</b>

Роль даёт доступ к командам бота. Права администратора Telegram назначает владелец отдельно через /admin.

<b>Выдать роль</b>
Ответьте на сообщение участника командой <code>/mod 2ч</code>, чтобы назначить его модератором на два часа. Можно указать ID вместо ответа, например <code>/muter 123456</code>.

• /mod — модерировать чат и выдавать предупреждения
• /muter — ограничивать отправку сообщений
• /cleaner и /manager — удалять сообщения
• /helper — входить в команду без права наказывать
• /cofounder — управлять группой вместе с владельцем
• /free — выбирать исключения из проверок

<b>Изменить назначение</b>
/unmod снимает только роль модератора. Команда <code>/role 123456 moderator</code> заменяет набор стандартных ролей. В /listroles видны назначения и сроки.

Для своего набора команд откройте «Права доступа» → «Свои роли». Пример назначения — <code>/role 123456 Редактор 2ч</code>. Снять роль можно командой <code>/unrole 123456 Редактор</code>.",
        "<b>Group roles</b>

Roles grant access to bot commands. The owner can separately grant Telegram administrator rights with /admin.

Reply with <code>/mod 2h</code> to appoint a moderator for two hours. You can also use an ID, as in <code>/muter 123456</code>.

• /mod manages members and warnings
• /muter limits posting
• /cleaner and /manager remove messages
• /helper identifies a helper without sanction powers
• /cofounder shares management with the owner
• /free exempts a member from selected checks

/unmod removes one assignment. <code>/role 123456 moderator</code> replaces the set of built-in roles. Use /listroles to review current roles and deadlines.

For custom roles, choose Permissions → Custom roles. Try <code>/role 123456 Editor 2h</code> and <code>/unrole 123456 Editor</code>."
    )
}

const BASIC: &str = "<b>Модерация участников</b>

Ответьте на сообщение нарушителя или укажите его ID либо @имя. Срок и причину можно добавить после команды.

<b>Пример</b>
<code>/mute 15м повторная реклама</code>
В ответ на сообщение эта команда запретит его автору писать на 15 минут.

<b>Ограничения</b>
/mute — запретить писать · /unmute — снять мут
/ban — закрыть доступ в группу · /unban — снять бан
/kick — исключить с возможностью вернуться
/rmute и /runmute — запретить или вернуть реакции
/rdel — убрать реакцию участника с выбранного сообщения
/rdelall — убрать его недавние реакции

<b>Предупреждения</b>
/warn — добавить предупреждение, например <code>/warn 1д флуд</code>
/unwarn — снять последнее
/warns — открыть карточку и изменить счётчик
/ammoniti — посмотреть, у кого есть предупреждения
/mutelist и /banlist — проверить действующие ограничения

Чтобы сразу удалить сообщение нарушителя, ответьте на него командой /delwarn, /delmute, /delkick или /delban.

<b>Несколько участников</b>
/mban, /mmute, /mkick, /munban и /munmute принимают до 20 адресатов. Например, <code>/mmute 123456, @user | 15м флуд</code>. Перед применением появится список для проверки.

<b>Карточки</b>
/info — профиль и действия с участником
/infopvt — тот же профиль в личном чате
/me — ваши данные в этой группе
/staff — команда группы";

const BASIC_EN: &str = "<b>Member moderation</b>

Reply to a member’s message or give their ID or @username. For example, reply with <code>/mute 15m repeated ads</code> to restrict posting for 15 minutes.

<b>Restrictions</b>
/mute and /unmute control posting.
/ban prevents a member from rejoining. /unban lifts the ban.
/kick removes a member who may join again.
/rmute and /runmute control reactions.
/rdel removes a member’s reaction from the message you replied to. /rdelall removes their recent reactions.

<b>Warnings</b>
/warn adds a warning. Try <code>/warn 1d flooding</code>.
/unwarn removes the latest warning.
/warns opens a member’s warning controls.
/ammoniti lists members with warnings.
/mutelist and /banlist show current restrictions.

To delete the original too, reply with /delwarn, /delmute, /delkick or /delban.

<b>Multiple members</b>
/mban, /mmute, /mkick, /munban and /munmute accept up to 20 targets. Try <code>/mmute 123456, @user | 15m flooding</code>. Check the list before confirming.

<b>Profiles</b>
/info opens a member’s profile. /infopvt sends it privately.
/me shows your details. /staff lists the group team.";

const ADVANCED: &str = "<b>Сообщения и порядок в чате</b>

<b>Очистка</b>
/del — удалить сообщение, на которое вы ответили
/log — сохранить копию в канале событий
/logdel — сохранить копию и удалить оригинал
/multidel 20 — выбрать последние 20 сообщений
/delall и /delallgo — отметить начало и конец диапазона
/purge — очистить чат от выбранного сообщения до команды

<b>Жалобы</b>
Ответьте командой /report на сообщение, которое стоит проверить. Если подключён чат модераторов, администратор может запросить помощь через <code>/intervention нужна проверка</code>.

<b>Фильтры</b>
/antiflood — настроить защиту от частых сообщений
/badd и /bdel — изменить первый список запрещённых слов
/b2add и /b2del — изменить второй список
/block и /unblock — заблокировать или разрешить GIF, стикер либо набор

<b>Ответы бота</b>
Создайте команду <code>/personal адрес = Встречаемся у входа</code>. Вызовите её через /адрес или #адрес. Для ответа на фразу отправьте <code>/reply где встреча = У входа</code>.
/commands — открыть в личке список команд и фраз
/alias — добавить второе имя команде
/unpersonal, /unreply и /unalias — убрать запись

Ответьте на стикер или GIF командой <code>/magic !mute 15м</code>, чтобы привязать действие. /unmagic снимает привязку, /fileid показывает ID файла.

<b>Публикации</b>
/send — написать от имени бота. Для защиты от пересылки добавьте <code>&lt;protected&gt;</code> перед текстом.
/multisend — подготовить рассылку в личке и выбрать группы
/translate en — перевести текст или подпись в ответе на сообщение";

const ADVANCED_EN: &str = "<b>Messages and chat cleanup</b>

<b>Cleanup</b>
/del deletes the message you replied to.
/log saves a copy in the log channel. /logdel also removes the original.
/multidel 20 selects the last 20 messages.
/delall and /delallgo mark a range. /purge clears messages from the one you replied to.

<b>Reports</b>
Reply with /report to flag a message. An administrator can use <code>/intervention please review</code> to ask the linked staff chat for help.

<b>Filters</b>
/antiflood sets the message rate limit.
/badd and /bdel edit the first word list. /b2add and /b2del edit the second.
/block and /unblock manage GIFs, stickers and sticker sets.

<b>Replies</b>
Try <code>/personal address = Meet at the gate</code> (use /address or #address) or <code>/reply where = At the gate</code>.
/commands opens a private list of commands and replies. /alias adds a shortcut.
/unpersonal, /unreply and /unalias remove entries.

Reply to a sticker or GIF with <code>/magic !mute 15m</code> to assign a command. /unmagic removes it. /fileid shows the file ID.

<b>Publishing</b>
/send posts as the bot. Add <code>&lt;protected&gt;</code> to prevent forwarding.
/multisend prepares a post for several groups in private.
/translate en translates the replied-to text or caption.";

const EXPERT: &str = "<b>Инструменты группы</b>

<b>Настройка</b>
/settings — настроить группу в чате или в личке
/pvtconfig — сразу открыть настройки в личке
/reload — обновить список администраторов
/status — проверить права бота и подключение проверок
/ownedgroups — показать в личке группы, где вы владелец
/lang — выбрать язык
/whosettings — определить, кто меняет настройки
/admin и /unadmin — дать или снять права администратора Telegram с подтверждением владельца
/backup и /restore — сохранить или перенести настройки
/blacklist — управлять общими чёрными списками в личке

<b>Вход в группу</b>
/rules — показать правила
/link — получить ссылку или создать приглашение
/unlink — отозвать приглашение, созданное ботом
<code>/protection 1ч</code> — усилить проверку новичков на час
/unprotection — закончить усиленную проверку
<code>/silence 15м</code> — включить тишину на 15 минут
/unsilence — снова разрешить переписку

<b>Темы и закрепы</b>
/topic_default, /topic_welcome и /topic_captcha — выбрать темы для уведомлений, приветствий и капчи
/pin — закрепить сообщение или новый текст
/npin и /spin — опубликовать новый закреп с уведомлением или без звука
/pinned — найти последний закреп
/editpin, /repin и /delpin — изменить, повторить или удалить закреп
/unpin и /unpinall — снять один или все закрепы

<b>Статистика</b>
/list — участники и число сообщений
<code>/inactives 30</code> — кто не писал 30 дней
/top10 — рейтинг активности
/graphic 14 — график за две недели
/trend — численность сейчас и изменения за 1, 7 и 10 дней
/views — счётчик просмотров через канал событий
<code>/views 7</code> — активность за неделю
/chatid и /geturl — ID чата и ссылка на сообщение

<b>Игры</b>
/game — сыграть вдвоём · /dice — бросить кубики
/slot — запустить автомат Telegram
/lotteria — выбрать случайного участника";

const EXPERT_EN: &str = "<b>Group tools</b>

<b>Setup</b>
/settings opens group settings here or in private. /pvtconfig goes straight to private settings.
/reload refreshes the admin list. /lang changes the language.
/status checks my permissions and connections. /ownedgroups lists the groups you own in private.
/whosettings controls who can edit settings.
/admin and /unadmin change Telegram admin rights after the owner confirms.
/backup and /restore transfer settings. /blacklist manages shared lists in private.

<b>Joining</b>
/rules shows the rules. /link shows or creates an invitation. /unlink revokes a bot-created invite.
<code>/protection 1h</code> strengthens checks for an hour. /unprotection stops them early.
<code>/silence 15m</code> quiets the chat for 15 minutes. /unsilence restores posting.

<b>Topics and pins</b>
/topic_default, /topic_welcome and /topic_captcha set destinations for notices, welcomes and challenges.
/pin pins a message. /npin and /spin publish a new pin with or without a notification.
/pinned finds the latest pin. /editpin, /repin and /delpin edit, repeat or delete it.
/unpin and /unpinall remove pins.

<b>Activity</b>
/list shows members and message counts. <code>/inactives 30</code> finds members who have been quiet for 30 days.
/top10 ranks speakers. /graphic 14 charts two weeks. /trend shows membership changes over 1, 7 and 10 days.
/views adds a native view counter through your log channel. <code>/views 7</code> shows weekly activity.
/chatid and /geturl give the chat ID and a message link.

<b>Games</b>
/game starts a match. /dice rolls dice. /slot spins Telegram’s slot machine. /lotteria picks a member.";

pub fn help(page: &str) -> Value {
    let l = Lang(page.ends_with("_en"));
    let page = page.strip_suffix("_en").unwrap_or(page);
    let home = || l.go("‹ Главное меню", "‹ Main menu", "home");
    let back = || l.go("‹ К разделам", "‹ All topics", "main");
    let text = match page {
        "support"=>return screen(l.pick(
            "<b>Помощь с настройкой</b>\n\nЕсли команда не сработала, отправьте /status в группе. Я пришлю в личку список прав. После изменения прав отправьте /reload. Для проверки входа откройте инструкцию по капче и стражу.\n\n<b>Нашли ошибку?</b>\nВ описании укажите команду и что произошло. Обращения на GitHub открыты всем. Уберите из примеров токены, личные сообщения и ссылки на закрытые чаты.",
            "<b>Setup help</b>\n\nIf a command fails, send /status in the group. I’ll send my permissions in private. Use /reload after changing permissions. For problems with new members, see the guide to join checks.\n\n<b>Found a bug?</b>\nInclude the command and what happened. GitHub issues are public. Remove tokens, private messages and invite links."),
            vec![
                vec![l.go("🛠 Права бота","🛠 Bot permissions","rights_help"),l.go("🛡 Проверка входа","🛡 Join checks","admission_help")],
                vec![l.go("📖 Все команды","📖 Commands","main"),button(l.pick("⚙️ Мои группы","⚙️ My groups"),"h:groups.0")],
                vec![link(l.pick("Сообщить об ошибке на GitHub","Report a bug on GitHub"),"https://github.com/qorkq/tgmoder/issues/new")],
                vec![home()]
            ]),
        "admission_help"=>l.pick(
            "<b>Когда проверять новичков</b>\n\n<b>До входа</b>\nВ разделе «Бот-страж» выберите правила, капчу или оба этапа. Дайте мне право приглашать участников. Для проверки в мини-приложении назначьте меня стражем в Telegram. Для обычных заявок задание можно отправить в личку.\n\n<b>После входа</b>\nВ разделе «Капча» задайте задание, срок и действие при ошибке. Здесь мне нужно право ограничивать участников.\n\nНажмите «Проверить на себе», чтобы пройти задание без последствий. Для входа по заявке создайте ссылку командой <code>/link 1д заявка</code>.",
            "<b>When to check new members</b>\n\n<b>Before joining</b>\nIn Guard bot choose rules, a challenge, or both. Grant invite permission. Assign me as the group guard in Telegram to use the Mini App. Ordinary requests can be checked in private messages.\n\n<b>After joining</b>\nIn Captcha select a challenge, time limit and action on failure. I need permission to restrict members.\n\nTry a check on yourself first. To create a request-only link, send <code>/link 1d request</code>."),
        "rights_help"=>l.pick(
            "<b>Какие права мне нужны</b>\n\nОткройте список администраторов группы и выберите меня. Дайте права для тех функций, которыми будете пользоваться.\n\n• Удалять сообщения — фильтры и очистка чата.\n• Блокировать участников — мут, бан и капча после входа.\n• Приглашать участников — заявки и ссылки.\n• Закреплять сообщения — управление закрепами.\n• Назначать администраторов — команды владельца /admin и /unadmin.\n\nСохраните изменения и отправьте /reload в группе.",
            "<b>Which permissions do I need?</b>\n\nOpen your group’s administrator list, select me and grant the rights you need.\n\n• Delete messages for filtering and cleanup.\n• Restrict members for mutes, bans and group captcha.\n• Invite users for links and join requests.\n• Pin messages for pin management.\n• Promote members for the owner’s /admin and /unadmin commands.\n\nSave the changes and send /reload in the group."),
        "languages" => return screen("Язык бота · Bot language", vec![vec![button("Русский","h:home"),button("English","h:home_en")]]),
        "pro" => return screen(l.pick("<b>Команда модераторов</b>\n\nВыберите, кто будет разбирать жалобы и какие команды доверить каждому участнику.", "<b>Moderation team</b>\n\nChoose where reports go and which commands each person can use."), vec![
            vec![l.go("📨 Куда приходят жалобы","📨 Routing reports","team")],
            vec![l.go("🗝 Роли и доступ","🗝 Roles and access","roles")],vec![back()]
        ]),
        "basic"=>l.pick(BASIC,BASIC_EN),
        "advanced"=>l.pick(ADVANCED,ADVANCED_EN),
        "expert"=>l.pick(EXPERT,EXPERT_EN),
        "team" => l.pick(
            "<b>Чат для жалоб</b>\n\n1. Добавьте меня в закрытый чат модераторов и разрешите отправку сообщений.\n2. Узнайте ID этого чата через /chatid.\n3. В основной группе откройте /settings → «Жалобы» → «Чат модераторов». Введите полученный ID и включите приём жалоб.\n\nУчастник сможет ответить на сообщение командой /report или упомянуть @admin. Администратор может добавить пояснение через <code>/intervention нужна помощь</code>.",
            "<b>Routing reports</b>\n\nAdd me to a private staff group and allow posting there. Run /chatid there. In the moderated group open /settings → Reports → Staff chat, enter that ID and enable reports.\n\nMembers can reply with /report or mention @admin. Administrators can add context with <code>/intervention please help</code>."
        ),
        "roles" => roles(l),
        "info" => l.pick(
            "<b>Как я работаю</b>\n\nУ каждой группы свои фильтры, роли и правила входа. Администраторы меняют их через /settings.\n\nЯ храню настройки, предупреждения и данные участников, которые нужны для модерации и статистики. Если администратор включил журнал, в него могут попадать копии сообщений.\n\nВ профиле /me можно посмотреть свои данные. Чтобы пожаловаться на сообщение, ответьте на него командой /report.",
            "<b>How I work</b>\n\nEach group has separate filters, roles and join checks. Administrators configure them with /settings.\n\nI store group settings, warnings and member data for moderation and activity reports. If logging is enabled, copies of messages may go to the log channel.\n\nUse /me for your profile. Reply with /report to flag a message."),
        "clone" => l.pick(
            "<b>Запуск своего бота</b>\n\n1. Отправьте /newbot в @BotFather и выберите имя.\n2. Откройте исходный код и следуйте инструкции в README.\n3. Сохраните токен на своём сервере и запустите бота.\n4. Назначьте нового бота администратором группы и отправьте /settings.\n\nТокен даёт полный доступ к боту. Храните его на сервере и не публикуйте в чатах.",
            "<b>Run your own bot</b>\n\n1. Send /newbot to @BotFather and choose a name.\n2. Open the source code below and follow the README.\n3. Store the token on your server and start your bot.\n4. Promote the bot in your group and send /settings.\n\nKeep the token private. Anyone with it can control your bot."
        ),
        _ => return screen(l.pick("<b>Справочник команд</b>\n\nВыберите задачу. В каждом разделе есть готовые примеры.\n\nЧтобы открыть настройки конкретной группы, отправьте в ней /settings.", "<b>Command guide</b>\n\nChoose a topic for commands and examples. To change one group’s settings, send /settings there."), vec![
            vec![l.go("🛡 Модерация","🛡 Moderation","basic"),l.go("💬 Сообщения","💬 Messages","advanced")],
            vec![l.go("⚙️ Инструменты группы","⚙️ Group tools","expert"),l.go("👥 Команда","👥 Team","pro")],
            vec![l.go("🛠 Права бота","🛠 Bot permissions","rights_help"),l.go("🚪 Вход в группу","🚪 Join checks","admission_help")],
            vec![l.go("🧩 Запустить своего бота","🧩 Run your own bot","clone")],
            vec![home()]
        ])
    };
    let mut rows = vec![];
    if page == "clone" {
        rows.push(vec![
            link("BotFather", "https://t.me/BotFather"),
            link(
                l.pick("Исходный код", "Source code"),
                "https://github.com/qorkq/tgmoder",
            ),
        ]);
    }
    rows.push(vec![match page {
        "rights_help" | "admission_help" => l.go("‹ К помощи", "‹ Setup help", "support"),
        "roles" | "team" => l.go("‹ Команда", "‹ Team", "pro"),
        "info" => home(),
        _ => back(),
    }]);
    let mut view = screen(text, rows);
    view["link_preview_options"] = json!({"is_disabled":true});
    view
}
