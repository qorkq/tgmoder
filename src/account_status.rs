//! The ordinary User object in the Bot API does not include a deletion
//! flag. With application credentials, ask Telegram via users.getUsers as
//! this same bot. No phone login and no second consumer of group updates.
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

const UNAVAILABLE: &str =
    "Не удалось проверить статус аккаунтов. Исключение участников остановлено.";

#[cfg(test)]
type Lookup = Box<dyn Fn(&[i64]) -> Result<Vec<i64>>>;

#[derive(Default)]
pub(crate) struct Accounts {
    #[cfg(all(feature = "account-check", unix))]
    telegram: Option<mtproto::Reader>,
    #[cfg(test)]
    pub(crate) lookup: Option<Lookup>,
}

impl Accounts {
    pub(crate) fn new(_token: &str) -> Self {
        Self {
            #[cfg(all(feature = "account-check", unix))]
            telegram: mtproto::Reader::configured(_token),
            #[cfg(test)]
            lookup: None,
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        #[cfg(all(feature = "account-check", unix))]
        let enabled = self.telegram.is_some();
        #[cfg(not(all(feature = "account-check", unix)))]
        let enabled = false;
        #[cfg(test)]
        let enabled = enabled || self.lookup.is_some();
        enabled
    }

    pub(crate) async fn deleted(&self, ids: &[i64]) -> Result<BTreeSet<i64>> {
        let requested = ids.iter().copied().collect::<BTreeSet<_>>();
        ensure!(
            !ids.is_empty()
                && ids.len() <= 100
                && requested.len() == ids.len()
                && requested.iter().all(|id| (1..(1_i64 << 52)).contains(id)),
            UNAVAILABLE
        );
        let results = self
            .query(ids)
            .await
            .map_err(|_| anyhow::anyhow!(UNAVAILABLE))?;
        let found: BTreeSet<_> = results.iter().copied().collect();
        ensure!(
            results.len() == found.len() && found.is_subset(&requested),
            UNAVAILABLE
        );
        Ok(found)
    }

    async fn query(&self, _ids: &[i64]) -> Result<Vec<i64>> {
        #[cfg(test)]
        if let Some(call) = &self.lookup {
            return call(_ids);
        }
        #[cfg(all(feature = "account-check", unix))]
        if let Some(reader) = &self.telegram {
            return reader.query(_ids).await;
        }
        anyhow::bail!(UNAVAILABLE)
    }
}

#[cfg(all(feature = "account-check", unix))]
mod mtproto {
    use super::*;
    use anyhow::Context;
    use grammers_client::{Client, tl};
    use grammers_mtsender::{ConnectionParams, NoRetries, SenderPool};
    use grammers_session::{Session, SessionData, storages::MemorySession, types::DcOption};
    use std::{
        env, fs,
        io::ErrorKind,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        sync::Arc,
        time::Duration,
    };
    use tokio::{sync::OnceCell, time::timeout};

    pub(super) struct Reader {
        client: OnceCell<Connection>,
        id: i32,
        hash: String,
        token: String,
        bot: i64,
        path: PathBuf,
    }

    struct Runner(tokio::task::JoinHandle<()>);
    impl Drop for Runner {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    struct Connection {
        client: Client,
        _runner: Runner,
    }

    fn load_dc(path: &Path) -> Result<SessionData> {
        let mut data = SessionData::default();
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(data),
            Err(_) => anyhow::bail!(UNAVAILABLE),
            Ok(meta) => ensure!(
                meta.is_file() && meta.permissions().mode() & 0o077 == 0 && meta.len() <= 4096,
                UNAVAILABLE
            ),
        }
        let stored: DcOption = serde_json::from_slice(&fs::read(path)?)?;
        // Do not let an edited file direct bot authentication to a different
        // host. Use only the data centre addresses shipped by the library.
        let dc = data.dc_options.get_mut(&stored.id).context(UNAVAILABLE)?;
        ensure!(stored.auth_key.is_some(), UNAVAILABLE);
        dc.auth_key = stored.auth_key;
        data.home_dc = stored.id;
        Ok(data)
    }

    fn save_dc(path: &Path, dc: &DcOption) -> Result<()> {
        ensure!(dc.auth_key.is_some(), UNAVAILABLE);
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        serde_json::to_writer(tmp.as_file_mut(), dc)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)
            .map_err(|_| anyhow::anyhow!(UNAVAILABLE))?;
        Ok(())
    }

    impl Reader {
        pub(super) fn configured(token: &str) -> Option<Self> {
            // Unit tests never log into an operator's bot.
            if cfg!(test) {
                return None;
            }
            let id = env::var("TG_API_ID")
                .ok()?
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|v| *v > 0)?;
            let hash = env::var("TG_API_HASH").ok()?.trim().to_string();
            if hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let bot = token
                .split_once(':')?
                .0
                .parse::<i64>()
                .ok()
                .filter(|v| *v > 0)?;
            let mut path = env::var_os("DATABASE_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|| "moderator.sqlite3".into());
            path.set_file_name(format!("accounts-{bot}.tg-session"));
            Some(Self {
                client: OnceCell::new(),
                id,
                hash,
                token: token.into(),
                bot,
                path,
            })
        }

        async fn connect(&self) -> Result<Connection> {
            let session = Arc::new(MemorySession::from(load_dc(&self.path)?));
            let params = ConnectionParams {
                retry_policy: Box::new(NoRetries),
                ..Default::default()
            };
            let SenderPool {
                runner,
                handle,
                updates,
            } = SenderPool::with_configuration(session.clone(), self.id, params);
            drop(updates);
            let client = Client::new(handle);
            let runner = Runner(tokio::spawn(runner.run()));
            let me = if client.is_authorized().await? {
                client.get_me().await?
            } else {
                client.bot_sign_in(&self.token, &self.hash).await?
            };
            ensure!(
                me.is_bot() && me.id().bare_id() == Some(self.bot),
                UNAVAILABLE
            );
            let dc = session
                .dc_option(session.home_dc_id()?)?
                .context(UNAVAILABLE)?;
            save_dc(&self.path, &dc)?;
            Ok(Connection {
                client,
                _runner: runner,
            })
        }

        pub(super) async fn query(&self, ids: &[i64]) -> Result<Vec<i64>> {
            let connection = timeout(
                Duration::from_secs(15),
                self.client.get_or_try_init(|| self.connect()),
            )
            .await??;
            let req = tl::functions::users::GetUsers {
                id: ids
                    .iter()
                    .map(|id| {
                        tl::types::InputUser {
                            user_id: *id,
                            access_hash: 0,
                        }
                        .into()
                    })
                    .collect(),
            };
            let users = timeout(Duration::from_secs(8), connection.client.invoke(&req)).await??;
            verified(ids, &users)
        }
    }

    fn verified(ids: &[i64], users: &[tl::enums::User]) -> Result<Vec<i64>> {
        // An empty constructor means Telegram did not disclose the profile.
        // It is never proof of deletion. Require a complete, unambiguous batch.
        ensure!(ids.len() == users.len(), UNAVAILABLE);
        let mut seen = BTreeSet::new();
        let mut matches = Vec::new();
        for user in users {
            ensure!(
                ids.contains(&user.id()) && seen.insert(user.id()),
                UNAVAILABLE
            );
            if let tl::enums::User::User(u) = user
                && u.deleted
                && !u.bot
                && !u.is_self
            {
                matches.push(u.id);
            }
        }
        Ok(matches)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn only_explicitly_deleted_humans_are_accepted() -> Result<()> {
            use tl::Deserializable;
            // Decode a minimal constructor through grammers itself.
            let user = |id: i64, deleted: bool, bot: bool| {
                let mut bytes = vec![0u8; 8];
                bytes.extend(id.to_le_bytes());
                let mut raw = tl::types::User::from_bytes(&bytes).unwrap();
                raw.deleted = deleted;
                raw.bot = bot;
                raw.first_name = Some("Deleted Account".into());
                tl::enums::User::User(raw)
            };
            let batch = [
                user(42, true, false),
                user(41, false, false),
                user(43, true, true),
            ];
            assert_eq!(verified(&[41, 42, 43], &batch)?, vec![42]);
            Ok(())
        }

        #[test]
        fn empty_or_mismatched_accounts_are_never_confirmation() -> Result<()> {
            let empty = |id| tl::enums::User::Empty(tl::types::UserEmpty { id });
            assert!(verified(&[42], &[empty(42)])?.is_empty());
            assert!(verified(&[42], &[empty(41)]).is_err());
            assert!(verified(&[41, 42], &[empty(42), empty(42)]).is_err());
            assert!(verified(&[41, 42], &[empty(42)]).is_err());
            Ok(())
        }

        #[test]
        fn application_session_stays_private_and_cannot_redirect_connections() -> Result<()> {
            use std::os::unix::fs::symlink;
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("accounts.tg-session");
            let initial = load_dc(&path)?;
            let mut dc = initial.dc_options[&initial.home_dc].clone();
            let telegram = dc.ipv4;
            dc.ipv4 = "127.0.0.1:1111".parse()?;
            dc.auth_key = Some([1u8; 256]);
            save_dc(&path, &dc)?;
            let restored = load_dc(&path)?;
            let actual = &restored.dc_options[&restored.home_dc];
            assert!(actual.ipv4 == telegram && actual.auth_key == dc.auth_key);
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
            let alias = dir.path().join("copy");
            symlink(&path, &alias)?;
            assert!(load_dc(&alias).is_err());
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            assert!(load_dc(&path).is_err());
            Ok(())
        }
    }
}
