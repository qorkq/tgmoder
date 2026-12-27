//! Temporary group-wide settings. Absolute deadlines are checked at the point
//! of use, so restarts and missed timer ticks cannot leave restrictions active.
use crate::{
    app::{App, Context, num, text},
    moderation::timestamp,
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use tgmoderator::commands;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Silence,
    Protection,
}

impl Mode {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "silence" | "unsilence" => Some(Self::Silence),
            "protection" | "unprotection" => Some(Self::Protection),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Silence => "silenceUntil",
            Self::Protection => "protectionUntil",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Silence => "silence",
            Self::Protection => "protection",
        }
    }

    fn title(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Silence, false) => "🤫 Полная тишина",
            (Self::Silence, true) => "🤫 Global silence",
            (Self::Protection, false) => "🛡 Защита от массового входа",
            (Self::Protection, true) => "🛡 Raid protection",
        }
    }

    fn active(self, config: &Value, now: i64) -> bool {
        let until = num(&config[self.key()]);
        until == -1 || until > now
    }

    fn describe(self, cfg: &Value, now: i64) -> String {
        let en = cfg["lang"] == "en";
        let mut line = format!("<b>{}</b>\n", self.title(en));
        if !self.active(cfg, now) {
            line.push_str(if en {
                "❌ Disabled"
            } else {
                "❌ Выключена"
            });
        } else {
            let until = num(&cfg[self.key()]);
            if until > 0 {
                line.push_str(if en {
                    "✅ Enabled until "
                } else {
                    "✅ Включена до "
                });
                line.push_str(&timestamp(until, cfg));
            } else {
                line.push_str(if en {
                    "✅ Enabled until turned off"
                } else {
                    "✅ Включена до ручного отключения"
                });
            }
        }
        line
    }

    fn panel(self, group: i64, cfg: &Value, now: i64) -> Value {
        let en = cfg["lang"] == "en";
        let tr = |ru: &'static str, eng: &'static str| if en { eng } else { ru };
        let mut body = self.describe(cfg, now);
        let (page, notice) = match self {
            Self::Silence => (
                "delete",
                tr(
                    "Бот удаляет сообщения обычных участников, включая отредактированные. Администраторы, команда группы и участники с /free могут продолжать писать.\n\nДля ежедневного расписания откройте «Ночной режим».",
                    "The bot deletes regular members’ messages, including edits. Staff and users with /free can still post. For a daily schedule, use Night mode.",
                ),
            ),
            Self::Protection => (
                "block",
                tr(
                    "Бот проверяет новых участников, блокирует массовый вход и не разрешает добавлять ботов без участия администратора. Если в группе нет капчи, новичкам нужно решить пример.\n\nПосле отключения снова действуют обычные настройки.",
                    "Check new members, block mass joins and prevent non-admins from adding bots. Newcomers solve a math problem unless a captcha is already configured. When protection ends, the regular settings apply again.",
                ),
            ),
        };
        body.push_str("\n\n");
        body.push_str(notice);
        let button = |label: &str, action: &str| json!({"text":label,"callback_data":format!("mode:{group}:{}.{action}", self.command())});
        let mut rows = vec![];
        if self.active(cfg, now) {
            rows.push(json!([button(tr("❌ Выключить", "❌ Disable"), "off")]));
        } else {
            rows.push(json!([button(tr("✅ Включить", "✅ Enable"), "on")]));
        }
        rows.push(json!([
            button(tr("15 минут", "15 minutes"), "900"),
            button(tr("1 час", "1 hour"), "3600"),
            button(tr("1 день", "1 day"), "86400")
        ]));
        if self == Self::Silence {
            rows.push(json!([{"text":tr("🌒 Ночной режим","🌒 Night mode"),"callback_data":format!("s:{group}:night")}]));
        }
        rows.push(
            json!([{"text":tr("🔙 Назад","🔙 Back"),"callback_data":format!("s:{group}:{page}")}]),
        );
        json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
    }
}

pub(crate) fn render(group: i64, cfg: &Value, page: &str, now: i64) -> Option<Value> {
    Some(Mode::parse(page)?.panel(group, cfg, now))
}

pub(crate) fn quiet(cfg: &Value, now: i64) -> bool {
    Mode::Silence.active(cfg, now)
}

pub(crate) fn admission_policy(mut config: Value, now: i64) -> Value {
    if Mode::Protection.active(&config, now) {
        if config["blockBots"] != true {
            config["botPenalty"] = json!("off");
        }
        config["blockBots"] = json!(true);
        if config["lockMass"] != true {
            config["massAction"] = json!("kick");
        }
        config["lockMass"] = json!(true);
        if config["captcha"] != true {
            config["captcha"] = json!(true);
            config["captchaMode"] = json!("math");
            config["captchaAction"] = json!("kick");
        }
        if config["approval"] == "off" && config["botGuard"] != true {
            config["approval"] = json!("auto");
        }
    }
    config
}

impl App {
    pub(crate) fn admission_config(&self, group: i64, now: i64) -> Result<Value> {
        Ok(admission_policy(self.config(group)?, now))
    }

    pub(crate) async fn mode_command(&self, ctx: &Context<'_>, cmd: &Value) -> Result<()> {
        let name = text(&cmd["name"]);
        let mode = Mode::parse(name).ok_or_else(|| anyhow::anyhow!("Неизвестный режим."))?;
        let args = text(&cmd["args"]).trim();
        let period = if name.starts_with("un") {
            ensure!(args.is_empty(), "Для отключения режима не нужен срок.");
            0
        } else if args.is_empty() || matches!(args, "on" | "навсегда") {
            -1
        } else if matches!(args, "off" | "выкл") {
            0
        } else if let Some(duration) = commands::duration_seconds(args).filter(|n| *n > 0) {
            duration
        } else {
            bail!(
                "Укажите срок от 30 секунд до 365 дней. Например, /{} 15м.",
                mode.command()
            );
        };
        let config = self.set_mode(ctx, mode, period).await?;
        ctx.send(
            &mode.describe(&config, ctx.now),
            json!({"parse_mode":"HTML"}),
        )
        .await?;
        Ok(())
    }

    async fn set_mode(&self, ctx: &Context<'_>, mode: Mode, seconds: i64) -> Result<Value> {
        ctx.require_authority(mode.command()).await?;
        if seconds != 0 {
            let live = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":ctx.group(),"user_id":self.bot["id"]}),
                )
                .await?;
            ensure!(
                live["user"]["id"] == self.bot["id"] && live["status"] == "administrator",
                "Назначьте бота администратором группы."
            );
            if mode == Mode::Silence {
                ensure!(
                    live["can_delete_messages"] == true,
                    "Дайте боту право удалять сообщения."
                );
            } else {
                ensure!(
                    ctx.chat["type"] == "supergroup" && live["can_restrict_members"] == true,
                    "Для защиты нужна супергруппа. Дайте боту право ограничивать участников."
                );
            }
        }
        let mut cfg = self.config(ctx.group())?;
        let until = if seconds > 0 {
            ctx.now + seconds
        } else {
            seconds
        };
        cfg[mode.key()] = json!(until);
        self.store.save(ctx.group(), &cfg, ctx.now)?;
        let action = if until == 0 {
            "выключил"
        } else {
            "включил"
        };
        let period = if until > 0 {
            chrono::DateTime::from_timestamp(until, 0)
                .map(|d| d.format(" до %d.%m.%Y %H:%M UTC").to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        ctx.event(
            crate::audit::Event::Settings,
            &format!(
                "Администратор {} {action} режим «{}»{period}",
                ctx.actor(),
                mode.title(false)
            ),
        )
        .await;
        Ok(cfg)
    }

    pub(crate) async fn mode_callback(
        &self,
        q: &Value,
        chat: &Value,
        key: &str,
        now: i64,
    ) -> Result<String> {
        let Some((name, value)) = key.split_once('.') else {
            bail!("Кнопка устарела.")
        };
        let Some(mode) = Mode::parse(name).filter(|m| m.command() == name) else {
            bail!("Кнопка устарела.")
        };
        let seconds = match value {
            "off" => 0,
            "on" => -1,
            "900" => 900,
            "3600" => 3600,
            "86400" => 86400,
            _ => bail!("Кнопка устарела."),
        };
        let group = num(&chat["id"]);
        let role = self.role(group, num(&q["from"]["id"])).await?;
        let config = self.config(group)?;
        let ctx = self.context(chat, &q["from"], &q["message"], &config, &role, now);
        let next = self.set_mode(&ctx, mode, seconds).await?;
        self.edit(&q["message"], mode.panel(group, &next, now))
            .await?;
        Ok(String::new())
    }
}
