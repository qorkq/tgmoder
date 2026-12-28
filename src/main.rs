mod account_status;
mod actions;
mod admission;
mod admission_menu;
mod api;
mod app;
mod article_template;
mod audit;
mod authority;
mod backup;
mod blacklists;
mod blocked_media;
mod bot_additions;
mod challenges;
mod channel_roles;
mod cleanup;
mod dispatch;
mod entry_limits;
mod entry_policy;
mod games;
mod group_modes;
mod group_status;
mod groups;
mod guard_status;
mod image_challenge;
mod instant_worker;
mod invite_gate;
mod invites;
mod join_deadline;
mod link_lookup;
mod local_models;
mod media_scan;
mod member_cards;
mod membership_chart;
mod mentions;
mod menu;
mod moderation;
mod multi;
mod multisend;
mod mute;
mod named_roles;
mod newcomers;
mod night_notices;
mod panel;
mod permissions;
mod personal;
mod profile_reminders;
mod quick_exit;
mod reactions;
mod repeat;
mod reports;
mod rich_text;
mod rosters;
mod router;
mod sender_chats;
mod statistics;
mod subscriptions;
mod telegram_admin;
mod templates;
#[cfg(test)]
mod tests;
mod translation;
mod trial;
mod trusted_channels;
mod users;
mod view_counter;
mod warning_panel;
mod web;
mod web_config;
mod zone_editor;

use anyhow::{Context as _, Result};
use api::Api;
use app::{App, num, text};
use chrono::Utc;
use serde_json::{Value, json};
use std::time::Duration;
use tgmoderator::{settings, storage::Store};
use tokio::time::{self, MissedTickBehavior};

/// Only interrupt waits for new work. Once a Telegram operation starts, finish
/// its handler and record the cursor before closing the database.
#[derive(Clone)]
pub(crate) struct Stop(tokio::sync::watch::Receiver<bool>);
impl Stop {
    fn channel() -> (tokio::sync::watch::Sender<bool>, Self) {
        let (sender, receiver) = tokio::sync::watch::channel(false);
        (sender, Self(receiver))
    }
    fn requested(&self) -> bool {
        *self.0.borrow()
    }
    async fn wait(&self) {
        let mut rx = self.0.clone();
        let _ = rx.wait_for(|requested| *requested).await;
    }
}

const UPDATES: &[&str] = &[
    "message",
    "edited_message",
    "my_chat_member",
    "chat_member",
    "chat_join_request",
    "callback_query",
];

impl App {
    async fn finish_expired(&self, key: String, challenge: Value, now: i64) -> Result<()> {
        let chat = &challenge["chat"];
        let config = self.config(num(&chat["id"]))?;
        let ctx = self.context(chat, &challenge["user"], &Value::Null, &config, "user", now);
        match ctx.expire(&challenge).await {
            Ok(()) => {
                // Also discard malformed legacy jobs which have no nonce.
                self.store.remove_state(&key, &challenge)?;
            }
            Err(e) => {
                ctx.admission_event(tgmoderator::storage::AdmissionEvent::Error);
                eprintln!("Не удалось завершить проверку: {e}");
                if now - num(&challenge["expires"]) >= 240 {
                    self.store.remove_state(&key, &challenge)?;
                } else {
                    let wait = api::retry_after(&e).unwrap_or(15);
                    self.store
                        .replace_state(&key, &challenge, &challenge, now + wait)?;
                }
            }
        }
        Ok(())
    }

    async fn expire_challenges(&self, now: i64) -> Result<()> {
        use futures_util::{StreamExt, stream};
        // Every key is a different applicant. A failed operation is rescheduled
        // independently and must not cancel another in-flight Telegram call.
        let work = self.store.due("captcha:", now)?;
        let mut results = stream::iter(work)
            .map(|(key, state)| self.finish_expired(key, state, now))
            .buffer_unordered(8);
        let mut error = None;
        while let Some(answer) = results.next().await {
            if let Err(e) = answer {
                error.get_or_insert(e);
            }
        }
        error.map_or(Ok(()), Err)
    }

    async fn challenge_timers(&self, stop: &Stop) -> Result<()> {
        // Do not queue a captcha deadline behind deletion batches, broadcasts
        // or statistics calls. Only one pass can hold a given ticket at a time.
        let mut tick = time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _=stop.wait()=>return Ok(()),
                _=tick.tick()=>{}
            }
            self.expire_challenges(Utc::now().timestamp()).await?;
        }
    }

    #[cfg(test)]
    async fn sweep(&self, now: i64) -> Result<()> {
        self.expire_challenges(now).await?;
        self.background_sweep(now).await
    }

    async fn background_sweep(&self, now: i64) -> Result<()> {
        self.store.expire_roles(now)?;
        self.store.expire_warnings(now)?;
        self.sweep_sanctions(now).await?;
        self.sweep_reactions(now).await?;
        self.sweep_deletions(now).await?;
        self.sweep_users(now).await?;
        self.expire_trials(now).await?;
        self.sweep_night(now).await?;
        self.sweep_repeats(now).await?;
        self.sample_groups(now).await?;
        Ok(())
    }

    async fn maintenance(&self, stop: &Stop) -> Result<()> {
        let now = Utc::now().timestamp();
        for chat in self.store.configured_chats()? {
            self.schedule_repeats(chat, &self.config(chat)?, now)?;
        }
        let mut tick = time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_cleanup = 0;
        loop {
            tokio::select! {
                biased;
                _=stop.wait()=>return Ok(()),
                _=tick.tick()=>{}
            }
            let now = Utc::now().timestamp();
            self.background_sweep(now).await?;
            if now - last_cleanup >= 300 {
                self.store.cleanup(now)?;
                last_cleanup = now;
            }
        }
    }

    async fn poll(&self, stop: &Stop) -> Result<()> {
        let key = format!("offset:{}", self.bot["id"]);
        let mut offset = num(&self.store.get(&key, Utc::now().timestamp())?);
        let mut failures = 0;
        let mut connected = false;
        loop {
            let call = self.api.call(
                "getUpdates",
                json!({"timeout":if connected {30} else {0},"offset":offset,"allowed_updates":UPDATES}),
            );
            let response = tokio::select! {
                biased;
                _=stop.wait()=>return Ok(()),
                response=call=>response,
            };
            let batch = match response {
                Ok(v) => {
                    if !connected {
                        eprintln!("Telegram принимает запросы на получение обновлений.");
                        connected = true;
                    }
                    failures = 0;
                    v
                }
                Err(e) => {
                    failures = (failures + 1).min(5);
                    eprintln!("Опрос Telegram: {e}");
                    if api::rejected(&e, "getUpdates", 409) || api::rejected(&e, "getUpdates", 401)
                    {
                        return Err(e);
                    }
                    let wait = api::retry_after(&e).unwrap_or(1 << failures);
                    tokio::select! {
                        _=stop.wait()=>return Ok(()),
                        _=time::sleep(Duration::from_secs(wait as u64))=>{}
                    }
                    continue;
                }
            };
            offset = self
                .dispatch_batch(
                    batch
                        .as_array()
                        .context("Telegram вернул некорректный список обновлений")?,
                    &key,
                    offset,
                    stop,
                )
                .await?;
        }
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM");
        tokio::select! { _=term.recv()=>{}, _=tokio::signal::ctrl_c()=>{} }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let token = std::env::var("BOT_TOKEN").context("Укажите BOT_TOKEN")?;
    let api = Api::new(token.trim())?;
    let closing = shutdown();
    tokio::pin!(closing);
    let bot = tokio::select! {
        biased;
        _=&mut closing=>return Ok(()),
        result=api.startup()=>result?,
    };
    let enable =
        std::env::var("TG_GUARD_QUERIES").is_ok_and(|v| matches!(v.trim(), "true" | "1" | "yes"));
    let mut bot = match guard_status::enable(&api, &bot, enable).await {
        Ok(me) => me,
        Err(e) => {
            eprintln!("Не удалось включить поддержку стража: {e}");
            bot
        }
    };
    if let Some(source) = std::env::var_os("TG_MIRROR_OF") {
        app::configure_mirror(&mut bot, &source.to_string_lossy())?;
    }
    let db = std::env::var("DATABASE_PATH").unwrap_or_else(|_| "moderator.sqlite3".into());
    let path = local_models::configured();
    let (queue, rx) = tokio::sync::mpsc::channel(10);
    let app = App {
        models: path.as_ref().map(|_| queue),
        api,
        store: Store::open(&db)?,
        bot,
    };
    if let Err(e) = menu::initialize(&app.api).await {
        eprintln!("Не удалось настроить меню команд: {e}");
    }
    eprintln!(
        "Бот @{} подключён. Получаю обновления.",
        text(&app.bot["username"])
    );
    let (signal, stop) = Stop::channel();
    let (poll_finished, drain) = tokio::sync::oneshot::channel();
    let work = async {
        let polling = async {
            let outcome = app.poll(&stop).await;
            let _ = poll_finished.send(());
            outcome
        };
        tokio::try_join!(
            polling,
            app.maintenance(&stop),
            app.challenge_timers(&stop),
            app.multi_loop(&stop),
            web::serve(&app, token.trim(), stop.clone()),
            local_models::run(&app, path, rx, drain)
        )?;
        Ok::<(), anyhow::Error>(())
    };
    tokio::pin!(work);
    tokio::select! {
        result=&mut work=>return result,
        _=&mut closing=>{let _=signal.send(true);}
    }
    match time::timeout(Duration::from_secs(45), work).await {
        Ok(result) => {
            if result.is_ok() {
                eprintln!("Обработка текущих запросов завершена.");
            }
            result
        }
        Err(_) => {
            eprintln!(
                "Время завершения запросов истекло. Продолжу с сохранённой позиции при запуске."
            );
            Ok(())
        }
    }
}
