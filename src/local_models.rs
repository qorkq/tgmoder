//! Bounded, non-blocking handoff to the local model socket. The consumer is
//! polled independently of getUpdates, group timers and Mini App callbacks.
use crate::{
    app::{App, Context, num},
    media_scan::Scan,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    time::timeout,
};

pub(crate) enum Job {
    Translate(Translation),
    Media(Scan),
}
pub(crate) struct Translation {
    user: i64,
    group: i64,
    reply: i64,
    topic: Option<i64>,
    target: String,
    input: String,
    at: i64,
}
pub(crate) type Sender = mpsc::Sender<Job>;

pub(crate) fn configured() -> Option<PathBuf> {
    std::env::var_os("TGMODER_MODELS_SOCKET")
        .map(PathBuf::from)
        .filter(|p| cfg!(unix) && p.is_absolute())
}

#[cfg(unix)]
pub(crate) async fn request(path: &Path, kind: u8, payload: &[u8]) -> Result<Value> {
    use tokio::net::UnixStream;
    timeout(Duration::from_secs(18), async {
        let mut connection = UnixStream::connect(path).await?;
        connection.write_all(b"TGM1").await?;
        connection.write_u8(kind).await?;
        connection.write_u32(payload.len().try_into()?).await?;
        connection.write_all(payload).await?;
        let size = connection.read_u32().await? as usize;
        ensure!(
            (2..=128 * 1024).contains(&size),
            "Недопустимый размер ответа"
        );
        let mut bytes = vec![0; size];
        connection.read_exact(&mut bytes).await?;
        let value: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            value.is_object() && value["error"].is_null(),
            "Не удалось обработать входные данные"
        );
        Ok(value)
    })
    .await?
}

#[cfg(not(unix))]
pub(crate) async fn request(_: &Path, _: u8, _: &[u8]) -> Result<Value> {
    anyhow::bail!("Локальный обработчик работает через Unix-сокет")
}

impl Context<'_> {
    pub(crate) fn queue_translation(&self, target: &str, input: &str) -> Result<bool> {
        let Some(queue) = self.models else {
            return Ok(false);
        };
        if !matches!(target, "en" | "ru") {
            return Ok(false);
        }
        let reply = num(&self.message["reply_to_message"]["message_id"]);
        ensure!(
            reply > 0 && input.encode_utf16().count() <= 4096,
            "Ответьте на текстовое сообщение."
        );
        let job = Translation {
            group: self.group(),
            user: self.actor(),
            reply,
            topic: (self.message["is_topic_message"] == true)
                .then(|| self.message["message_thread_id"].as_i64())
                .flatten(),
            target: target.into(),
            input: input.into(),
            at: self.now,
        };
        queue
            .try_send(Job::Translate(job))
            .map_err(|_| anyhow::anyhow!("Переводчик занят. Повторите запрос немного позже."))?;
        Ok(true)
    }
}

impl Translation {
    pub(crate) async fn process(self, app: &App, path: &Path) -> Result<()> {
        let target = &self.target;
        let kind = if target == "ru" { 2 } else { 3 };
        let answer = if chrono::Utc::now().timestamp() - self.at > 60 {
            None
        } else {
            request(path, kind, self.input.as_bytes()).await.ok()
        };
        let translated = answer
            .as_ref()
            .and_then(|v| v["translatedText"].as_str())
            .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 16000);
        let config = app.config(self.group)?;
        let restricted = config["adminOnly"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|v| v == "translate"));
        if config["accessTranslate"] == "off" {
            return Ok(());
        }
        if restricted || config["accessTranslate"] == "admin" {
            let role = app.role(self.group, self.user).await?;
            if !crate::app::admin(&role) && (restricted || role != "moderator") {
                return Ok(());
            }
        }
        let chat = json!({"id":self.group});
        let user = json!({"id":self.user});
        let msg = json!({"chat":chat,"reply_to_message":{"message_id":self.reply},
            "is_topic_message":self.topic.is_some(),"message_thread_id":self.topic});
        app.context(&chat, &user, &msg, &config, "user", self.at)
            .send_translation(translated, target)
            .await
    }
}

pub(crate) async fn run(
    app: &App,
    path: Option<PathBuf>,
    mut rx: mpsc::Receiver<Job>,
    mut drain: tokio::sync::oneshot::Receiver<()>,
) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    loop {
        let job = tokio::select! {
            _=&mut drain, if !rx.is_closed()=>{rx.close();continue;},
            job=rx.recv()=>match job {Some(job)=>job,None=>return Ok(())},
        };
        let result = match job {
            Job::Translate(t) => t.process(app, &path).await,
            Job::Media(media) => media.process(app, &path).await,
        };
        if let Err(e) = result {
            eprintln!("Обработка локальной модели: {e}");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn local_socket_sends_only_the_requested_data_and_bounds_responses() -> Result<()> {
        use tokio::net::UnixListener;
        let path = std::env::temp_dir().join(format!("tg-{:016x}.sock", rand::random::<u64>()));
        let server = UnixListener::bind(&path)?;
        let service = async {
            for i in 0..3 {
                let (mut client, _) = server.accept().await.unwrap();
                let mut header = [0; 9];
                client.read_exact(&mut header).await.unwrap();
                assert_eq!(&header, b"TGM1\x02\0\0\0\x05");
                let mut data = [0; 5];
                client.read_exact(&mut data).await.unwrap();
                assert_eq!(&data, b"Hello");
                if i == 2 {
                    client.write_u32(u32::MAX).await.unwrap();
                    continue;
                }
                let body = if i == 0 {
                    json!({"translatedText":"Привет"})
                } else {
                    json!({"error":"bad"})
                }
                .to_string();
                client.write_u32(body.len() as u32).await.unwrap();
                client.write_all(body.as_bytes()).await.unwrap();
            }
        };
        let client = async {
            assert_eq!(
                request(&path, 2, b"Hello").await.unwrap()["translatedText"],
                "Привет"
            );
            for _ in 0..2 {
                assert!(request(&path, 2, b"Hello").await.is_err());
            }
        };
        tokio::join!(service, client);
        std::fs::remove_file(path)?;
        Ok(())
    }
}
