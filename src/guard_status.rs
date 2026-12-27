//! Capability switches belong to the bot. Group assignments and the local
//! admission policy are separate decisions made in each administered chat.
use crate::moderation::timestamp;
use crate::{
    api::Api,
    app::{App, num, text},
    web_config,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::storage::AdmissionEvent as Metric;

pub(crate) async fn enable(api: &Api, me: &Value, requested: bool) -> Result<Value> {
    if !requested || me["supports_join_request_queries"] == true {
        return Ok(me.clone());
    }
    ensure!(
        api.call(
            "setMySettings",
            json!({"supports_join_request_queries":true})
        )
        .await?
            == true,
        "Telegram не принял настройку проверки заявок."
    );
    let fresh = api.call("getMe", json!({})).await?;
    ensure!(
        me["id"].is_i64()
            && fresh["id"] == me["id"]
            && fresh["supports_join_request_queries"] == true,
        "Telegram не подтвердил поддержку запросов на вступление."
    );
    Ok(fresh)
}

fn flag(enabled: bool) -> &'static str {
    if enabled { "✅" } else { "❌" }
}

impl App {
    pub(crate) fn guard_stats(&self, group: i64, now: i64, days: i64) -> Result<Value> {
        use Metric::*;
        let stats = self.store.admission_stats(group, now, days)?;
        let n = |kind| stats.count(kind);
        let label = match days {
            1 => "сегодня",
            7 => "за 7 дней",
            _ => "за 30 дней",
        };
        let text = format!(
            "📊 <b>Проверки и заявки {label}</b>\n\n<b>Заявки на вступление</b>\n├ Запросы стражу — {}\n├ Обычные заявки — {}\n└ Пришли слишком поздно — {}\n\n<b>Где началась проверка</b>\n├ Мини-приложение стража — {}\n├ Личные сообщения — {}\n└ Группа — {}\n\n<b>Результаты проверок</b>\n├ Пройдены — {}\n├ Неверный ответ или отказ — {}\n├ Время истекло — {}\n└ Прерваны при отправке ответа — {}\n\n<b>Решения по заявкам</b>\n├ Одобрено — {}\n├ Отклонено — {}\n└ Оставлено администраторам — {}\n\nОшибок при обработке — {}\n\n<i>Дни считаются по UTC. Заявка может попасть в очередь, а затем получить одобрение. Правила и капча вместе считаются одной проверкой. Пробы администраторов не учитываются.</i>",
            n(Native),
            n(Ordinary),
            n(Late),
            n(Web),
            n(Private),
            n(Group),
            n(Passed),
            n(Wrong),
            n(Expired),
            n(Interrupted),
            n(Approved),
            n(Declined),
            n(Queued),
            n(Error)
        );
        let period = |d: i64, name: &str| json!({"text":if d==days{format!("✓ {name}")}else{name.to_owned()},"callback_data":format!("s:{group}:guard_stats.{d}")});
        Ok(
            json!({"text":text,"parse_mode":"HTML","reply_markup":{"inline_keyboard":[
                [period(1,"Сегодня"),period(7,"7 дней"),period(30,"30 дней")],
                [{"text":"🔄 Обновить","callback_data":format!("s:{group}:guard_stats.{days}")}],
                [{"text":"🛠 Проверить подключение","callback_data":format!("s:{group}:guard_diagnostics")}],
                [{"text":"🔙 Назад","callback_data":format!("s:{group}:guard")}]
            ]}}),
        )
    }

    pub(crate) async fn guard_health(&self, group: i64, cfg: &Value, now: i64) -> Result<Value> {
        let id = num(&self.bot["id"]);
        let me = self.api.call("getMe", json!({})).await.unwrap_or_default();
        let rights = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await
            .unwrap_or_default();
        let support = if me["id"] == id {
            me["supports_join_request_queries"] == true
        } else {
            self.bot["supports_join_request_queries"] == true
        };
        let admin = rights["user"]["id"] == id && rights["status"] == "administrator";
        let approve = admin && rights["can_invite_users"] == true;
        let restrict = admin && rights["can_restrict_members"] == true;
        let web = web_config::web_url().is_some();
        let keys = |mode| flag(web_config::missing(mode).is_none());
        let report = self.store.admission_stats(group, now, 30)?;
        let when = |metric| report.last(metric).map(|t| timestamp(t, cfg));
        let observations = match (when(Metric::Native), when(Metric::Ordinary)) {
            (Some(at), _) => format!("Последний запрос стражу получен {at}."),
            (None, Some(at)) => format!(
                "Последняя обычная заявка получена {at}. За 30 дней запросов стражу не было."
            ),
            _ => "За 30 дней бот не получал заявок из этой группы.".to_string(),
        };
        let fresh = rights["user"]["id"] == id && rights["status"].is_string();
        let rights_flag = |v| if fresh { flag(v) } else { "❔" };
        let next = if !fresh {
            "Не удалось обновить права бота. Повторите проверку позже."
        } else if !approve {
            "Назначьте бота администратором с правом приглашать участников."
        } else if cfg["botGuard"] != true {
            "Откройте настройки стража и включите правила или капчу."
        } else if !support {
            "Включите поддержку проверки заявок у бота. Обычные заявки можно проверять в личном чате."
        } else if !web {
            "Мини-приложение ещё не опубликовано. Бот может отправить проверку в личку, если Telegram передаст адрес чата. Остальные заявки остаются у администраторов."
        } else if report.last(Metric::Native).is_none() {
            "В настройках группы выберите этого бота стражем. Проверьте вход по ссылке с заявкой. Обычная заявка не подтверждает назначение стража."
        } else {
            "Бот уже получал запросы как страж. Чтобы проверить текущие настройки, воспользуйтесь ссылкой с заявкой. Наличие ключей не подтверждает их действительность."
        };
        let approval = match text(&cfg["approval"]) {
            "manual" => "решает администратор",
            "decline" => "отклонять все заявки",
            "auto" | "captcha" if cfg["botGuard"] == true => "после проверки стражем",
            "auto" if cfg["captcha"] == true => "после капчи и проверки профиля",
            "auto" => "после проверки профиля",
            "captcha" => "после решения примера",
            _ if cfg["botGuard"] == true => "после проверки стражем",
            _ => "на рассмотрении у администраторов",
        };
        let body = format!(
            "🕵🏻 <b>Проверка подключения</b>\n\n{} Бот поддерживает запросы стража\n{} Право обрабатывать заявки\n{} Право ограничивать участников\n{} Проверки стража в этой группе\n{} Задан адрес мини-приложения\n\n<b>Ключи и HTTPS</b>\n{} Cloudflare Turnstile\n{} hCaptcha\n{} Google reCAPTCHA\n\n<b>Решение по заявке</b> — {approval}\n\n<b>Что передал Telegram</b>\n{observations}\n\n{next}",
            flag(support),
            rights_flag(approve),
            rights_flag(restrict),
            flag(cfg["botGuard"] == true),
            flag(web),
            keys("turnstile"),
            keys("hcaptcha"),
            keys("recaptcha")
        );
        Ok(
            json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":[
                [{"text":"📊 Статистика проверок","callback_data":format!("s:{group}:guard_stats.7")}],
                [{"text":"🔄 Проверить ещё раз","callback_data":format!("s:{group}:guard_diagnostics")}],
                [{"text":"🔙 Назад","callback_data":format!("s:{group}:guard")}]
            ]}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    #[tokio::test]
    async fn explicit_opt_in_changes_only_join_support_and_verifies_the_result() -> Result<()> {
        let log = Rc::new(RefCell::new(Vec::new()));
        let calls = log.clone();
        let mut api = Api::new("999:AAAAAAAAAAAAAAAAAAAAAAAAA")?;
        api.mock = Some(Box::new(move |method, body| {
            calls.borrow_mut().push((method.to_owned(), body.clone()));
            Ok(match method {
                "getMe" => json!({"id":999,"supports_join_request_queries":true}),
                "setMySettings" => json!(true),
                _ => unreachable!(),
            })
        }));
        let me = json!({"id":999,"supports_join_request_queries":false});
        enable(&api, &me, false).await?;
        assert!(log.borrow().is_empty());
        let refreshed = enable(&api, &me, true).await?;
        enable(&api, &refreshed, true).await?;
        assert_eq!(
            *log.borrow(),
            vec![
                (
                    "setMySettings".into(),
                    json!({"supports_join_request_queries":true})
                ),
                ("getMe".into(), json!({}))
            ]
        );
        Ok(())
    }
}
