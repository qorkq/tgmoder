//! Native Telegram dice. No stakes, credits or external game service.
use crate::{
    api::Api,
    app::{App, Context, num, present, text},
    group_modes,
    moderation::{mention, name},
};
use anyhow::{Context as _, Result, ensure};
use rand::seq::SliceRandom;
use serde_json::{Value, json};

const MATCHES: [(&str, &str); 5] = [
    ("🎲", "Кости"),
    ("🎯", "Дартс"),
    ("🎳", "Боулинг"),
    ("⚽", "Футбол"),
    ("🏀", "Баскетбол"),
];
const TTL: i64 = 300;
const STALE: &str = "Эта кнопка устарела. Начните новую игру командой /game.";

fn player(user: &Value) -> Value {
    json!({"id":user["id"],"name":name(user)})
}

fn button(token: &str, label: &str, action: &str) -> Value {
    json!({"text":label,"callback_data":format!("play:{token}:{action}")})
}

fn prompt(token: &str, game: &Value) -> Value {
    let host = mention(&game["host"]);
    let mut keys = vec![];
    let mut body = if let Some(mode) = game["mode"].as_u64().and_then(|i| MATCHES.get(i as usize)) {
        let title = format!("{} <b>{}</b>", mode.0, mode.1);
        if game["guest"].is_null() {
            keys.push(json!([button(token, "🙋 Принять вызов", "join")]));
            format!(
                "{title}\n\n{host} приглашает сыграть. У каждого по одной попытке. Победит тот, кто наберёт больше очков."
            )
        } else {
            let guest = mention(&game["guest"]);
            if let Some(first) = game["first"].as_i64() {
                keys.push(json!([button(
                    token,
                    &format!("{} Мой ход", mode.0),
                    "second"
                )]));
                format!("{title}\n\n{host} — {first}\n{guest} — ваш ход!")
            } else {
                keys.push(json!([button(
                    token,
                    &format!("{} Мой ход", mode.0),
                    "first"
                )]));
                format!("{title}\n\n{host} — ваш ход!\n{guest} — второй игрок.")
            }
        }
    } else {
        for (i, (emoji, title)) in MATCHES.iter().enumerate() {
            keys.push(json!([button(
                token,
                &format!("{emoji} {title}"),
                &i.to_string()
            )]));
        }
        format!(
            "🎮 <b>Игра на двоих</b>\n\n{host}, выберите игру. Принять вызов может другой участник группы."
        )
    };
    keys.push(json!([button(token, "Отменить игру", "cancel")]));
    body.push_str("\n\nНа каждый шаг даётся 5 минут.");
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":keys}})
}

async fn roll(api: &Api, chat: i64, thread: &Value, emoji: &str) -> Result<i64> {
    let mut body = json!({"chat_id":chat,"emoji":emoji,"disable_notification":true});
    if thread.is_number() {
        body["message_thread_id"] = thread.clone();
    }
    let result = api.call("sendDice", body).await?;
    let dice = &result["dice"];
    let max = match emoji {
        "🎰" => 64,
        "⚽" | "🏀" => 5,
        _ => 6,
    };
    let value = num(&dice["value"]);
    ensure!(
        dice["emoji"] == emoji && (1..=max).contains(&value),
        "Telegram не вернул результат броска."
    );
    Ok(value)
}

impl Context<'_> {
    pub(crate) async fn game_command(&self, which: &str, args: &str) -> Result<()> {
        self.require_authority(which).await?;
        let topic = if self.message["is_topic_message"] == true {
            &self.message["message_thread_id"]
        } else {
            &Value::Null
        };
        match which {
            "lotteria" => self.draw_member().await?,
            "slot" => {
                roll(self.api, self.group(), topic, "🎰").await?;
            }
            "dice" => {
                let count = match args.trim() {
                    "" | "1" => 1,
                    "2" => 2,
                    "3" => 3,
                    "4" => 4,
                    _ => {
                        self.send("Укажите от 1 до 4 кубиков. Например, /dice 3.", json!({}))
                            .await?;
                        return Ok(());
                    }
                };
                let mut values = vec![];
                for _ in 0..count {
                    values.push(roll(self.api, self.group(), topic, "🎲").await?);
                }
                if count > 1 {
                    let terms = values
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(" + ");
                    self.send(
                        &format!("🎲 {terms} = {}", values.iter().sum::<i64>()),
                        json!({}),
                    )
                    .await?;
                }
            }
            "game" => {
                let token = format!("{:016x}", rand::random::<u64>());
                let mut game =
                    json!({"host":player(self.user),"group":self.group(),"thread":topic});
                let mut view = prompt(&token, &game);
                let body = view["text"].take();
                let msg = self.send(text(&body), view).await?;
                game["message"] = msg["message_id"].clone();
                self.store
                    .put(&format!("play:{token}"), &game, self.now + TTL)?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    async fn draw_member(&self) -> Result<()> {
        let group = self.group();
        let size = self
            .api
            .call("getChatMemberCount", json!({"chat_id":group}))
            .await?
            .as_i64()
            .filter(|n| *n > 0)
            .context("Telegram не вернул число участников.")?;
        if size > 500 {
            self.send(
                "Жеребьёвка доступна только в группах до 500 участников.",
                json!({}),
            )
            .await?;
            return Ok(());
        }
        let mut users = self.store.draw_candidates(group)?;
        users.shuffle(&mut rand::rng());
        // A random permutation followed by rejection of ineligible users
        // does not favour the oldest or the most active group members.
        for id in users.into_iter().take(12) {
            if id == num(&self.bot["id"])
                || !self
                    .store
                    .get(&format!("captcha:{group}:{id}"), 0)?
                    .is_null()
            {
                continue;
            }
            let member = self
                .api
                .call("getChatMember", json!({"chat_id":group,"user_id":id}))
                .await?;
            let user = &member["user"];
            if present(&member) && user["id"] == id && user["is_bot"] != true {
                self.send(
                    &format!(
                        "🎉 По жребию выбран {}.\n\nУчаствуют известные боту участники группы.",
                        mention(user)
                    ),
                    json!({"parse_mode":"HTML"}),
                )
                .await?;
                return Ok(());
            }
        }
        self.send("Не удалось выбрать участника. Попросите участников написать в чат и повторите /lotteria.",json!({})).await?;
        Ok(())
    }
}

impl App {
    pub(crate) async fn play(&self, q: &Value, now: i64) -> Result<String> {
        let m = &q["message"];
        let group = num(&m["chat"]["id"]);
        let user = &q["from"];
        let uid = num(&user["id"]);
        let (key, action) = text(&q["data"]).rsplit_once(':').context(STALE)?;
        let token = key
            .strip_prefix("play:")
            .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context(STALE)?;
        let old = self.store.get(key, now)?;
        ensure!(
            group < 0
                && old["group"] == group
                && old["message"] == m["message_id"]
                && m["message_id"].is_number()
                && old["busy"] != true
                && user["is_bot"] != true,
            STALE
        );
        let host = old["host"]["id"] == uid;
        let guest = old["guest"]["id"] == uid;
        let config = self.config(group)?;
        let role = self.role(group, uid).await?;
        let ctx = self.context(&m["chat"], user, m, &config, &role, now);
        if action == "cancel" {
            ensure!(
                host || guest || ctx.allowed("game"),
                "Нельзя отменить чужую игру."
            );
            ensure!(self.store.remove_state(key, &old)?, STALE);
            self.edit(m, json!({"text":"Игра отменена."})).await?;
            return Ok(String::new());
        }
        ensure!(
            self.store
                .get(&format!("captcha:{group}:{uid}"), 0)?
                .is_null(),
            "Проверка ещё не пройдена."
        );
        if host {
            ctx.require_authority("game").await?;
        }
        let mut next = old.clone();
        let Some((emoji, title)) = old["mode"].as_u64().and_then(|i| MATCHES.get(i as usize))
        else {
            ensure!(host, "Выбрать игру может только инициатор.");
            let mode = action
                .parse::<usize>()
                .ok()
                .filter(|n| *n < MATCHES.len())
                .context(STALE)?;
            next["mode"] = json!(mode);
            self.advance_match(m, key, token, &old, &next, now).await?;
            return Ok(String::new());
        };
        if !host {
            ensure!(
                !group_modes::quiet(&config, now) || ctx.allowed("game"),
                "В группе включён режим тишины."
            );
            let live = self
                .api
                .call("getChatMember", json!({"chat_id":group,"user_id":uid}))
                .await?;
            ensure!(
                present(&live) && live["user"]["id"] == uid && live["can_send_messages"] != false,
                "Нельзя играть во время мута."
            );
        }
        if action == "join" {
            ensure!(old["guest"].is_null(), STALE);
            ensure!(!host, "Нельзя принять собственный вызов.");
            next["guest"] = player(user);
            self.advance_match(m, key, token, &old, &next, now).await?;
            return Ok(String::new());
        }
        ensure!(
            !old["guest"].is_null()
                && ((action == "first" && host && old["first"].is_null())
                    || (action == "second" && guest && old["first"].is_number())),
            "Сейчас ход другого игрока."
        );
        // Reserve before sendDice. An ambiguous timeout must not allow a reroll.
        let mut reserved = old.clone();
        reserved["busy"] = json!(true);
        ensure!(
            self.store.replace_state(key, &old, &reserved, now + TTL)?,
            STALE
        );
        let result = match roll(&self.api, group, &old["thread"], emoji).await {
            Ok(value) => value,
            Err(error) => {
                self.store.remove_state(key, &reserved)?;
                let _=self.edit(m,json!({"text":"Telegram не подтвердил бросок. Начните новую игру командой /game."})).await;
                return Err(error);
            }
        };
        if action == "first" {
            next["first"] = json!(result);
            self.advance_match(m, key, token, &reserved, &next, now)
                .await?;
        } else {
            ensure!(self.store.remove_state(key, &reserved)?, STALE);
            let first = num(&old["first"]);
            let a = mention(&old["host"]);
            let b = mention(&old["guest"]);
            let outcome = match first.cmp(&result) {
                std::cmp::Ordering::Equal => "Ничья!".to_owned(),
                std::cmp::Ordering::Greater => format!("🏆 Победа за {a}!"),
                std::cmp::Ordering::Less => format!("🏆 Победа за {b}!"),
            };
            let body =
                format!("{emoji} <b>{title}</b>\n\n{a} — {first}\n{b} — {result}\n\n{outcome}");
            self.edit(m, json!({"text":body,"parse_mode":"HTML"}))
                .await?;
        }
        Ok(String::new())
    }

    async fn advance_match(
        &self,
        m: &Value,
        key: &str,
        token: &str,
        old: &Value,
        next: &Value,
        now: i64,
    ) -> Result<()> {
        ensure!(self.store.replace_state(key, old, next, now + TTL)?, STALE);
        if let Err(e) = self.edit(m, prompt(token, next)).await {
            self.store.remove_state(key, next)?;
            return Err(e);
        }
        Ok(())
    }
}
