mod actions;
mod admission;
mod admission_menu;
mod api;
mod app;
mod authority;
mod blocked_media;
mod challenges;
mod cleanup;
mod groups;
mod guard_status;
mod image_challenge;
mod local_models;
mod media_scan;
mod member_cards;
mod mentions;
mod menu;
mod moderation;
mod multi;
mod mute;
mod panel;
mod permissions;
mod personal;
mod reactions;
mod repeat;
mod reports;
mod rich_text;
mod rosters;
mod router;
mod templates;
#[cfg(test)]
mod tests;
mod translation;
mod users;
mod warning_panel;
mod web;
mod web_config;

use anyhow::{Context as _, Result, ensure};
use api::Api;
use app::{App, num, text};
use chrono::Utc;
use serde_json::{Value, json};
use std::time::Duration;
use tgmoderator::{settings, storage::Store};
use tokio::time::{self, MissedTickBehavior};

const UPDATES: &[&str] = &[
    "message",
    "edited_message",
    "my_chat_member",
    "chat_member",
    "chat_join_request",
    "callback_query",
];

impl App {
    async fn sweep(&self, now: i64) -> Result<()> {
        self.store.expire_roles(now)?;
        self.store.expire_warnings(now)?;
        self.sweep_sanctions(now).await?;
        self.sweep_reactions(now).await?;
        self.sweep_deletions(now).await?;
        self.sweep_users(now).await?;
        for (key, challenge) in self.store.due("captcha:", now)? {
            let chat = &challenge["chat"];
            let config = self.config(num(&chat["id"]))?;
            let ctx = self.context(chat, &challenge["user"], &Value::Null, &config, "user", now);
            match ctx.expire(&challenge).await {
                Ok(()) => {
                    self.store.remove_state(&key, &challenge)?;
                }
                Err(e) => {
                    eprintln!("Не удалось завершить проверку: {e}");
                    if now - num(&challenge["expires"]) >= 240 {
                        self.store.remove_state(&key, &challenge)?;
                    } else {
                        self.store
                            .replace_state(&key, &challenge, &challenge, now + 15)?;
                    }
                }
            }
        }
        self.sweep_repeats(now).await?;
        Ok(())
    }

    async fn poll(&self) -> Result<()> {
        let now = Utc::now().timestamp();
        for chat in self.store.configured_chats()? {
            self.schedule_repeats(chat, &self.config(chat)?, now)?;
        }
        let mut tick = time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_cleanup = 0;
        let key = format!("offset:{}", self.bot["id"]);
        let mut offset = num(&self.store.get(&key, Utc::now().timestamp())?);
        let mut failures = 0;
        let mut connected = false;
        loop {
            let call = self.api.call(
                "getUpdates",
                json!({"timeout":if connected {30} else {0},"offset":offset,"allowed_updates":UPDATES}),
            );
            tokio::pin!(call);
            let result = loop {
                tokio::select! {
                    res=&mut call=>break res,
                    _=tick.tick()=>{
                        let now=Utc::now().timestamp();
                        self.sweep(now).await?;
                        if now-last_cleanup>=300 {self.store.cleanup(now)?;last_cleanup=now;}
                    }
                }
            };
            let batch = match result {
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
                    if e.to_string().contains("409") || e.to_string().contains("401") {
                        return Err(e);
                    }
                    time::sleep(Duration::from_secs(1 << failures)).await;
                    continue;
                }
            };
            for update in batch
                .as_array()
                .context("Telegram вернул некорректный список обновлений")?
            {
                let Some(id) = update["update_id"].as_i64() else {
                    continue;
                };
                if id < offset {
                    continue;
                }
                let now = Utc::now().timestamp();
                if let Err(e) = self.update(update, now).await {
                    eprintln!("Не удалось обработать событие {id}: {e}");
                }
                // Do not replay actions after restarts. Telegram may randomize
                // the next ID after a week without updates.
                offset = id + 1;
                self.store.put(&key, &json!(offset), now + 6 * 86400)?;
            }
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
    let bot = api.call("getMe", json!({})).await?;
    let enable =
        std::env::var("TG_GUARD_QUERIES").is_ok_and(|v| matches!(v.trim(), "true" | "1" | "yes"));
    let bot = match guard_status::enable(&api, &bot, enable).await {
        Ok(me) => me,
        Err(e) => {
            eprintln!("Не удалось включить поддержку стража: {e}");
            bot
        }
    };
    let webhook = api.call("getWebhookInfo", json!({})).await?;
    ensure!(
        text(&webhook["url"]).is_empty(),
        "Уже подключён webhook. Остановите его перед запуском."
    );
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
    tokio::select! {
        result=app.poll()=>result,
        result=app.multi_loop()=>result,
        result=web::serve(&app,token.trim())=>result,
        result=local_models::run(&app,path,rx)=>result,
        _=shutdown()=>Ok(())
    }
}
