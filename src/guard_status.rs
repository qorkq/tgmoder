//! Capability switches belong to the bot. Group assignments and the local
//! admission policy are separate decisions made in each administered chat.
use crate::{
    api::Api,
    app::{App, num, text},
    web_config,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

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
    pub(crate) async fn guard_health(&self, group: i64, cfg: &Value) -> Result<Value> {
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
        let next = if !approve {
            "Назначьте бота администратором с правом приглашать участников."
        } else if cfg["botGuard"] != true {
            "Откройте настройки стража и включите правила или капчу."
        } else if !support {
            "Включите поддержку проверки заявок у бота. Обычные заявки можно проверять в личном чате."
        } else if !web {
            "Мини-приложение ещё не опубликовано. Бот может отправить проверку в личку, если Telegram передаст адрес чата. Остальные заявки остаются у администраторов."
        } else {
            "В настройках группы выберите этого бота стражем и проверьте вход по ссылке с заявкой. Наличие ключей не подтверждает их действительность."
        };
        let approval = match text(&cfg["approval"]) {
            "manual" => "Вручную",
            "auto" => "Автоматически",
            "decline" => "Отклонять",
            "captcha" => "После капчи",
            _ => "По настройкам стража",
        };
        let body = format!(
            "🕵🏻 <b>Проверка подключения</b>\n\n{} Бот принимает запросы стража\n{} Право обрабатывать заявки\n{} Право ограничивать участников\n{} Проверки стража в этой группе\n{} Задан адрес мини-приложения\n\n<b>Ключи и HTTPS</b>\n{} Cloudflare Turnstile\n{} hCaptcha\n{} Google reCAPTCHA\n\n<b>Одобрение:</b> {approval}\n\n{next}",
            flag(support),
            flag(approve),
            flag(restrict),
            flag(cfg["botGuard"] == true),
            flag(web),
            keys("turnstile"),
            keys("hcaptcha"),
            keys("recaptcha")
        );
        Ok(
            json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":[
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
