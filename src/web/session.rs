//! Durable, single-use checks for both native guard requests and the private
//! Web App button. The public response is built from an explicit allowlist.
use super::{auth::Identity, provider::Provider};
use crate::{
    app::{App, Context, num, text},
    challenges, web_config,
};
use anyhow::{Context as _, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tgmoderator::storage::AdmissionEvent as Metric;

const MIRROR_PREFIX: &str = "m_";

pub fn new_id(bot: &Value) -> String {
    let prefix = if bot["mirror_of"].is_string() {
        MIRROR_PREFIX
    } else {
        ""
    };
    format!("{prefix}{:032x}", rand::random::<u128>())
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn mirror_id(id: &str) -> bool {
    id.strip_prefix(MIRROR_PREFIX).is_some_and(valid_id)
}

pub fn url(session: &str) -> Result<String> {
    let mut url =
        web_config::web_url().context("Укажите публичный HTTPS-адрес мини-приложения.")?;
    url.query_pairs_mut().append_pair("s", session);
    Ok(url.into())
}
fn pointer(session: &str) -> String {
    format!("web:{session}")
}
fn challenge_key(group: i64, actor: i64) -> String {
    format!("captcha:{group}:{actor}")
}

pub(crate) fn button(ctx: &Context<'_>, session: &str, private: bool) -> Result<Value> {
    let title = challenges::value(ctx.config, "captchaWebButton", "Пройти проверку");
    Ok(if private {
        json!({"text":title,"web_app":{"url":url(session)?}})
    } else {
        json!({"text":title,"url":format!("https://t.me/{}?start=verify_{session}",text(&ctx.bot["username"]))})
    })
}

pub fn register(ctx: &Context<'_>, state: &Value) -> Result<()> {
    if let Some(session) = state["web"]["id"].as_str() {
        ctx.store.put(
            &pointer(session),
            &json!({"group":ctx.group(),"actor":ctx.actor(),"trial":state["trial"]==true}),
            // Retain the pointer while an on-time validation is in flight.
            // session_for always enforces the original deadline in the state.
            num(&state["expires"]).saturating_add(15),
        )?;
    }
    Ok(())
}

pub fn forget(ctx: &Context<'_>, state: &Value) -> Result<()> {
    if let Some(session) = state["web"]["id"].as_str() {
        ctx.store.remove(&pointer(session))?;
    }
    Ok(())
}

fn session_for(app: &App, token: &str, uid: i64, now: i64) -> Result<Value> {
    ensure!(
        if app.bot["mirror_of"].is_string() {
            mirror_id(token)
        } else {
            valid_id(token)
        },
        "Недействительная проверка."
    );
    let link = app.store.get(&pointer(token), now)?;
    ensure!(
        link["actor"] == uid && uid > 0,
        "Эта проверка завершилась или предназначена другому участнику."
    );
    let trial = link["trial"] == true;
    let key = if trial {
        crate::trial::key(uid)
    } else {
        challenge_key(num(&link["group"]), uid)
    };
    let state = app.store.get(&key, now)?;
    ensure!(
        (state["trial"] == true) == trial
            && !state["answering"].is_boolean()
            && state["web"]["id"] == token
            && state["chat"]["id"] == link["group"]
            && state["user"]["id"] == uid
            && num(&state["expires"]) > now,
        "Проверка уже завершилась."
    );
    Ok(state)
}

fn public_view(state: &Value, now: i64) -> Value {
    let web = &state["web"];
    let mode = text(&state["mode"]);
    let key = Provider::parse(mode).and_then(|p| p.site_key());
    json!({"mode":mode,"siteKey":key,"group":state["chat"]["title"],"trial":state["trial"]==true,
        "seconds":(num(&state["expires"])-now).max(0),"rules":web["rules"],"ruleLinks":web["ruleLinks"],
        "question":web["question"],"choices":web["choices"],"image":web["image"]})
}

pub(super) fn inspect(app: &App, token: &str, identity: &Identity, now: i64) -> Result<Value> {
    let state = session_for(app, token, identity.actor, now)?;
    ensure!(
        identity.matches(&state),
        "Проверка открыта для другой заявки."
    );
    Ok(public_view(&state, now))
}

pub(super) struct Submission {
    pub identity: Identity,
    pub token: String,
    pub answer: Value,
    pub provider: Option<Provider>,
    pub proof_fingerprint: Option<String>,
}

#[derive(Debug)]
pub(super) enum CheckError {
    Rejected,
    Unavailable,
    Pending,
}
impl std::fmt::Display for CheckError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Rejected => "Сервис не подтвердил ответ. Пройдите проверку ещё раз.",
            Self::Unavailable => "Сервис проверки временно недоступен. Попробуйте ещё раз.",
            Self::Pending => "Ответ уже проверяется. Дождитесь результата.",
        })
    }
}
impl std::error::Error for CheckError {}

// One in-flight validation per challenge, including across simultaneous HTTP
// requests. The timer may wait for this call, but the public deadline remains
// unchanged. Neither the provider response nor the secret is persisted.
struct Pending {
    key: String,
    busy: Value,
    state: Value,
}
impl Pending {
    fn begin(app: &App, state: Value, now: i64) -> Result<Self> {
        if num(&state["verifyingUntil"]) > now {
            return Err(CheckError::Pending.into());
        }
        let actor = num(&state["user"]["id"]);
        let group = num(&state["chat"]["id"]);
        let key = if state["trial"] == true {
            crate::trial::key(actor)
        } else {
            challenge_key(group, actor)
        };
        let deadline = num(&state["expires"]);
        ensure!(deadline > now, "Проверка уже завершилась.");
        let mut busy = state.clone();
        busy["verifyingUntil"] = json!(now + 15);
        ensure!(
            app.store
                .replace_state(&key, &state, &busy, deadline.max(now + 15))?,
            "Проверка заменена."
        );
        Ok(Self { key, busy, state })
    }

    fn release(mut self, app: &App, verdict: super::provider::Verdict) -> Result<()> {
        // If Telegram becomes unreachable after a verified answer, a later
        // expiry must not turn that answer into a ban. A new request always
        // gets an independent state. An explicit refusal still takes priority.
        if self.state["trial"] != true && verdict != super::provider::Verdict::Rejected {
            self.state["verificationInterrupted"] = json!(true);
        }
        let until = num(&self.state["expires"]);
        ensure!(
            app.store
                .replace_state(&self.key, &self.busy, &self.state, until)?,
            "Проверка заменена."
        );
        Ok(())
    }
}

pub(super) async fn process(
    app: &App,
    mut submission: Submission,
    now: i64,
    verify: impl AsyncFnOnce(Provider, &str, &str) -> super::provider::Verdict,
) -> Result<Value> {
    use super::provider::Verdict;
    use ring::digest;
    let state = session_for(app, &submission.token, submission.identity.actor, now)?;
    ensure!(
        submission.identity.matches(&state),
        "Проверка открыта для другой заявки."
    );
    if num(&state["verifyingUntil"]) > now {
        return Err(CheckError::Pending.into());
    }
    let refused = state["web"]["rules"].is_string() && submission.answer["rules"] == false;
    if !refused && let Some(provider) = Provider::parse(text(&state["mode"])) {
        let response = text(&submission.answer["token"]);
        if response.trim().is_empty()
            || response.len() > 8192
            || (state["web"]["rules"].is_string() && submission.answer["rules"] != true)
        {
            return Err(CheckError::Rejected.into());
        }
        let pending = Pending::begin(app, state, now)?;
        let verdict = verify(provider, response, &submission.token).await;
        pending.release(app, verdict)?;
        match verdict {
            Verdict::Rejected => return Err(CheckError::Rejected.into()),
            Verdict::Unavailable => return Err(CheckError::Unavailable.into()),
            Verdict::Accepted => {
                let proof = digest::digest(&digest::SHA256, response.as_bytes());
                submission.provider = Some(provider);
                submission.proof_fingerprint =
                    Some(proof.as_ref().iter().map(|b| format!("{b:02x}")).collect());
            }
        }
        submission.answer["token"] = Value::Null;
    }
    // "now" is the server receipt time, never a timestamp supplied by the
    // browser. finish rechecks the exact session and claims it before any I/O.
    finish(app, submission, now).await
}

fn evaluate(state: &Value, submission: &Submission) -> Result<bool> {
    let answer = &submission.answer;
    if state["web"]["rules"].is_string() {
        ensure!(answer["rules"].is_boolean(), "Нужно подтвердить правила.");
        if answer["rules"] == false {
            return Ok(false);
        }
    }
    let mode = text(&state["mode"]);
    if let Some(provider) = Provider::parse(mode) {
        ensure!(
            submission.provider == Some(provider) && submission.proof_fingerprint.is_some(),
            "Нужна проверка провайдера."
        );
        return Ok(true);
    }
    match mode {
        "rules" if state["web"]["rules"].is_string() => Ok(true),
        "button" | "guard_button" if answer["confirm"] == true => Ok(true),
        "math" | "quiz" | "images" => {
            let index = answer["choice"].as_u64().context("Выберите ответ.")?;
            ensure!(
                state["web"]["choices"]
                    .as_array()
                    .is_some_and(|v| index < v.len() as u64),
                "Укажите вариант из списка."
            );
            Ok(state["correct"] == index)
        }
        _ => anyhow::bail!("Недействительный ответ."),
    }
}

pub(super) async fn finish(app: &App, submission: Submission, now: i64) -> Result<Value> {
    let state = session_for(app, &submission.token, submission.identity.actor, now)?;
    ensure!(
        submission.identity.matches(&state),
        "Эта проверка предназначена для другой заявки."
    );
    let correct = evaluate(&state, &submission)?;
    if let Some(fingerprint) = &submission.proof_fingerprint {
        let key = format!("used-provider:{fingerprint}");
        ensure!(
            app.store.get(&key, now)?.is_null(),
            "Проверка уже использована."
        );
        app.store.put(&key, &json!(true), now + 600)?;
    }
    if state["trial"] == true {
        let message = app.complete_trial(&state, correct, now).await?;
        if correct && let Some(provider) = submission.provider {
            let group = num(&state["chat"]["id"]);
            // Store only the time of this group's last accepted provider trial.
            // Diagnostics must not expose the identity or verification token.
            let key = crate::guard_status::trial_key(group, provider);
            if let Err(e) = app.store.put(&key, &json!(now), now + 7 * 86_400) {
                eprintln!("Не удалось сохранить время пробной проверки: {e}");
            }
        }
        return Ok(json!({"done":true,"passed":correct,"message":message}));
    }
    let group = &state["chat"];
    let cfg = app.admission_config(num(&group["id"]), now)?;
    let ctx = app.context(group, &state["user"], &Value::Null, &cfg, "user", now);
    let status = ctx.finish_challenge(&state, correct).await?;
    let status = if submission.answer["rules"] == false
        && status == crate::admission::CheckResult::Wrong
        && state["web"]["rules"].is_string()
    {
        crate::admission::CheckResult::Refused
    } else {
        status
    };
    Ok(json!({"done":true,"passed":status.passed(),"message":status.message()}))
}

impl App {
    pub async fn open_verification(&self, user: &Value, token: &str, now: i64) -> Result<()> {
        let actor = num(&user["id"]);
        let state = session_for(self, token, actor, now)?;
        ensure!(
            state["request"] == false
                && state["trial"] != true
                && state["query"].is_null()
                && Provider::parse(text(&state["mode"])).is_some(),
            "Эта проверка открывается из исходного сообщения."
        );
        let group = &state["chat"];
        let cfg = self.config(num(&group["id"]))?;
        let ctx = self.context(group, user, &Value::Null, &cfg, "user", now);
        self.api.send(actor,json!({"text":format!("Проверка для группы «{}»\n\nОткройте задание. После проверки вернитесь в группу.",text(&group["title"])),
            "reply_markup":{"inline_keyboard":[[button(&ctx,token,true)?]]}})).await?;
        Ok(())
    }
}

impl Context<'_> {
    pub(crate) fn web_task(
        &self,
        mode: &str,
        rules: bool,
        session: &str,
        timeout: i64,
    ) -> Option<(Value, usize)> {
        let cfg = self.config;
        let content = if rules {
            Some(super::rules::build(cfg, self.user, self.chat)?)
        } else {
            None
        };
        let rules = content.as_ref().map(|r| &r.body);
        let links = content.as_ref().map(|r| &r.links);
        let (question, choices, correct, image) = match mode {
            "math" => {
                let (q, c, i) = challenges::arithmetic();
                (q, c, i, None)
            }
            "quiz" => {
                let quiz = challenges::Quiz::new(cfg, true);
                let q = quiz.render(self.user, self.chat, timeout, false);
                let (c, i) = challenges::shuffled(quiz.answers);
                (q, c, i, None)
            }
            "images" => {
                let (bytes, c, i) = crate::image_challenge::generate();
                (
                    "Какой значок совпадает с рисунком?".to_owned(),
                    c,
                    i,
                    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes))),
                )
            }
            _ => (String::new(), vec![], 0, None),
        };
        Some((
            json!({"id":session,"created":self.now,"rules":rules,"ruleLinks":links,"question":question,"choices":choices,"image":image}),
            correct,
        ))
    }

    pub(crate) async fn answer_join_query(&self, query: &str, result: &str) -> Result<()> {
        ensure!(
            self.api
                .call(
                    "answerChatJoinRequestQuery",
                    json!({"chat_join_request_query_id":query,"result":result}),
                )
                .await?
                == true,
            "Telegram не подтвердил решение по заявке."
        );
        self.admission_event(match result {
            "approve" => Metric::Approved,
            "decline" => Metric::Declined,
            _ => Metric::Queued,
        });
        Ok(())
    }

    pub(crate) async fn native_guard(
        &self,
        request: &Value,
        query: &str,
        base: Option<reqwest::Url>,
    ) -> Result<bool> {
        let cfg = self.config;
        let window = crate::join_deadline::Window::new(request, self.now);
        let Some(budget) = window.work(6) else {
            window.answer(self, query, "queue").await?;
            return Ok(true);
        };
        if cfg["botGuard"] != true || base.is_none() {
            window.answer(self, query, "queue").await?;
            // A queued request can still be handled via the temporary private
            // chat. Never approve a request simply because HTTPS is unavailable.
            return Ok(request["user_chat_id"].is_null()
                || (cfg["botGuard"] != true && cfg["approval"] == "off"));
        }
        let rules = cfg["guardRules"] == true;
        let mode = if cfg["guardCaptcha"] == true {
            challenges::value(cfg, "guardMode", "math")
        } else if rules {
            "rules"
        } else {
            "guard_button"
        };
        if web_config::missing(mode).is_some() {
            window.answer(self, query, "queue").await?;
            return Ok(true);
        }
        let key = challenge_key(self.group(), self.actor());
        let session = new_id(self.bot);
        let mut endpoint = base.unwrap();
        endpoint.query_pairs_mut().append_pair("s", &session);
        let timeout = challenges::guard_timeout(cfg);
        let expires = self.now + timeout;
        let Some((web, correct)) = self.web_task(mode, rules, &session, timeout) else {
            // An attachment alone is not consent to an unseen set of rules.
            // Never approve or penalize this request automatically.
            self.admission_event(Metric::Error);
            window.answer(self, query, "queue").await?;
            return Ok(true);
        };
        let state = json!({"chat":self.chat,"user":self.user,"nonce":session,"request":true,"guard":true,"query":query,
            "target":request["user_chat_id"],"manual":cfg["approval"]=="manual","guardPenalty":cfg["guardPenalty"],
            "expires":expires,"mode":mode,"correct":correct,
            "web":web});
        self.store.put(&key, &state, expires)?;
        if let Err(e) = register(self, &state) {
            self.store.remove_state(&key, &state)?;
            window.answer(self, query, "queue").await?;
            return Err(e);
        }
        let sent = tokio::time::timeout(
            budget,
            self.api.call(
                "sendChatJoinRequestWebApp",
                json!({
                    "chat_join_request_query_id":query,"web_app_url":endpoint.as_str()
                }),
            ),
        )
        .await;
        if !matches!(sent, Ok(Ok(Value::Bool(true)))) {
            self.admission_event(Metric::Error);
            self.store.remove_state(&key, &state)?;
            forget(self, &state)?;
            window.answer(self, query, "queue").await?;
            return Ok(true);
        }
        self.admission_event(Metric::Web);
        Ok(true)
    }
}
