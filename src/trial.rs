//! A private rehearsal for the administrator. Trial state uses its own key,
//! never shares a callback with a member, and cannot issue a moderation action.
use crate::{
    app::{App, num, text},
    challenges,
    moderation::escape,
    web::{provider::Provider, session},
    web_config,
};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

pub(crate) fn key(actor: i64) -> String {
    format!("trial:{actor}")
}

const OLD: &str = "Пробная проверка завершилась. Запустите новую в настройках.";
const HELP: &str = "Откройте личный чат со мной, нажмите «Старт» и повторите проверку.";

fn summary(state: &Value, passed: bool) -> String {
    if state["rulesTest"] == true {
        let title = if passed {
            "✅ Правила приняты."
        } else {
            "Вы отказались принять правила."
        };
        return format!("{title} Это проба. Права участников и заявки остались без изменений.");
    }
    if state["providerTest"] == true {
        let service = match text(&state["mode"]) {
            "turnstile" => "Cloudflare Turnstile",
            "hcaptcha" => "hCaptcha",
            "recaptcha" => "Google reCAPTCHA",
            _ => "Веб-капча",
        };
        let outcome = if passed {
            "✅ Проверка пройдена"
        } else {
            "❌ Проверка не пройдена"
        };
        return format!(
            "{outcome} · {service}\n\nЭто была проба. Настройки группы, права и заявки остались без изменений."
        );
    }
    if let Some((_, _, label)) = crate::admission_menu::trial_option(text(&state["sample"])) {
        let outcome = if passed {
            "✅ Проверка пройдена"
        } else {
            "❌ Проверка не пройдена"
        };
        return format!(
            "{outcome} · {label}\n\nЭто была проба. Способ проверки в группе, права и заявки остались без изменений."
        );
    }
    let result = if state["guard"] == true && state["declineAll"] == true {
        "В группе включено отклонение всех заявок. При таком режиме задание увидите только вы."
    } else if state["guard"] == true && state["manual"] == true {
        "Заявка останется у администраторов. Они решат, кого принять."
    } else if passed {
        if state["guard"] == true {
            "После проверки профиля бот сможет одобрить заявку."
        } else {
            "Бот снимет ограничение капчи."
        }
    } else {
        match text(&state["penalty"]) {
            "decline" => "Бот отклонит заявку.",
            "ban" => "Бот заблокирует участника.",
            "kick" => "Бот исключит участника.",
            _ => "Бот ограничит участника.",
        }
    };
    let title = if passed {
        "✅ Проверка пройдена."
    } else {
        "❌ Проверка не пройдена."
    };
    format!("{title} {result}\n\nЭто проба. Права и заявки не изменены.")
}

fn pick(cfg: &Value, scope: &str) -> Result<(&'static str, bool, bool)> {
    if let Some((mode, guard, _)) = crate::admission_menu::trial_option(scope) {
        return Ok((mode, guard, false));
    }
    // A provider probe never borrows the group's rules or current decision.
    match scope {
        "probe_turnstile" => return Ok(("turnstile", true, false)),
        "probe_hcaptcha" => return Ok(("hcaptcha", true, false)),
        "probe_recaptcha" => return Ok(("recaptcha", false, false)),
        "guard_rules" => return Ok(("rules", true, true)),
        _ => {}
    }
    let rules = scope == "guard" && cfg["guardRules"] == true;
    let mode = match scope {
        "captcha" => match text(&cfg["captchaMode"]) {
            "quiz" => "quiz",
            "rules" => "rules",
            "math" => "math",
            "recaptcha" => "recaptcha",
            "presentation" => "presentation",
            _ => "button",
        },
        "guard" if cfg["guardCaptcha"] != true => {
            if rules {
                "rules"
            } else {
                "guard_button"
            }
        }
        "level" | "guard" => match text(&cfg["guardMode"]) {
            "turnstile" => "turnstile",
            "hcaptcha" => "hcaptcha",
            "images" => "images",
            "quiz" => "quiz",
            _ => "math",
        },
        _ => anyhow::bail!("Откройте капчу или стража в настройках."),
    };
    Ok((mode, scope != "captcha", rules))
}

impl App {
    pub(crate) async fn start_trial(
        &self,
        chat: &Value,
        user: &Value,
        cfg: &Value,
        scope: &str,
        now: i64,
        end: Option<i64>,
    ) -> Result<String> {
        let actor = num(&user["id"]);
        ensure!(actor > 0 && num(&chat["id"]) < 0, "Недоступный чат.");
        let (mode, guard, rules) = pick(cfg, scope)?;
        if let Some(reason) = web_config::missing(mode) {
            anyhow::bail!(reason);
        }
        let sample = crate::admission_menu::trial_option(scope);
        let provider_test =
            scope.starts_with("probe_") || (sample.is_some() && Provider::parse(mode).is_some());
        let web = Provider::parse(mode).is_some() || (guard && web_config::web_url().is_some());
        let next = rules && mode != "rules" && !web;
        let mode = if next { "rules" } else { mode };
        let timeout = if provider_test {
            180
        } else if guard {
            challenges::guard_timeout(cfg)
        } else {
            cfg["captchaTime"].as_i64().unwrap_or(180).clamp(15, 1800)
        };
        let end = end.unwrap_or(now + timeout);
        ensure!(end > now, OLD);
        let timeout = end - now;
        let ctx = self.context(chat, user, &Value::Null, cfg, "user", now);
        let title = sample.map(|(_, _, label)| label).unwrap_or(match scope {
            "probe_turnstile" => "Cloudflare Turnstile",
            "probe_hcaptcha" => "hCaptcha",
            "probe_recaptcha" => "Google reCAPTCHA",
            "guard_rules" => "Правила перед вступлением",
            _ if guard => "Бот-страж",
            _ => "Капча",
        });
        let label = escape(text(&chat["title"]));
        let header = format!(
            "🧪 <b>{title} · {label}</b>\n<i>Пробная проверка. Права и заявки не изменятся.</i>"
        );
        let nonce = format!("{:016x}", rand::random::<u64>());
        let cb = |item: &str| format!("trial:{nonce}:{item}");
        let mut rows: Vec<Vec<Value>> = Vec::new();
        let mut photo = None;
        let mut protected = false;
        let mut webdata = Value::Null;
        let (body, correct, count) = if web {
            let token = session::new_id();
            let (task, correct) = ctx
                .web_task(mode, rules, &token, timeout)
                .context(crate::web::rules::MISSING)?;
            webdata = task;
            let mut launch = session::button(&ctx, &token, true)?;
            if provider_test {
                launch["text"] = json!("Открыть проверку");
            }
            rows.push(vec![launch]);
            (
                format!(
                    "Откройте мини-приложение. Время на проверку — {}.",
                    challenges::duration(timeout)
                ),
                correct,
                0,
            )
        } else {
            if mode == "rules" {
                ensure!(
                    crate::web::rules::telegram_ready(cfg),
                    "Сначала добавьте правила группы."
                );
                ctx.admission_template(
                    actor,
                    "rules",
                    "Откройте правила по ссылке перед подтверждением.",
                )
                .await
                .map_err(|_| anyhow::anyhow!(HELP))?;
            }
            let q = challenges::question(mode, cfg, user, chat, timeout, guard);
            protected = q.protected;
            photo = q.image;
            let mut body = q.body;
            let buttons: Vec<Value> = q
                .choices
                .iter()
                .enumerate()
                .map(|(i, title)| json!({"text":title,"callback_data":cb(&i.to_string())}))
                .collect();
            rows.extend(buttons.chunks(4).map(|p| p.to_vec()));
            if mode == "presentation" {
                body.push_str("\n\n<i>Для пробы ответьте на это сообщение текстом о себе.</i>");
            }
            (body, q.correct, buttons.len())
        };
        rows.push(vec![
            json!({"text":"Закончить пробу","callback_data":cb("end")}),
        ]);
        let mut payload = json!({"chat_id":actor,"text":format!("{header}\n\n{body}"),"parse_mode":"HTML",
            "link_preview_options":{"is_disabled":true},"reply_markup":{"inline_keyboard":rows}});
        if protected {
            payload["protect_content"] = json!(true);
        }
        let sent = match photo {
            Some(data) => self.api.photo(payload, data).await,
            None => self.api.call("sendMessage", payload).await,
        }
        .map_err(|_| anyhow::anyhow!(HELP))?;
        let mid = sent["message_id"]
            .as_i64()
            .filter(|n| *n > 0)
            .context("Telegram не вернул сообщение.")?;
        ensure!(
            sent["chat"]["id"] == actor,
            "Не удалось открыть личную проверку."
        );
        let slot = key(actor);
        let penalty = if guard {
            challenges::value(cfg, "guardPenalty", "decline")
        } else {
            challenges::value(cfg, "captchaAction", "mute")
        };
        let state = json!({"trial":true,"sample":sample.map(|_| scope),"providerTest":provider_test,"rulesTest":scope=="guard_rules","nonce":nonce,"message_id":mid,"chat":chat,"user":user,
            "guard":guard,"mode":mode,"manual":cfg["approval"]=="manual","declineAll":cfg["approval"]=="decline","penalty":penalty,
            "correct":correct,"count":count,"web":webdata,"expires":end,"next":next});
        let previous = self.store.get(&slot, 0)?;
        self.store.put(&slot, &state, end)?;
        if let Err(e) = session::register(&ctx, &state) {
            self.store.remove_state(&slot, &state)?;
            return Err(e);
        }
        if previous["trial"] == true {
            session::forget(&ctx, &previous)?;
            if previous["message_id"] != mid {
                self.clear_trial_keyboard(&previous).await;
            }
        }
        Ok("Пробная проверка отправлена в личные сообщения.".into())
    }

    async fn clear_trial_keyboard(&self, state: &Value) {
        let _ = self
            .api
            .call(
                "editMessageReplyMarkup",
                json!({
                    "chat_id":state["user"]["id"],"message_id":state["message_id"],
                    "reply_markup":{"inline_keyboard":[]}
                }),
            )
            .await;
    }

    async fn take_trial(&self, state: &Value, now: i64) -> Result<()> {
        let actor = num(&state["user"]["id"]);
        ensure!(
            actor > 0
                && state["trial"] == true
                && self.store.consume_preview(&key(actor), state, now)?,
            OLD
        );
        let ctx = self.context(
            &state["chat"],
            &state["user"],
            &Value::Null,
            &Value::Null,
            "user",
            now,
        );
        session::forget(&ctx, state)?;
        self.clear_trial_keyboard(state).await;
        Ok(())
    }

    pub(crate) async fn complete_trial(
        &self,
        state: &Value,
        passed: bool,
        now: i64,
    ) -> Result<String> {
        self.take_trial(state, now).await?;
        let answer = summary(state, passed);
        let group = num(&state["chat"]["id"]);
        let parent = if let Some((_, guard, _)) =
            crate::admission_menu::trial_option(text(&state["sample"]))
        {
            if guard { "guard_try" } else { "cap_try" }
        } else if state["rulesTest"] == true {
            "guard_rules"
        } else if state["providerTest"] == true {
            "guard_diagnostics"
        } else if state["guard"] == true {
            "guard"
        } else {
            "captcha"
        };
        // The Web App can still show the outcome if the user closed the DM.
        let _=self.api.send(num(&state["user"]["id"]),json!({"text":answer,
            "reply_markup":{"inline_keyboard":[[{"text":"🔙 К настройкам","callback_data":format!("s:{group}:{parent}")}]]}
        })).await;
        Ok(answer)
    }

    pub(crate) async fn trial_button(&self, q: &Value, now: i64) -> Result<String> {
        let msg = &q["message"];
        let actor = num(&q["from"]["id"]);
        let state = self.store.get(&key(actor), now)?;
        let mut data = text(&q["data"]).split(':');
        ensure!(
            data.next() == Some("trial")
                && state["trial"] == true
                && state["user"]["id"] == actor
                && msg["chat"]["id"] == actor
                && msg["chat"]["type"] == "private"
                && msg["message_id"] == state["message_id"]
                && msg["from"]["id"] == self.bot["id"]
                && data.next() == state["nonce"].as_str(),
            OLD
        );
        let choice = data.next().unwrap_or_default();
        ensure!(data.next().is_none(), OLD);
        if choice == "end" {
            self.take_trial(&state, now).await?;
            return Ok("Проба завершена.".into());
        }
        let idx = choice
            .parse::<u64>()
            .ok()
            .filter(|n| *n < state["count"].as_u64().unwrap_or_default())
            .context(OLD)?;
        ensure!(
            state["web"].is_null() && state["mode"] != "presentation",
            OLD
        );
        let passed = state["correct"] == idx;
        if passed && state["next"] == true {
            let group = num(&state["chat"]["id"]);
            let chat = self.panel_chat(group, actor).await?;
            let cfg = self.config(group)?;
            self.take_trial(&state, now).await?;
            return self
                .start_trial(
                    &chat,
                    &q["from"],
                    &cfg,
                    "level",
                    now,
                    state["expires"].as_i64(),
                )
                .await;
        }
        self.complete_trial(&state, passed, now).await
    }

    pub(crate) async fn expire_trials(&self, now: i64) -> Result<()> {
        for (slot, state) in self.store.due("trial:", now)? {
            if state["trial"] != true || !self.store.remove_state(&slot, &state)? {
                continue;
            }
            let actor = num(&state["user"]["id"]);
            if actor <= 0 {
                continue;
            }
            self.clear_trial_keyboard(&state).await;
            let _ = self
                .api
                .send(
                    actor,
                    json!({"text":"⌛ Время пробной проверки вышло. Права и заявки не изменены."}),
                )
                .await;
        }
        Ok(())
    }

    pub(crate) async fn trial_introduction(&self, m: &Value, now: i64) -> Result<bool> {
        let reply = &m["reply_to_message"];
        if reply["from"]["id"] != self.bot["id"] || reply["message_id"].is_null() {
            return Ok(false);
        }
        let actor = num(&m["from"]["id"]);
        let state = self.store.get(&key(actor), now)?;
        if state["trial"] != true
            || state["mode"] != "presentation"
            || state["message_id"] != reply["message_id"]
        {
            return Ok(false);
        }
        if challenges::adequate_introduction(m) {
            self.complete_trial(&state, true, now).await?;
        } else {
            self.api.send(actor,json!({"text":"Напишите несколько слов о себе в ответ на задание, без ссылок и команд."})).await?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod provider_tests {
    use super::*;
    #[test]
    fn an_isolated_trial_does_not_inherit_the_group_admission_policy() -> Result<()> {
        let cfg = json!({"botGuard":true,"guardRules":true,"guardCaptcha":true,"guardMode":"images","captchaMode":"presentation","approval":"decline"});
        for (scope, mode, guard) in [
            ("probe_turnstile", "turnstile", true),
            ("probe_hcaptcha", "hcaptcha", true),
            ("probe_recaptcha", "recaptcha", false),
        ] {
            assert_eq!(pick(&cfg, scope)?, (mode, guard, false));
            let state = json!({"providerTest":true, "mode":mode, "guard":guard, "manual":true,"declineAll":true,"penalty":"ban"});
            for passed in [true, false] {
                let report = summary(&state, passed);
                assert!(report.contains("остались без изменений"));
                assert!(!report.contains("отклонение") && !report.contains("заблокирует"));
                assert_eq!(report.contains("✅"), passed);
            }
        }
        assert!(pick(&cfg, "probe_math").is_err());
        assert_eq!(pick(&cfg, "guard")?, ("images", true, true));
        assert_eq!(pick(&cfg, "captcha")?, ("presentation", false, false));
        Ok(())
    }
}
