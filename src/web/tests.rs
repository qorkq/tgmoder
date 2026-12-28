use super::*;
use crate::{api::Api, app::App};
use std::{cell::RefCell, rc::Rc};
use tgmoderator::storage::Store;

const TOKEN: &str = "999:AAAAAAAAAAAAAAAAAAAAAAAAA";
const GROUP: i64 = -1001;
const MEMBER: i64 = 42;

struct Guard {
    app: App,
    calls: Rc<RefCell<Vec<(String, Value)>>>,
}

impl Guard {
    fn new() -> Result<Self> {
        let calls: Rc<RefCell<Vec<(String, Value)>>> = Rc::default();
        let log = calls.clone();
        let mut api = Api::new(TOKEN)?;
        api.mock = Some(Box::new(move |method, body| {
            log.borrow_mut().push((method.into(), body.clone()));
            Ok(match method {
                "getChatMember" if body["user_id"] == 999 && body["chat_id"] == -1011 => {
                    json!({"user":{"id":999},"status":"administrator"})
                }
                "getChatMember" => json!({"user":{"id":body["user_id"]},"status":"left"}),
                _ => json!(true),
            })
        }));
        let app = App {
            api,
            store: Store::open(":memory:")?,
            models: None,
            bot: json!({"id":999,"username":"ExampleBot"}),
        };
        Ok(Self { app, calls })
    }
    async fn challenge(&self, settings: Value, query: &str, now: i64) -> Result<Value> {
        self.app.store.save(GROUP, &settings, now)?;
        let config = self.app.config(GROUP)?;
        let chat = json!({"id":GROUP,"title":"Группа <&>","type":"supergroup"});
        let user = json!({"id":MEMBER,"first_name":"Тест <&>"});
        let request = json!({"chat":chat,"from":user,"query_id":query,"user_chat_id":42000});
        let ctx = self
            .app
            .context(&chat, &user, &request, &config, "user", now);
        let done = ctx
            .native_guard(&request, query, Some("https://example.org/admit/".parse()?))
            .await?;
        assert!(done);
        let state = self.app.store.get("captcha:-1001:42", now)?;
        let calls = self.calls.borrow();
        let (method, body) = calls.last().unwrap();
        assert_eq!(method, "sendChatJoinRequestWebApp");
        assert_eq!(body["chat_join_request_query_id"], query);
        assert_eq!(
            body["web_app_url"],
            format!("https://example.org/admit/?s={}", text(&state["web"]["id"]))
        );
        assert!(!text(&body["web_app_url"]).contains(TOKEN));
        Ok(state)
    }
    fn results(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .filter(|(k, _)| k == "answerChatJoinRequestQuery")
            .map(|(_, body)| text(&body["result"]).to_owned())
            .collect()
    }
}

fn identity(query: &str, now: i64) -> auth::Identity {
    auth::Identity {
        actor: MEMBER,
        group: Some(GROUP),
        issued: now,
        query: Some(query.into()),
    }
}
fn signed(query: &str, actor: i64, now: i64) -> String {
    signed_by(TOKEN, query, actor, now)
}
fn signed_by(token: &str, query: &str, actor: i64, now: i64) -> String {
    let fields = [
        ("auth_date", now.to_string()),
        ("chat", format!(r#"{{"id":{GROUP}}}"#)),
        ("chat_join_request_query_id", query.to_string()),
        ("user", format!(r#"{{"id":{actor}}}"#)),
    ];
    let raw = fields
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");
    let sig = hmac::sign(&auth::key(token), raw.as_bytes());
    let hash = sig
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    let mut encoder = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in fields {
        encoder.append_pair(name, &value);
    }
    encoder.append_pair("hash", &hash).finish()
}
fn submission(state: &Value, answer: Value) -> session::Submission {
    session::Submission {
        identity: identity(text(&state["query"]), 100),
        token: text(&state["web"]["id"]).to_owned(),
        answer,
        provider: None,
        proof_fingerprint: None,
    }
}

#[tokio::test]
async fn native_guard_approval_requires_signed_identity_bound_to_the_actual_query() -> Result<()> {
    let guard = Guard::new()?;
    let now = Utc::now().timestamp();
    let state=guard.challenge(json!({"botGuard":true,"guardRules":true,"guardCaptcha":true,"guardMode":"quiz","rules":"Без рекламы",
        "guardQuestion":"Выберите цвет","guardAnswers":["Красный","Зелёный"]}),"request1",now).await?;
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let root = format!("http://{}", server.local_addr()?);
    let task = async {
        let client = reqwest::Client::builder().no_proxy().build()?;
        let root_page = client.get(&root).send().await?;
        assert_eq!(root_page.headers()["cache-control"], "no-store");
        assert!(root_page.headers().contains_key("content-security-policy"));
        assert!(root_page.text().await?.contains("telegram-web-app.js"));
        assert_eq!(
            client
                .get(format!("{root}/healthz"))
                .send()
                .await?
                .text()
                .await?,
            "ok"
        );
        let s = &state["web"]["id"];
        let check = |auth: String| {
            client
                .post(format!("{root}/api/check"))
                .json(&json!({"session":s,"initData":auth}))
                .send()
        };
        assert_eq!(check("tampered".into()).await?.status(), 401);
        assert_eq!(check(signed("request1", 43, now)).await?.status(), 410);
        assert_eq!(check(signed("request2", 42, now)).await?.status(), 410);
        let valid = signed("request1", 42, now);
        let view = check(valid.clone()).await?.json::<Value>().await?;
        assert_eq!(view["rules"], "Без рекламы");
        assert_eq!(view["mode"], "quiz");
        assert_eq!(view["choices"].as_array().unwrap().len(), 2);
        for key in ["correct", "user", "nonce", "query", "secret"] {
            assert!(view.get(key).is_none());
        }
        let post = |answer: Value| {
            client
                .post(format!("{root}/api/submit"))
                .json(&json!({"session":s,"initData":valid,"answer":answer}))
                .send()
        };
        assert!(
            !post(json!({"choice":state["correct"]}))
                .await?
                .status()
                .is_success()
        );
        assert!(
            !post(json!({"rules":true,"choice":777}))
                .await?
                .status()
                .is_success()
        );
        assert!(guard.results().is_empty());
        let reply = post(json!({"rules":true,"choice":state["correct"]}))
            .await?
            .json::<Value>()
            .await?;
        assert_eq!(reply["passed"], true);
        assert_eq!(
            post(json!({"rules":true,"choice":state["correct"]}))
                .await?
                .status(),
            410
        );
        assert_eq!(guard.results(), vec!["approve"]);
        use tgmoderator::storage::AdmissionEvent::*;
        let stats = guard
            .app
            .store
            .admission_stats(GROUP, Utc::now().timestamp(), 7)?;
        assert_eq!(stats.count(Web), 1);
        assert_eq!(stats.count(Passed), 1);
        assert_eq!(stats.count(Approved), 1);
        assert_eq!(stats.count(Wrong), 0);
        assert!(guard.app.store.get("captcha:-1001:42", 0)?.is_null());
        Ok::<(), anyhow::Error>(())
    };
    let (signal, stop) = crate::Stop::channel();
    let client = async {
        let outcome = task.await;
        let _ = signal.send(true);
        outcome
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::try_join!(serve_on(&guard.app, TOKEN, server, None, stop), client)?;
        Ok::<(), anyhow::Error>(())
    })
    .await?
}

#[tokio::test]
async fn staged_requests_expire_and_obey_manual_approval_and_refusal() -> Result<()> {
    for (case, result) in [
        ("accept", "approve"),
        ("manual", "queue"),
        ("refuse", "decline"),
        ("timeout", "decline"),
    ] {
        let guard = Guard::new()?;
        let cfg = json!({"botGuard":true,"guardRules":true,"rules":"Пункт 1","captchaTime":15,
            "approval":if case=="manual"{"manual"}else{"off"}});
        let state = guard.challenge(cfg, "query", 100).await?;
        let submit = || submission(&state, json!({"rules":case!="refuse"}));
        if case == "timeout" {
            assert!(session::finish(&guard.app, submit(), 115).await.is_err());
            guard.app.sweep(115).await?;
        } else {
            let reply = session::finish(&guard.app, submit(), 110).await?;
            assert_eq!(reply["passed"], case != "refuse");
            let message = text(&reply["message"]);
            match case {
                "manual" => assert!(message.contains("примет администратор")),
                "refuse" => assert!(message.contains("отказались принять правила")),
                _ => assert!(message.contains("одобрена")),
            }
        }
        assert!(session::finish(&guard.app, submit(), 116).await.is_err());
        assert_eq!(guard.results(), vec![result]);
    }
    Ok(())
}

#[tokio::test]
async fn the_browser_cannot_assert_provider_success_or_reuse_a_superseded_request() -> Result<()> {
    let guard = Guard::new()?;
    let cfg = json!({"botGuard":true,"guardCaptcha":true,"guardMode":"math"});
    let old = guard.challenge(cfg.clone(), "one", 100).await?;
    let mut state = guard.challenge(cfg, "two", 100).await?;
    assert!(
        session::inspect(
            &guard.app,
            text(&old["web"]["id"]),
            &identity("one", 100),
            100
        )
        .is_err()
    );
    for mode in ["turnstile", "hcaptcha", "recaptcha"] {
        state["mode"] = json!(mode);
        guard.app.store.put("captcha:-1001:42", &state, 280)?;
        let fake = submission(
            &state,
            json!({"verified":true,"success":true,"token":"unverified","choice":0}),
        );
        assert!(session::finish(&guard.app, fake, 101).await.is_err());
    }
    assert!(guard.results().is_empty());
    Ok(())
}

#[tokio::test]
async fn transient_approval_failure_can_be_retried_but_rejection_is_final() -> Result<()> {
    for accepted in [true, false] {
        let mut guard = Guard::new()?;
        let state = guard
            .challenge(
                json!({"botGuard":true,"guardRules":true,"rules":"Пункт 1"}),
                "query",
                100,
            )
            .await?;
        let base = guard.app.api.mock.take().unwrap();
        let once = std::cell::Cell::new(true);
        guard.app.api.mock = Some(Box::new(move |method, body| {
            if method == "answerChatJoinRequestQuery" && once.replace(false) {
                anyhow::bail!("Telegram временно недоступен.");
            }
            base(method, body)
        }));
        let try_answer = |yes| submission(&state, json!({"rules":yes}));
        assert!(
            session::finish(&guard.app, try_answer(accepted), 101)
                .await
                .is_err()
        );
        assert!(guard.app.store.get("verified:-1001:42", 101)?.is_null());
        let next = session::finish(&guard.app, try_answer(true), 102).await;
        if accepted {
            assert_eq!(next?["passed"], true);
        } else {
            assert!(next.is_err());
            guard.app.sweep(106).await?;
        }
        guard.app.sweep(300).await?;
        assert!(
            session::finish(&guard.app, try_answer(true), 107)
                .await
                .is_err()
        );
        assert_eq!(
            guard.results(),
            vec![if accepted { "approve" } else { "decline" }]
        );
        assert!(guard.app.store.get("captcha:-1001:42", 0)?.is_null());
    }
    Ok(())
}

#[tokio::test]
async fn interruption_during_approval_never_turns_into_a_ban() -> Result<()> {
    let guard = Guard::new()?;
    let mut state = guard
        .challenge(
            json!({"botGuard":true, "guardPenalty":"ban", "captchaTime":15}),
            "query",
            100,
        )
        .await?;
    state["answering"] = json!(true);
    guard.app.store.put("captcha:-1001:42", &state, 190)?;
    assert!(
        session::finish(&guard.app, submission(&state, json!({"confirm":true})), 110)
            .await
            .is_err()
    );
    guard.app.sweep(115).await?;
    assert!(guard.results().is_empty());
    guard.app.sweep(190).await?;
    assert_eq!(guard.results(), vec!["queue"]);
    assert!(
        !guard
            .calls
            .borrow()
            .iter()
            .any(|(m, _)| m == "banChatMember")
    );
    Ok(())
}

#[tokio::test]
async fn native_decisions_verify_profiles_and_replayed_updates_have_no_effect() -> Result<()> {
    for (cfg, decision) in [
        (json!({"approval":"auto"}), "approve"),
        (json!({"approval":"auto", "avatar":"ban"}), "queue"),
        (json!({"approval":"auto", "subscription":"kick"}), "queue"),
        (
            json!({"approval":"auto", "subscription":"kick","requiredChannel":-1012}),
            "queue",
        ),
        (
            json!({"approval":"auto", "subscription":"kick","requiredChannel":-1011}),
            "decline",
        ),
        (
            json!({"approval":"auto", "checkInvite":"mute","inviteCount":1}),
            "decline",
        ),
        (json!({"approval":"manual"}), "queue"),
        (json!({"approval":"decline"}), "decline"),
        (json!({"approval":"auto","blacklist":[MEMBER]}), "decline"),
    ] {
        let guard = Guard::new()?;
        guard.app.store.save(GROUP, &cfg, 99)?;
        let update = json!({"chat_join_request":{"chat":{"id":GROUP},"from":{"id":MEMBER},"user_chat_id":42000,"query_id":"first"}});
        guard.app.update(&update, 100).await?;
        guard.app.update(&update, 101).await?;
        assert_eq!(guard.results(), vec![decision], "{cfg}");
        assert!(!guard.calls.borrow().iter().any(|(m, _)| matches!(
            m.as_str(),
            "approveChatJoinRequest" | "declineChatJoinRequest"
        )));
    }
    Ok(())
}

#[tokio::test]
async fn a_new_declined_request_cancels_the_old_approval_and_its_timer() -> Result<()> {
    let guard = Guard::new()?;
    let old = guard
        .challenge(
            json!({"botGuard":true, "guardRules":true, "rules":"Правила"}),
            "old",
            100,
        )
        .await?;
    guard
        .app
        .store
        .put("verified:-1001:42", &json!({"nonce":"stale"}), 200)?;
    guard
        .app
        .store
        .save(GROUP, &json!({"approval":"decline"}), 101)?;
    let update = json!({"chat_join_request":{"chat":{"id":GROUP},"from":{"id":MEMBER},"query_id":"another"}});
    guard.app.update(&update, 102).await?;
    assert!(
        session::finish(&guard.app, submission(&old, json!({"rules":true})), 105)
            .await
            .is_err()
    );
    assert!(guard.app.store.get("verified:-1001:42", 105)?.is_null());
    assert!(guard.app.store.get("captcha:-1001:42", 105)?.is_null());
    guard.app.sweep(300).await?;
    assert_eq!(guard.results(), vec!["decline"]);
    Ok(())
}

#[tokio::test]
async fn administrator_web_trial_and_native_join_never_share_authority() -> Result<()> {
    let g = Guard::new()?;
    let live = g
        .challenge(
            json!({"botGuard":true,"guardCaptcha":true,"guardMode":"quiz"}),
            "live",
            100,
        )
        .await?;
    let chat = &live["chat"];
    let user = &live["user"];
    let cfg = json!({"rules":"Правила для {NAME}","guardMode":"images"});
    let ctx = g.app.context(chat, user, &Value::Null, &cfg, "user", 100);
    let token = session::new_id(ctx.bot);
    let (task, correct) = ctx.web_task("images", true, &token, 180).unwrap();
    let trial = json!({"chat":chat,"user":user,"trial":true,"guard":true,"mode":"images","message_id":77,"correct":correct,"web":task,"expires":280});
    g.app.store.put("trial:42", &trial, 280)?;
    session::register(&ctx, &trial)?;
    let identify = || auth::Identity {
        actor: MEMBER,
        group: None,
        issued: 100,
        query: None,
    };
    assert!(session::inspect(&g.app, &token, &identity("live", 100), 100).is_err());
    let view = session::inspect(&g.app, &token, &identify(), 105)?;
    assert_eq!(view["trial"], true);
    assert_eq!(view["mode"], "images");
    assert!(view.get("correct").is_none());
    let submit = || session::Submission {
        identity: identify(),
        token: token.clone(),
        answer: json!({"choice":correct,"rules":true}),
        provider: None,
        proof_fingerprint: None,
    };
    assert_eq!(
        session::finish(&g.app, submit(), 115).await?["passed"],
        true
    );
    assert!(session::finish(&g.app, submit(), 116).await.is_err());
    assert!(g.app.store.get("trial:42", 0)?.is_null());
    assert_eq!(g.app.store.get("captcha:-1001:42", 115)?, live);
    assert!(g.results().is_empty());
    assert!(!g.calls.borrow().iter().any(|(m, _)| matches!(
        m.as_str(),
        "banChatMember"
            | "approveChatJoinRequest"
            | "declineChatJoinRequest"
            | "restrictChatMember"
    )));
    Ok(())
}

#[tokio::test]
async fn late_or_unconfirmed_web_app_never_leaves_an_approvable_session() -> Result<()> {
    for late in [true, false] {
        let mut g = Guard::new()?;
        let base = g.app.api.mock.take().unwrap();
        g.app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            if method == "sendChatJoinRequestWebApp" {
                return Ok(json!(false));
            }
            Ok(v)
        }));
        let req = json!({"chat":{"id":GROUP},"from":{"id":MEMBER},"user_chat_id":42000,
            "date":if late{92}else{100},"query_id":"abc"});
        let cfg = json!({"botGuard":true,"guardCaptcha":true,"guardMode":"quiz"});
        let ctx = g
            .app
            .context(&req["chat"], &req["from"], &req, &cfg, "user", 100);
        assert!(
            ctx.native_guard(&req, "abc", Some("https://example.org/admit/".parse()?))
                .await?
        );
        assert!(g.app.store.get("captcha:-1001:42", 0)?.is_null());
        assert_eq!(g.results(), vec!["queue"]);
        let calls = g.calls.borrow();
        let starts = calls
            .iter()
            .filter(|(k, _)| k == "sendChatJoinRequestWebApp")
            .count();
        assert_eq!(starts, usize::from(!late));
        for (_, v) in calls
            .iter()
            .filter(|(k, _)| k == "sendChatJoinRequestWebApp")
        {
            let code = text(&v["web_app_url"]).split_once("?s=").unwrap().1;
            assert!(g.app.store.get(&format!("web:{code}"), 0)?.is_null());
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_failed_request_cannot_ban_an_admitted_user_or_override_an_admin_decision() -> Result<()>
{
    for case in [
        "left",
        "member",
        "kicked",
        "restricted",
        "administrator",
        "creator",
        "exempt",
        "named",
        "manual",
        "disabled",
        "decline_only",
        "existing",
        "replaced",
    ] {
        let mut guard = Guard::new()?;
        let mut cfg = json!({"botGuard":true,"guardPenalty":"ban","guardRules":true,
            "rules":"Правила","captchaTime":15,"namedRoles":{"edit":{}}});
        let state = guard.challenge(cfg.clone(), "one", 100).await?;
        let db = &guard.app.store;
        let base = guard.app.api.mock.take().unwrap();
        guard.app.api.mock = Some(Box::new(move |method, body| {
            let result = base(method, body)?;
            if method == "getChatMember"
                && matches!(
                    case,
                    "member" | "kicked" | "restricted" | "administrator" | "creator"
                )
            {
                return Ok(json!({"user":{"id":MEMBER},"status":case,"is_member":true}));
            }
            Ok(result)
        }));
        match case {
            "exempt" => {
                db.observe(GROUP, &json!({"id":MEMBER}), 102, "seen")?;
                db.set_role(GROUP, MEMBER, "free")?;
            }
            "named" => {
                db.observe(GROUP, &json!({"id":MEMBER}), 102, "join")?;
                db.set_named_grant(GROUP, MEMBER, "edit", Some(500))?;
            }
            "manual" => cfg["approval"] = json!("manual"),
            "disabled" => cfg["botGuard"] = json!(false),
            "decline_only" => cfg["guardPenalty"] = json!("decline"),
            "existing" => db.put(
                "sanction:-1001:42",
                &json!({"action":"ban","until":550}),
                550,
            )?,
            "replaced" => {
                let _ = guard.challenge(cfg.clone(), "second", 103).await?;
                let ctx = guard.app.context(
                    &state["chat"],
                    &state["user"],
                    &Value::Null,
                    &cfg,
                    "user",
                    110,
                );
                assert!(!ctx.ban_declined_applicant(&state).await?);
                assert!(guard.results().is_empty());
                assert_eq!(db.get("captcha:-1001:42", 110)?["query"], "second");
                continue;
            }
            _ => {}
        }
        db.save(GROUP, &cfg, 104)?;
        guard.app.expire_challenges(115).await?;
        guard.app.expire_challenges(118).await?;
        let expected = if matches!(case, "manual" | "disabled") {
            "queue"
        } else {
            "decline"
        };
        assert_eq!(guard.results(), [expected], "{case}");
        let count = guard
            .calls
            .borrow()
            .iter()
            .filter(|(k, _)| k == "banChatMember")
            .count();
        assert_eq!(count, usize::from(case == "left"), "{case}");
        if case == "existing" {
            assert_eq!(db.get("sanction:-1001:42", 120)?["until"], 550);
        }
    }
    Ok(())
}

#[tokio::test]
async fn native_guard_uses_its_own_timer_and_queues_manual_failures() -> Result<()> {
    let g = Guard::new()?;
    let cfg = json!({"botGuard":true, "guardRules":true,"rules":"Без рекламы",
        "approval":"manual","guardPenalty":"ban","guardTime":45,"captchaTime":1800});
    let state = g.challenge(cfg, "timer", 100).await?;
    assert_eq!(state["expires"], 145);
    let status = session::inspect(
        &g.app,
        text(&state["web"]["id"]),
        &identity("timer", 103),
        103,
    )?;
    assert_eq!(status["seconds"], 42);
    let result = session::finish(&g.app, submission(&state, json!({"rules":false})), 104).await?;
    assert_eq!(result["passed"], false);
    assert_eq!(g.results(), vec!["queue"]);
    assert!(!g.calls.borrow().iter().any(|(op, _)| op == "banChatMember"));
    Ok(())
}

#[tokio::test]
async fn only_verified_private_probes_appear_in_group_diagnostics() -> Result<()> {
    use crate::guard_status::trial_key;
    use provider::Provider;
    let g = Guard::new()?;
    let chat = json!({"id":GROUP,"type":"supergroup","title":"Тест"});
    let user = json!({"id":MEMBER,"first_name":"Участник"});
    let config = json!({});
    let ctx = g
        .app
        .context(&chat, &user, &Value::Null, &config, "user", 100);
    let token = session::new_id(ctx.bot);
    let (web, _) = ctx.web_task("turnstile", false, &token, 180).unwrap();
    let trial = json!({"trial":true,"providerTest":true,"guard":true,"mode":"turnstile","web":web,
        "user":user,"chat":chat,"message_id":77,"expires":280});
    g.app.store.put("trial:42", &trial, 280)?;
    session::register(&ctx, &trial)?;
    let submit = |verified| session::Submission {
        identity: auth::Identity {
            actor: MEMBER,
            group: None,
            issued: 100,
            query: None,
        },
        token: token.clone(),
        answer: json!({}),
        provider: verified,
        proof_fingerprint: Some("demo-only".into()),
    };
    let key = trial_key(GROUP, Provider::Turnstile);
    assert!(
        session::finish(&g.app, submit(Some(Provider::HCaptcha)), 119)
            .await
            .is_err()
    );
    assert!(g.app.store.get(&key, 119)?.is_null());
    let success = session::finish(&g.app, submit(Some(Provider::Turnstile)), 120).await?;
    assert_eq!(success["passed"], true);
    assert!(
        session::finish(&g.app, submit(Some(Provider::Turnstile)), 121)
            .await
            .is_err()
    );
    assert_eq!(g.app.store.get(&key, 122)?, 120);
    for (group, now, found) in [
        (GROUP, 122, true),
        (GROUP - 1, 122, false),
        (GROUP, 121 + 7 * 86400, false),
    ] {
        let page = g.app.guard_health(group, &config, now).await?;
        let body = text(&page["text"]);
        assert_eq!(
            body.contains("Cloudflare Turnstile · проба пройдена"),
            found,
            "{body}"
        );
        assert!(
            !body.contains("demo-only") && !body.contains(&token) && !body.contains("Участник")
        );
    }
    assert!(g.results().is_empty());
    Ok(())
}

async fn provider_request(g: &Guard, query: &str, now: i64) -> Result<Value> {
    let cfg = json!({"botGuard":true,"guardRules":true,"rules":"Правила",
        "guardTime":15,"guardPenalty":"ban","guardCaptcha":true,"guardMode":"math"});
    let mut state = g.challenge(cfg, query, now).await?;
    // Do not read production keys or contact a real provider in these tests.
    state["mode"] = json!("turnstile");
    g.app.store.put("captcha:-1001:42", &state, now + 15)?;
    Ok(state)
}

#[tokio::test]
async fn a_provider_outage_queues_the_request_without_penalties_or_an_automatic_pass() -> Result<()>
{
    use provider::Verdict;
    use tgmoderator::storage::AdmissionEvent as Event;
    for (verdict, expected, kind) in [
        (Verdict::Unavailable, "queue", Event::Interrupted),
        (Verdict::Rejected, "decline", Event::Expired),
    ] {
        let g = Guard::new()?;
        let state = provider_request(&g, "q", 100).await?;
        let input = submission(&state, json!({"rules":true,"token":"test-only"}));
        let result = session::process(&g.app, input, 113, async |_, _, _| verdict).await;
        assert!(result.is_err());
        let saved = g.app.store.get("captcha:-1001:42", 0)?;
        assert!(saved["verifyingUntil"].is_null() && !saved.to_string().contains("test-only"));
        g.app.sweep(116).await?;
        assert_eq!(g.results(), vec![expected]);
        assert_eq!(g.app.store.admission_stats(GROUP, 116, 1)?.count(kind), 1);
        if verdict == Verdict::Unavailable {
            assert!(!g.calls.borrow().iter().any(|(m, _)| matches!(
                m.as_str(),
                "banChatMember" | "approveChatJoinRequest" | "restrictChatMember"
            )));
        }
        assert!(g.app.store.get("verified:-1001:42", 0)?.is_null());
    }
    Ok(())
}

#[tokio::test]
async fn an_on_time_answer_can_finish_after_the_deadline_without_admitting_more_answers()
-> Result<()> {
    let g = Guard::new()?;
    let state = provider_request(&g, "q", 100).await?;
    let post = || submission(&state, json!({"rules":true,"token":"demo"}));
    let proof = session::process(&g.app, post(), 114, async |provider, token, session_id| {
        assert_eq!(provider, provider::Provider::Turnstile);
        assert_eq!(token, "demo");
        assert_eq!(session_id, text(&state["web"]["id"]));
        let clash = session::process(&g.app, post(), 114, async |_, _, _| {
            panic!("duplicate validation")
        })
        .await
        .unwrap_err();
        assert!(matches!(
            clash.downcast_ref::<session::CheckError>(),
            Some(session::CheckError::Pending)
        ));
        assert!(
            session::process(&g.app, post(), 115, async |_, _, _| panic!(
                "late validation"
            ))
            .await
            .is_err()
        );
        g.app.sweep(119).await.unwrap();
        assert!(g.results().is_empty());
        provider::Verdict::Accepted
    })
    .await?;
    assert_eq!(proof["passed"], true);
    assert!(
        session::process(&g.app, post(), 114, async |_, _, _| panic!("replay"))
            .await
            .is_err()
    );
    g.app.sweep(200).await?;
    assert_eq!(g.results(), vec!["approve"]);
    Ok(())
}

#[tokio::test]
async fn provider_responses_cannot_replace_a_newer_ticket_or_skip_acceptance_of_rules() -> Result<()>
{
    let g = Guard::new()?;
    let state = provider_request(&g, "q", 100).await?;
    for input in [
        json!({"rules":true,"token":""}),
        json!({"token":"example"}),
        json!({"rules":true,"token":"a".repeat(8193)}),
    ] {
        assert!(
            session::process(
                &g.app,
                submission(&state, input),
                101,
                async |_, _, _| panic!("invalid form")
            )
            .await
            .is_err()
        );
    }
    let old = submission(&state, json!({"rules":true,"token":"test"}));
    assert!(
        session::process(&g.app, old, 102, async |_, _, _| {
            provider_request(&g, "next", 105).await.unwrap();
            provider::Verdict::Accepted
        })
        .await
        .is_err()
    );
    assert_eq!(g.app.store.get("captcha:-1001:42", 106)?["query"], "next");
    assert!(g.results().is_empty());
    Ok(())
}

#[tokio::test]
async fn retry_after_an_outage_can_still_pass_or_explicitly_refuse_the_rules() -> Result<()> {
    for answer in [true, false] {
        let g = Guard::new()?;
        let state = provider_request(&g, "q", 100).await?;
        let first = submission(&state, json!({"rules":true,"token":"bad-connection"}));
        assert!(
            session::process(&g.app, first, 101, async |_, _, _| {
                provider::Verdict::Unavailable
            })
            .await
            .is_err()
        );
        let second = submission(&state, json!({"rules":answer,"token":"second-token"}));
        let result = session::process(&g.app, second, 103, async |_, _, _| {
            assert!(answer);
            provider::Verdict::Accepted
        })
        .await?;
        assert_eq!(result["passed"], answer);
        g.app.sweep(180).await?;
        assert_eq!(
            g.results(),
            vec![if answer { "approve" } else { "decline" }]
        );
    }
    Ok(())
}

#[tokio::test]
async fn native_rules_require_readable_content_and_project_only_public_text_and_links() -> Result<()>
{
    let g = Guard::new()?;
    let cfg = json!({"botGuard":true,"guardRules":true,"guardPenalty":"ban",
        "attachments":{"rules":{"type":"photo","file_id":"private-file"}}});
    let chat = json!({"id":GROUP,"type":"supergroup","title":"Книжный клуб"});
    let user = json!({"id":MEMBER,"first_name":"Гость"});
    let request = json!({"user_chat_id":42000,"query_id":"no-text"});
    let ctx = g.app.context(&chat, &user, &request, &cfg, "user", 100);
    assert!(
        ctx.native_guard(
            &request,
            "no-text",
            Some("https://example.org/check/".parse()?)
        )
        .await?
    );
    assert_eq!(g.results(), vec!["queue"]);
    assert!(g.app.store.get("captcha:-1001:42", 0)?.is_null());
    g.app.sweep(500).await?;
    assert!(
        !g.calls
            .borrow()
            .iter()
            .any(|(k, _)| matches!(k.as_str(), "banChatMember" | "sendChatJoinRequestWebApp"))
    );
    let (mut edited, dest) =
        crate::admission_menu::change(&cfg, "guardWebRules", Some("Только по теме, {NAME}."))
            .unwrap()
            .unwrap();
    assert_eq!(dest, "guard_rules");
    assert_eq!(edited["attachments"], cfg["attachments"]);
    assert!(edited["rules"].is_null());
    edited["buttons"] = json!({"rules":[[{"text":"Все пункты","url":"https://example.org/terms","callback_data":"ignore"}]]});
    let ticket = g.challenge(edited.clone(), "check-rules", 550).await?;
    let view = session::inspect(
        &g.app,
        text(&ticket["web"]["id"]),
        &identity("check-rules", 550),
        551,
    )?;
    assert_eq!(view["rules"], "Только по теме, Тест <&>.");
    assert_eq!(
        view["ruleLinks"],
        json!([{"text":"Все пункты","url":"https://example.org/terms"}])
    );
    assert!(!view.to_string().contains("private-file") && !view.to_string().contains("ignore"));
    let (reset, _) = crate::admission_menu::change(&edited, "guardWebRules", Some("-"))
        .unwrap()
        .unwrap();
    assert!(reset["guardWebRules"].is_null());
    assert!(!reset["buttons"]["rules"].is_null());
    Ok(())
}

/// Continue the group onboarding fixture through the same submission path as
/// the public API, with a deterministic provider in place of a network call.
pub(crate) async fn complete_group_provider(app: &App, mode: &str, token: &str) -> Result<()> {
    let identity = |actor| auth::Identity {
        actor,
        issued: 101,
        query: None,
        group: None,
    };
    assert!(session::inspect(app, token, &identity(MEMBER + 1), 102).is_err());
    let public = session::inspect(app, token, &identity(MEMBER), 102)?;
    assert_eq!(public["mode"], mode);
    assert_eq!(public["siteKey"], "example-public");
    assert!(!public.to_string().contains("example-private"));
    let post = || session::Submission {
        identity: identity(MEMBER),
        token: token.to_owned(),
        answer: json!({"token":"test-provider-response"}),
        provider: None,
        proof_fingerprint: None,
    };
    assert!(
        session::process(app, post(), 103, async |_, _, _| {
            provider::Verdict::Rejected
        })
        .await
        .is_err()
    );
    let result = session::process(app, post(), 104, async |provider, response, session| {
        assert_eq!(Some(provider), provider::Provider::parse(mode));
        assert_eq!(response, "test-provider-response");
        assert_eq!(session, token);
        provider::Verdict::Accepted
    })
    .await?;
    assert_eq!(result["passed"], true, "{result}");
    assert!(
        session::process(app, post(), 105, async |_, _, _| panic!(
            "duplicate verification"
        ))
        .await
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn primary_and_mirror_verify_each_others_requests_independently() -> Result<()> {
    const SECOND: &str = "888:BBBBBBBBBBBBBBBBBBBBBBBBB";
    let main = Guard::new()?;
    let mut mirror = Guard::new()?;
    mirror.app.bot = json!({"username":"OtherBot","id":888});
    crate::app::configure_mirror(&mut mirror.app.bot, "ExampleBot")?;
    let now = Utc::now().timestamp();
    let rules = |name| json!({"botGuard":true,"guardRules":true,"rules":name});
    let primary = main.challenge(rules("Основной"), "same", now).await?;
    let other = mirror.challenge(rules("Зеркало"), "same", now).await?;
    let primary_id = text(&primary["web"]["id"]);
    let mirror_id = text(&other["web"]["id"]);
    assert!(!session::mirror_id(primary_id));
    assert!(session::mirror_id(mirror_id));
    assert!(format!("verify_{mirror_id}").len() <= 64);
    assert!(!session::mirror_id("m_invalid"));
    assert!(!session::mirror_id(&format!("m_{mirror_id}")));

    let front = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let rear = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = front.local_addr()?;
    let dest = rear.local_addr()?;
    for target in [
        "0.0.0.0:8788",
        "192.0.2.1:80",
        "127.0.0.1:0",
        "https://example.org",
        &addr.to_string(),
    ] {
        assert!(relay::Relay::new(target, addr).is_err());
    }
    let proxy = relay::Relay::new(&dest.to_string(), addr)?;
    let http = reqwest::Client::builder().no_proxy().build()?;
    let call = |path: &str, session: &str, token: &str| {
        http.post(format!("http://{addr}/api/{path}"))
            .json(
                &json!({"session":session,"initData":signed_by(token,"same",MEMBER,now),
                "answer":{"rules":true}}),
            )
            .send()
    };
    let (signal, stop) = crate::Stop::channel();
    let check = async {
        for (id, right, wrong, label) in [
            (primary_id, TOKEN, SECOND, "Основной"),
            (mirror_id, SECOND, TOKEN, "Зеркало"),
        ] {
            let view = call("check", id, right).await?.json::<Value>().await?;
            assert_eq!(view["rules"], label);
            for route in ["check", "submit"] {
                let rejected = call(route, id, wrong).await?;
                assert_eq!(rejected.status(), 401);
                assert!(rejected.json::<Value>().await?["error"].is_string());
            }
        }
        assert!(main.results().is_empty() && mirror.results().is_empty());
        assert_eq!(
            call("submit", mirror_id, SECOND)
                .await?
                .json::<Value>()
                .await?["passed"],
            true
        );
        assert!(main.results().is_empty());
        assert_eq!(mirror.results(), vec!["approve"]);
        assert_eq!(call("submit", mirror_id, SECOND).await?.status(), 410);
        assert_eq!(
            call("submit", primary_id, TOKEN)
                .await?
                .json::<Value>()
                .await?["passed"],
            true
        );
        assert_eq!(main.results(), vec!["approve"]);
        assert_eq!(mirror.results(), vec!["approve"]);
        let _ = signal.send(true);
        Ok::<(), anyhow::Error>(())
    };
    tokio::time::timeout(Duration::from_secs(8), async {
        tokio::try_join!(
            serve_on(&main.app, TOKEN, front, Some(proxy), stop.clone()),
            serve_on(&mirror.app, SECOND, rear, None, stop),
            check,
        )?;
        Ok::<(), anyhow::Error>(())
    })
    .await?
}

#[tokio::test]
async fn an_offline_mirror_never_falls_back_to_the_main_bot() -> Result<()> {
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = closed.local_addr()?;
    let proxy = relay::Relay::new(&addr.to_string(), "127.0.0.1:0".parse()?)?;
    drop(closed);
    let (web, mut jobs) = state(TOKEN, Some(proxy));
    let body = json!({"session":format!("m_{}", "a".repeat(32)),
        "initData":signed("direct",MEMBER,Utc::now().timestamp())});
    assert_eq!(
        inspect(State(web.clone()), Json(body.clone()))
            .await
            .unwrap_err()
            .0,
        503
    );
    assert_eq!(submit(State(web), Json(body)).await.unwrap_err().0, 503);
    assert!(jobs.try_recv().is_err());
    Ok(())
}
