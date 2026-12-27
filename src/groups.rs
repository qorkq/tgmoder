//! The private directory only stores candidate IDs. Never display a title or a
//! settings page before checking the user's current permissions with Telegram.
use crate::app::{App, num, text};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
const PAGE: i64 = 6;

fn key(user: i64) -> String {
    format!("pick-group:{user}")
}

impl App {
    pub(crate) async fn reload_group(&self, ctx: &crate::app::Context<'_>) -> Result<()> {
        if !ctx.allowed("reload") {
            ctx.send("У вас нет прав на эту команду.", json!({}))
                .await?;
            return Ok(());
        }
        ctx.require_authority("reload").await?;
        let group = ctx.group();
        let roster = self
            .api
            .call("getChatAdministrators", json!({"chat_id":group}))
            .await?;
        let admins = roster
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Список администраторов недоступен."))?;
        self.store.refresh_admins(group, admins, ctx.now)?;
        self.track_population(group, ctx.now)?;
        // Reinitialize just this group, using the same routine as startup.
        // Never restart the process or move other groups' deadlines.
        self.schedule_repeats(group, &self.config(group)?, ctx.now)?;
        ctx.send(
            "✅ Список администраторов и расписание группы обновлены.",
            json!({}),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn my_groups(&self, user: i64, page: i64, now: i64) -> Result<Value> {
        self.group_directory(user, page, now, false).await
    }

    pub(crate) async fn group_directory(
        &self,
        user: i64,
        page: i64,
        now: i64,
        owned: bool,
    ) -> Result<Value> {
        ensure!(
            user > 0 && (0..=100_000).contains(&page),
            "Откройте /settings заново."
        );
        let en = self.store.get(&format!("language:{user}"), now)? == "en";
        let ids = self.store.management_groups(user, PAGE + 1, page * PAGE)?;
        let mut rows = Vec::<Vec<Value>>::new();
        for chat in ids.iter().take(PAGE as usize) {
            let Ok((group, member)) = self.panel_access(*chat, user).await else {
                continue;
            };
            if owned && member["status"] != "creator" {
                continue;
            }
            let title = text(&group["title"])
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let title = if title.is_empty() {
                chat.to_string()
            } else {
                title.chars().take(55).collect()
            };
            rows.push(vec![
                json!({"text":title,"callback_data":format!("s:{chat}:main")}),
                json!({"text":if en {"🩺 Check"}else{"🩺 Проверить"},"callback_data":format!("s:{chat}:diagnostics")}),
            ]);
        }
        let body = if owned {
            match (en, rows.is_empty()) {
                (false, false) => {
                    "<b>Мои группы · владелец</b>\n\nTelegram подтвердил, что вы владелец этих групп. Нажмите на название, чтобы открыть настройки, или на «Проверить», чтобы увидеть права бота."
                }
                (false, true) => {
                    "<b>Мои группы · владелец</b>\n\nНа этой странице нет групп, где Telegram подтвердил ваши права владельца. Чтобы добавить группу в список, отправьте в ней /reload."
                }
                (true, false) => {
                    "<b>Groups I own</b>\n\nTelegram confirmed that you own these groups. Tap a group to open its settings or Check to see my permissions."
                }
                (true, true) => {
                    "<b>Groups I own</b>\n\nNo verified groups on this page. Send /reload in a group you own to add it to the list."
                }
            }
        } else {
            match (en, rows.is_empty()) {
                (false, true) => {
                    "<b>Мои группы</b>\n\nЗдесь появятся чаты, в которых вы можете менять настройки.\n\nДобавьте меня в группу и назначьте администратором. Если я уже там, отправьте в группе /reload и снова откройте /settings. Можно также выбрать чат вручную."
                }
                (false, false) => {
                    "<b>Мои группы</b>\n\nВыберите чат, чтобы открыть настройки. Кнопка «Проверить» покажет мои права и доступные проверки.\n\n<i>Не хватает группы? Отправьте в ней /reload или выберите её вручную.</i>"
                }
                (true, true) => {
                    "<b>My groups</b>\n\nGroups you can manage will appear here.\n\nAdd me as an administrator. If I’m already in the group, send /reload there and reopen /settings. You can also select a group manually."
                }
                (true, false) => {
                    "<b>My groups</b>\n\nChoose a chat to open its settings. Tap Check to see my permissions and available checks.\n\n<i>Missing a group? Send /reload there or select it manually.</i>"
                }
            }
        };
        let directory = if owned { "owned" } else { "groups" };
        let mut nav = Vec::new();
        if page > 0 {
            nav.push(json!({"text":"‹","callback_data":format!("h:{directory}.{}",page-1)}));
        }
        if ids.len() > PAGE as usize {
            nav.push(json!({"text":"›","callback_data":format!("h:{directory}.{}",page+1)}));
        }
        if !nav.is_empty() {
            rows.push(nav);
        }
        rows.push(vec![if owned {
            json!({"text":if en{"All my groups"}else{"Все мои группы"},"callback_data":"h:groups.0"})
        }else{
            json!({"text":if en{"Groups I own"}else{"Где я владелец"},"callback_data":"h:owned.0"})
        }]);
        rows.push(vec![json!({"text":if en{"🔎 Choose a group"}else{"🔎 Выбрать группу"},"callback_data":"h:pick_group"})]);
        rows.push(vec![json!({"text":if en{"🔙 Back"}else{"🔙 Назад"},"callback_data":if en{"h:home_en"}else{"h:home"}})]);
        Ok(json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}}))
    }

    pub(crate) async fn pick_group(&self, user: i64, now: i64) -> Result<()> {
        let request = rand::random::<i32>();
        let en = self.store.get(&format!("language:{user}"), now)? == "en";
        let row = json!({"text":if en{"👥 Select a group"}else{"👥 Выбрать группу"},"request_chat":{"request_id":request,
            "chat_is_channel":false,"bot_is_member":true}});
        let msg = if en {
            "Choose one of the groups you manage. Telegram will only share the group ID with me."
        } else {
            "Выберите группу, которой вы управляете. Telegram передаст мне только её идентификатор."
        };
        self.store.put(&key(user), &json!(request), now + 300)?;
        self.api
            .send(
                user,
                json!({"text":msg,"reply_markup":{"keyboard":[[row],[{"text":"/cancel"}]],
            "resize_keyboard":true,"one_time_keyboard":true}}),
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn selected_group(&self, m: &Value, now: i64) -> Result<bool> {
        let uid = num(&m["from"]["id"]);
        let shared = &m["chat_shared"];
        let cancel = matches!(text(&m["text"]), "/cancel" | "/отмена");
        if !shared.is_object() && !cancel {
            return Ok(false);
        }
        let k = key(uid);
        let request = self.store.get(&k, now)?;
        if !request.is_i64() || (!cancel && shared["request_id"] != request) {
            return Ok(shared.is_object());
        }
        if !self.store.consume_preview(&k, &request, now)? {
            return Ok(true);
        }
        let en = self.store.get(&format!("language:{uid}"), now)? == "en";
        let msg = match (en, cancel) {
            (true, true) => "Selection cancelled.",
            (false, true) => "Выбор отменён.",
            (true, false) => "Checking your permissions…",
            (false, false) => "Проверяю права…",
        };
        self.api
            .send(
                uid,
                json!({"text":msg,"reply_markup":{"remove_keyboard":true}}),
            )
            .await?;
        if !cancel {
            self.private_panel(uid, num(&shared["chat_id"]), now)
                .await?;
        }
        Ok(true)
    }
}
