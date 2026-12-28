//! Demonstrate the production receipt and controls without creating a member
//! ticket, choosing a live target or running a moderation command.
use super::*;
use crate::moderation::{action_label, notice_details, receipt_title};
use tgmoderator::settings::{human_duration, penalty_example};

fn manual(action: &str) -> Value {
    let (seconds, reason) = match action {
        "mute" => (900, "Повторная реклама"),
        "ban" => (0, "Рассылка спама"),
        "kick" => (0, "Нарушение правил"),
        _ => (86400, "Флуд"),
    };
    json!({"seconds":seconds,"reason":reason})
}

impl Context<'_> {
    pub(crate) fn example_receipt(&self, key: &str) -> Result<Value> {
        let Some((action, scope)) = key.split_once(':') else {
            bail!(STALE)
        };
        ensure!(
            matches!(action, "mute" | "ban" | "kick" | "warn" | "limit"),
            "{STALE}"
        );
        let at_limit = action == "limit";
        let action = if at_limit { "warn" } else { action };
        let cfg = self.config;
        let group = self.group();
        let en = cfg["lang"] == "en";
        let tr = |ru: &'static str, other: &'static str| if en { other } else { ru };
        let (policy, hidden, timer, back) = match scope {
            "manual" => (
                manual(action),
                cfg["manualSilent"] == true,
                "manualNoticeAfter",
                "delete_manual".to_owned(),
            ),
            "automatic" => {
                let mut policy = manual(action);
                policy["seconds"] = cfg[if action == "warn" {
                    "autoWarnDuration"
                } else {
                    "duration"
                }]
                .clone();
                (
                    policy,
                    cfg["silent"] == true,
                    "autoNoticeAfter",
                    "delete_automatic".to_owned(),
                )
            }
            scope => {
                let policy =
                    penalty_example(cfg, scope, action).ok_or_else(|| anyhow::anyhow!(STALE))?;
                let hidden = policy["silent"] == true;
                (
                    policy,
                    hidden,
                    "autoNoticeAfter",
                    format!("penalty:{scope}"),
                )
            }
        };
        let limit = num(&cfg["warnLimit"]).max(1);
        let count = if at_limit { limit } else { 1 };
        let who = tr(
            "Участник для примера [<code>ID</code>]",
            "Sample member [<code>ID</code>]",
        );
        let mut body = receipt_title(action, who, count, limit);
        let mut effect = action;
        let mut seconds = num(&policy["seconds"]);
        if action == "warn"
            && count >= limit
            && matches!(text(&cfg["warnAction"]), "mute" | "ban" | "kick")
        {
            effect = text(&cfg["warnAction"]);
            seconds = num(&cfg["warnDuration"]);
            body.push_str(&format!(
                "\n\nЛимит достигнут. <b>{}</b>",
                action_label(effect)
            ));
        }
        let deadline = matches!(effect, "mute" | "ban" | "warn").then_some(if seconds > 0 {
            self.now + seconds
        } else {
            0
        });
        notice_details(&mut body, deadline, cfg, text(&policy["reason"]));
        let card = self.notice_card(Notice {
            target: 0,
            body,
            incomplete: false,
            state: json!({"action":effect}),
        })?;
        let mut rows:Vec<Vec<Value>>=card.rows.into_iter().map(|row|{
            row.into_iter().map(|b|json!({"text":b["text"],"callback_data":format!("demo:{group}:notice")})).collect()
        }).collect();
        let mut notes = tr(
            "Это пример. Права и предупреждения участников не меняются.",
            "This example does not change permissions or warnings.",
        )
        .to_owned();
        if let Err(e) =
            crate::moderation::check_group_action(text(&self.chat["type"]), effect, seconds)
        {
            notes.push_str(&format!("\n{e}"));
        }
        if hidden {
            notes.push_str(tr(
                "\nОтветы в группе отключены.",
                "\nGroup replies are disabled.",
            ));
        } else if scope == "subscription" && effect == "mute" && cfg["subscriptionSelf"] == true {
            rows.push(vec![json!({"text":"✅ Проверить подписку","callback_data":format!("demo:{group}:notice")})]);
            notes.push_str(tr(
                "\nВ группе также будут инструкции по подписке.",
                "\nThe group reply also includes subscription instructions.",
            ));
        } else if num(&cfg[timer]) > 0 {
            let time = human_duration(num(&cfg[timer]), en);
            notes.push_str(&format!(
                "\n{} {time}.",
                tr("Бот уберёт ответ через", "This reply would disappear after")
            ));
        }
        let go = |title: &str, k: &str| {
            let mut item =
                json!({"text":title,"callback_data":format!("s:{group}:ex:{k}:{scope}")});
            if (at_limit && k == "limit") || (!at_limit && k == action) {
                item["style"] = json!("primary");
            }
            item
        };
        rows.push(vec![
            go(tr("Мут", "Mute"), "mute"),
            go(tr("Бан", "Ban"), "ban"),
            go(tr("Исключение", "Kick"), "kick"),
        ]);
        rows.push(vec![
            go(tr("Предупреждение", "Warning"), "warn"),
            go(tr("Лимит достигнут", "At the limit"), "limit"),
        ]);
        rows.push(vec![
            json!({"text":tr("🔙 Назад","🔙 Back"),"callback_data":format!("s:{group}:{back}")}),
        ]);
        ensure!(
            rows.iter()
                .flatten()
                .all(|b| text(&b["callback_data"]).len() <= 64),
            "{STALE}"
        );
        Ok(
            json!({"text":format!("🧪 <i>{notes}</i>\n\n{}",card.body),"parse_mode":"HTML",
            "link_preview_options":{"is_disabled":true},"reply_markup":{"inline_keyboard":rows}}),
        )
    }
}
