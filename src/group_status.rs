//! A private, read-only snapshot. Never infer group assignment from the
//! bot-wide join query capability, or provider availability from saved keys.
use crate::{
    app::{App, Context, num, text},
    local_models,
    moderation::escape,
    web_config,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::time::Duration;

pub(crate) fn free_access(mut page: Value, en: bool) -> Value {
    let line = if en {
        "This bot has no paid plans. There’s nothing to activate or cancel."
    } else {
        "У бота нет платных тарифов. Подключать или отменять подписку не нужно."
    };
    page["text"] = json!(format!("{line}\n\n{}", text(&page["text"])));
    page
}

async fn models_ready(app: &App) -> Option<bool> {
    let path = local_models::configured()?;
    if app.models.as_ref().is_none_or(|tx| tx.is_closed()) {
        return Some(false);
    }
    Some(
        tokio::time::timeout(Duration::from_secs(2), local_models::request(&path, 0, &[]))
            .await
            .is_ok_and(|r| r.is_ok_and(|v| v["ready"] == true)),
    )
}

impl App {
    pub(crate) async fn send_group_status(&self, ctx: &Context<'_>, name: &str) -> Result<()> {
        if !ctx.allowed(name) {
            ctx.send("Эта команда доступна администраторам группы.", json!({}))
                .await?;
            return Ok(());
        }
        let uid = ctx.actor();
        let chat = self.panel_chat(ctx.group(), uid).await?;
        let mut page = if matches!(name, "groups" | "ownedgroups") {
            self.group_directory(uid, 0, ctx.now, name == "ownedgroups")
                .await?
        } else {
            self.group_status(&chat, ctx.config, uid, ctx.now).await?
        };
        if matches!(name, "pro" | "unpro" | "umh") {
            let en = self.store.get(&format!("language:{uid}"), ctx.now)? == "en";
            page = free_access(page, en);
        }
        page["protect_content"] = json!(true);
        if self.api.send(uid, page).await.is_err() {
            return ctx.ask_to_start().await;
        }
        ctx.sent_privately().await
    }

    pub(crate) async fn group_status(
        &self,
        chat: &Value,
        cfg: &Value,
        uid: i64,
        now: i64,
    ) -> Result<Value> {
        let group = num(&chat["id"]);
        let bot = num(&self.bot["id"]);
        let en = self.store.get(&format!("language:{uid}"), now)? == "en";
        let tr = |ru: &'static str, en_text: &'static str| if en { en_text } else { ru };
        let (rights, models) = tokio::join!(
            self.api
                .call("getChatMember", json!({"chat_id":group,"user_id":bot})),
            models_ready(self)
        );
        let me = rights.unwrap_or_default();
        let known = bot > 0
            && me["user"]["id"] == bot
            && matches!(
                text(&me["status"]),
                "administrator" | "member" | "restricted" | "kicked" | "left"
            );
        let admin = known && me["status"] == "administrator";
        let can = |key: &str| admin && me[key] == true;
        let mut lines = vec![
            format!("🩺 <b>{}</b>", escape(text(&chat["title"]))),
            String::new(),
            format!("<b>{}</b>", tr("Права бота", "Bot permissions")),
        ];
        if !known {
            lines.push(
                tr(
                    "Telegram не подтвердил мои права. Повторите проверку позже.",
                    "I couldn’t verify my permissions with Telegram. Try again later.",
                )
                .into(),
            );
        } else if !admin {
            lines.push(tr("Я не администратор этой группы. Откройте настройки группы в Telegram и назначьте меня администратором.", "I’m not a group administrator. Add me to the administrator list in Telegram.").into());
        } else {
            for (right, ru, english) in [
                (
                    "can_delete_messages",
                    "Удалять сообщения и спам",
                    "Delete messages and spam",
                ),
                (
                    "can_restrict_members",
                    "Ограничивать и исключать участников",
                    "Restrict and remove members",
                ),
                (
                    "can_invite_users",
                    "Создавать ссылки и разбирать заявки",
                    "Create invite links and handle join requests",
                ),
                ("can_pin_messages", "Закреплять сообщения", "Pin messages"),
                (
                    "can_promote_members",
                    "Назначать администраторов",
                    "Promote administrators",
                ),
                ("can_manage_topics", "Управлять темами", "Manage topics"),
            ] {
                if right == "can_manage_topics" && chat["is_forum"] != true {
                    continue;
                }
                let mark = if can(right) { "✅" } else { "➖" };
                lines.push(format!("{mark} {}", tr(ru, english)));
            }
            lines.push(String::new());
            lines.push(tr("<i>В Telegram откройте «Администраторы» и выберите меня. Дайте только те права, которые нужны вашей группе.</i>","<i>Open Administrators in Telegram and select me. Grant only the permissions your group needs.</i>").to_owned());
        }
        let mut issues = Vec::new();
        if chat["type"] == "group" {
            issues.push(tr(
                "Мут и временный бан работают только в супергруппе.",
                "Mutes and temporary bans require a supergroup.",
            ));
        }
        if known {
            if cfg["captcha"] == true && !can("can_restrict_members") {
                issues.push(tr(
                    "Чтобы новички не писали до прохождения капчи, разрешите мне ограничивать участников.",
                    "To mute new members during captcha, let me restrict members.",
                ));
            }
            if (cfg["botGuard"] == true
                || matches!(text(&cfg["approval"]), "auto" | "decline" | "captcha"))
                && !can("can_invite_users")
            {
                issues.push(tr("Чтобы я мог принимать или отклонять заявки, разрешите мне приглашать участников.", "Let me invite users so I can approve or decline join requests."));
            }
            if num(&cfg["deleteAfter"]) > 0 && !can("can_delete_messages") {
                issues.push(tr(
                    "Для очистки по таймеру нужно право удалять сообщения.",
                    "Timed cleanup requires permission to delete messages.",
                ));
            }
        }
        if cfg["scanMedia"] == true && models != Some(true) {
            issues.push(tr(
                "Проверка медиа включена, но обработчик не ответил.",
                "Media checks are enabled but the worker is unavailable.",
            ));
        }
        if !issues.is_empty() {
            lines.push(format!(
                "\n<b>{}</b>",
                tr("Что мешает работе", "What needs attention")
            ));
            lines.extend(issues.iter().map(|s| format!("• {s}")));
        }
        lines.push(format!("\n<b>{}</b>", tr("Подключения", "Connections")));
        let worker = match models {
            Some(true) => tr("на связи", "online"),
            Some(false) => tr("не отвечает", "unavailable"),
            None => tr("не настроен", "not configured"),
        };
        lines.push(format!(
            "{} — {worker}",
            tr(
                "Локальный обработчик медиа и переводов",
                "Local media and translation worker"
            )
        ));
        let configured = |ok| {
            if ok {
                tr("да", "yes")
            } else {
                tr("нет", "no")
            }
        };
        lines.push(format!(
            "{} — {}",
            tr("Поддержка запросов стража", "Join query support"),
            configured(self.bot["supports_join_request_queries"] == true)
        ));
        lines.push(format!(
            "{} — {}",
            tr(
                "Адрес и ключи Cloudflare Turnstile",
                "Cloudflare Turnstile URL and keys"
            ),
            configured(web_config::missing("turnstile").is_none())
        ));
        lines.push(tr("<i>Назначение стража проверяйте в настройках группы. Подробности и история заявок доступны ниже.</i>", "<i>Check guard assignment in your group settings. See diagnostics below for recent requests.</i>").into());
        let button = |label: &str, key: &str| json!({"text":label,"callback_data":format!("s:{group}:{key}")});
        Ok(
            json!({"text":lines.join("\n"),"parse_mode":"HTML","reply_markup":{"inline_keyboard":[
                [button(tr("🔄 Проверить ещё раз","🔄 Check again"),"diagnostics")],
                [button(tr("🛡 Проверить стража","🛡 Guard diagnostics"),"guard_diagnostics")],
                [button(tr("⚙️ Настройки группы","⚙️ Group settings"),"main")],
                [{"text":tr("‹ Мои группы","‹ My groups"),"callback_data":"h:groups.0"}]
            ]}}),
        )
    }
}
