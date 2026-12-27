//! SQLite persistence. Each write that affects more than one table is a short
//! transaction. Never hold a SQLite transaction across a Telegram API call.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "admission_state.rs"]
mod admission_state;
#[path = "admission_stats.rs"]
mod admission_stats;
pub use admission_stats::{AdmissionEvent, AdmissionStats};
#[path = "history.rs"]
mod history;
pub use history::DeletionTimer;
#[path = "list_enforcement.rs"]
mod list_enforcement;
pub use list_enforcement::{ListResult, ListTask};
#[path = "list_storage.rs"]
mod list_storage;
pub use list_storage::ListEntry;
#[path = "migration.rs"]
mod migration;
#[path = "named_grants.rs"]
mod named_grants;
#[path = "population.rs"]
mod population;
#[path = "restore_storage.rs"]
mod restore_storage;
#[path = "role_storage.rs"]
mod role_storage;
#[path = "roster_storage.rs"]
mod roster_storage;
#[path = "warnings.rs"]
mod warnings;

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS members (
    chat INTEGER NOT NULL, id INTEGER NOT NULL,
    username TEXT NOT NULL DEFAULT '' COLLATE NOCASE,
    name TEXT NOT NULL DEFAULT '', role TEXT NOT NULL DEFAULT 'user',
    is_bot INTEGER NOT NULL DEFAULT 0, active INTEGER NOT NULL DEFAULT 0,
    warns INTEGER NOT NULL DEFAULT 0 CHECK(warns >= 0),
    messages INTEGER NOT NULL DEFAULT 0, invited INTEGER NOT NULL DEFAULT 0,
    last_sent INTEGER NOT NULL DEFAULT 0, joined INTEGER NOT NULL DEFAULT 0,
    changed INTEGER NOT NULL DEFAULT 0, membership INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat, id)
);
CREATE INDEX IF NOT EXISTS member_handles ON members(chat, username, changed DESC);
CREATE TABLE IF NOT EXISTS group_upgrades (
    old_chat INTEGER PRIMARY KEY, new_chat INTEGER NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS management_chats(
    actor INTEGER NOT NULL, chat INTEGER NOT NULL, PRIMARY KEY(actor,chat)
);
CREATE INDEX IF NOT EXISTS managed_chat ON management_chats(chat);
CREATE TABLE IF NOT EXISTS additional_roles (
    chat INTEGER NOT NULL, member INTEGER NOT NULL, role TEXT NOT NULL,
    PRIMARY KEY(chat,member,role)
);
CREATE TABLE IF NOT EXISTS named_grants (
    chat INTEGER NOT NULL, member INTEGER NOT NULL, role TEXT NOT NULL,
    expires INTEGER NOT NULL CHECK(expires >= 0),
    PRIMARY KEY(chat,member,role)
);
CREATE INDEX IF NOT EXISTS due_grants ON named_grants(expires) WHERE expires>0;
CREATE TABLE IF NOT EXISTS role_expiry (
    chat INTEGER NOT NULL, member INTEGER NOT NULL, role TEXT NOT NULL,
    expires INTEGER NOT NULL CHECK(expires > 0),
    PRIMARY KEY(chat,member,role)
);
CREATE INDEX IF NOT EXISTS due_roles ON role_expiry(expires);
CREATE TABLE IF NOT EXISTS member_days (
    chat INTEGER NOT NULL, day INTEGER NOT NULL, member INTEGER NOT NULL, messages INTEGER NOT NULL,
    PRIMARY KEY (chat,day,member)
);
CREATE INDEX IF NOT EXISTS old_totals ON member_days(day);
CREATE TABLE IF NOT EXISTS activity (
    chat INTEGER NOT NULL, day TEXT NOT NULL,
    joins INTEGER NOT NULL, leaves INTEGER NOT NULL,
    PRIMARY KEY (chat, day)
);
CREATE TABLE IF NOT EXISTS population (
    chat INTEGER NOT NULL, day INTEGER NOT NULL, at INTEGER NOT NULL,
    members INTEGER NOT NULL, PRIMARY KEY(chat,day)
);
CREATE INDEX IF NOT EXISTS population_date ON population(day);
CREATE TABLE IF NOT EXISTS arrivals (chat INTEGER NOT NULL, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS arrival_time ON arrivals(chat, at);
CREATE TABLE IF NOT EXISTS settings (
    chat INTEGER PRIMARY KEY, config TEXT NOT NULL,
    repeat_text TEXT NOT NULL, period INTEGER NOT NULL, next_send INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS scheduled ON settings(next_send) WHERE next_send > 0;
CREATE TABLE IF NOT EXISTS messages (
    chat INTEGER NOT NULL, sender INTEGER NOT NULL, message_id INTEGER,
    at INTEGER NOT NULL, body_key INTEGER, media_key INTEGER, album_key INTEGER,
    UNIQUE (chat, message_id)
);
CREATE INDEX IF NOT EXISTS window_sender ON messages(chat, sender, at);
CREATE INDEX IF NOT EXISTS window_time ON messages(at);
CREATE TABLE IF NOT EXISTS deletion_queue (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    chat INTEGER NOT NULL, message_id INTEGER NOT NULL,
    sent INTEGER NOT NULL, due INTEGER NOT NULL,
    UNIQUE (chat, message_id)
);
CREATE INDEX IF NOT EXISTS deletion_history ON deletion_queue(chat, sent, message_id);
CREATE INDEX IF NOT EXISTS deletion_expiry ON deletion_queue(sent);
CREATE INDEX IF NOT EXISTS deletion_timer ON deletion_queue(due) WHERE due > 0;
CREATE TABLE IF NOT EXISTS admission_daily (
    chat INTEGER NOT NULL, day INTEGER NOT NULL, kind INTEGER NOT NULL,
    total INTEGER NOT NULL, latest INTEGER NOT NULL, PRIMARY KEY(chat,day,kind)
);
CREATE INDEX IF NOT EXISTS admission_day ON admission_daily(day);
CREATE TABLE IF NOT EXISTS state (
    key TEXT PRIMARY KEY, value TEXT NOT NULL, expires INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS state_expiry ON state(expires) WHERE expires > 0;
";

// Telegram admin privileges are resolved live. Only bot-local roles are persisted.
fn decode_member(row: &Row<'_>) -> rusqlite::Result<Value> {
    let role: String = row.get("role")?;
    Ok(json!({
        "id":row.get::<_, i64>("id")?, "username":row.get::<_, String>("username")?,
        "name":row.get::<_, String>("name")?, "role":role, "localRole":role,
        "is_bot":row.get::<_, bool>("is_bot")?, "active":row.get::<_, bool>("active")?,
        "warns":row.get::<_, i64>("warns")?, "count":row.get::<_, i64>("messages")?,
        "last":row.get::<_, i64>("last_sent")?, "joined":row.get::<_, i64>("joined")?,
        "invited":row.get::<_, i64>("invited")?
    }))
}

// These transient equality keys are for duplicate detection, not authentication.
// SQLite never receives the cleartext message or its Telegram file ID.
fn fingerprint(value: &str) -> i64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish() as i64
}

fn media_id(message: &Value) -> Option<&str> {
    let photo = message["photo"].as_array().and_then(|photos| photos.last());
    let media = [
        "animation",
        "sticker",
        "video",
        "video_note",
        "document",
        "voice",
        "audio",
    ];
    photo
        .into_iter()
        .chain(media.iter().map(|ty| &message[*ty]))
        .find_map(|file| {
            file["file_unique_id"]
                .as_str()
                .or_else(|| file["file_id"].as_str())
        })
        .filter(|s| !s.is_empty())
}

pub struct Store(Connection);

impl Store {
    pub fn open(path: &str) -> Result<Self> {
        let conn = Connection::open(path).context("Не удалось открыть базу модератора")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        let has_album: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name='album_key')",
            [],
            |row| row.get(0),
        )?;
        if !has_album {
            conn.execute("ALTER TABLE messages ADD COLUMN album_key INTEGER", [])?;
        }
        let store = Self(conn);
        store.init_warnings()?;
        store.init_history()?;
        store.init_lists()?;
        store.init_enforcement()?;
        store.clear_departed_roles()?;
        Ok(store)
    }

    fn write(&self) -> Result<Transaction<'_>> {
        Ok(Transaction::new_unchecked(
            &self.0,
            TransactionBehavior::Immediate,
        )?)
    }

    pub fn remember_group(&self, chat: i64, user: i64) -> Result<()> {
        if chat < 0 && user > 0 {
            self.0
                .prepare_cached(
                    "INSERT OR IGNORE INTO management_chats(actor,chat) VALUES (?1,?2)",
                )?
                .execute([user, chat])?;
        }
        Ok(())
    }

    pub fn forget_group(&self, chat: i64, user: Option<i64>) -> Result<()> {
        self.0.execute(
            "DELETE FROM management_chats WHERE chat=?1 AND (?2 IS NULL OR actor=?2)",
            params![chat, user],
        )?;
        Ok(())
    }

    pub fn management_groups(&self, user: i64, limit: i64, offset: i64) -> Result<Vec<i64>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT chat FROM management_chats WHERE actor=?1 ORDER BY chat LIMIT ?2 OFFSET ?3",
        )?;
        Ok(stmt
            .query_map([user, limit, offset], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn member(&self, chat: i64, id: i64) -> Result<Value> {
        Ok(self
            .0
            .prepare_cached("SELECT * FROM members WHERE chat = ?1 AND id = ?2")?
            .query_row([chat, id], decode_member)
            .optional()?
            .unwrap_or(Value::Null))
    }

    pub fn by_username(&self, chat: i64, username: &str) -> Result<Value> {
        let handle = username.trim().trim_start_matches('@');
        if handle.is_empty() {
            return Ok(Value::Null);
        }
        Ok(self
            .0
            .query_row(
                "SELECT * FROM members WHERE chat = ?1 AND username = ?2
                ORDER BY changed DESC, active DESC, id LIMIT 1",
                params![chat, handle],
                decode_member,
            )
            .optional()?
            .unwrap_or(Value::Null))
    }

    pub fn list(&self, chat: i64) -> Result<Vec<Value>> {
        let mut stmt = self
            .0
            .prepare("SELECT * FROM members WHERE chat = ?1 ORDER BY id")?;
        Ok(stmt
            .query_map([chat], decode_member)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn refresh_admins(&self, chat: i64, admins: &[Value], now: i64) -> Result<()> {
        ensure!(
            chat < 0 && !admins.is_empty(),
            "Telegram не вернул список администраторов."
        );
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM management_chats WHERE chat=?1 AND actor NOT IN
          (SELECT id FROM members WHERE chat=?1 AND role='cofounder' AND membership!=-1)",
            [chat],
        )?;
        for entry in admins {
            let user = &entry["user"];
            let uid = user["id"].as_i64().unwrap_or_default();
            ensure!(
                uid > 0 && matches!(entry["status"].as_str(), Some("creator" | "administrator")),
                "Получен неполный список администраторов."
            );
            if user["is_bot"] != true {
                tx.execute(
                    "INSERT OR IGNORE INTO management_chats(actor,chat) VALUES (?1,?2)",
                    [uid, chat],
                )?;
            }
            Self::observe_in(&tx, chat, user, now, "seen")?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn observe(&self, chat: i64, user: &Value, now: i64, event: &str) -> Result<Value> {
        let tx = self.write()?;
        let member = Self::observe_in(&tx, chat, user, now, event)?;
        tx.commit()?;
        Ok(member)
    }

    fn observe_in(
        tx: &Transaction<'_>,
        chat: i64,
        user: &Value,
        now: i64,
        event: &str,
    ) -> Result<Value> {
        ensure!(
            matches!(event, "join" | "leave" | "message" | "seen" | "command"),
            "Неизвестное событие"
        );
        let id = user["id"].as_i64().context("У участника нет ID")?;
        let first = user["first_name"].as_str().unwrap_or("");
        let last = user["last_name"].as_str().unwrap_or("");
        let name = format!("{first} {last}");
        let username = user["username"].as_str().unwrap_or("");
        let is_bot = user["is_bot"].as_bool().unwrap_or(false);
        let sent = event == "message";
        let talking = sent || event == "command";
        let join = event == "join";
        let leave = event == "leave";
        // A service message and a chat_member update can describe the same
        // change. Count it once, while still recording the first real join
        // after a prior /info lookup or admin roster refresh.
        let previous = if join || leave {
            tx.query_row(
                "SELECT membership FROM members WHERE chat=?1 AND id=?2",
                [chat, id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        } else {
            None
        };
        let entering = join && previous != Some(1);
        let leaving = leave && previous != Some(-1);
        if leave {
            Self::clear_grants(tx, chat, id)?;
        }
        let membership = i64::from(join) - i64::from(leave);
        if !username.is_empty() {
            tx.execute("UPDATE members SET username='' WHERE chat=?1 AND username=?2 AND id!=?3 AND changed<=?4",
                params![chat,username,id,now])?;
        }
        let member = tx.prepare_cached("INSERT INTO members
            (chat,id,username,name,is_bot,active,messages,last_sent,joined,changed,membership)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?13)
            ON CONFLICT(chat,id) DO UPDATE SET
                username=CASE WHEN ?11 THEN excluded.username ELSE members.username END,
                name=CASE WHEN ?11 THEN excluded.name ELSE members.name END,
                is_bot=CASE WHEN ?11 THEN excluded.is_bot ELSE members.is_bot END,
                active=CASE WHEN ?13=0 AND ?8=0 AND members.membership=-1 THEN 0 ELSE excluded.active END,
                role=CASE WHEN ?13=-1 THEN 'user' ELSE members.role END,
                membership=CASE WHEN ?13!=0 THEN ?13 WHEN ?8>0 AND members.membership=-1 THEN 0 ELSE members.membership END,
                messages=members.messages+excluded.messages,
                last_sent=CASE WHEN ?12 AND members.active=0 THEN 0
                    ELSE MAX(members.last_sent,excluded.last_sent) END,
                joined=CASE WHEN ?12 OR members.joined=0 THEN excluded.joined ELSE members.joined END,
                changed=MAX(members.changed,excluded.changed)
            RETURNING *")?
            .query_row(params![chat,id,username,name.trim(),is_bot,!leave,sent,if talking {now} else {0},
                if leave {0} else {now},now,user["first_name"].is_string(),entering,membership],decode_member)?;
        if sent && id > 0 && !is_bot {
            tx.execute(
                "INSERT INTO member_days(chat,day,member,messages) VALUES(?1,?2,?3,1)
                ON CONFLICT(chat,day,member) DO UPDATE SET messages=messages+1",
                [chat, now.div_euclid(86400), id],
            )?;
        }
        if entering || leaving {
            tx.execute("INSERT INTO activity(chat,day,joins,leaves) VALUES (?1,date(?2,'unixepoch'),?3,?4)
                    ON CONFLICT(chat,day) DO UPDATE SET joins=joins+excluded.joins, leaves=leaves+excluded.leaves",
                params![chat,now,entering,leaving])?;
            if entering {
                tx.execute("INSERT INTO arrivals(chat,at) VALUES (?1,?2)", [chat, now])?;
            }
        }
        Ok(member)
    }

    pub fn invite(&self, chat: i64, id: i64) -> Result<()> {
        Self::invite_in(&self.0, chat, id)
    }

    fn invite_in(db: &Connection, chat: i64, id: i64) -> Result<()> {
        db.execute(
            "INSERT INTO members(chat,id,invited) VALUES (?1,?2,1)
            ON CONFLICT(chat,id) DO UPDATE SET invited=invited+1",
            [chat, id],
        )?;
        Ok(())
    }

    pub fn recent_joins(&self, chat: i64, now: i64) -> Result<i64> {
        self.arrivals_between(chat, now, 60)
    }

    pub fn arrivals_between(&self, chat: i64, at: i64, seconds: i64) -> Result<i64> {
        ensure!(
            (1..=60).contains(&seconds),
            "Укажите интервал от 1 до 60 секунд."
        );
        Ok(self.0.query_row(
            "SELECT count(*) FROM arrivals WHERE chat=?1 AND at>?2-?3 AND at<=?2",
            [chat, at, seconds],
            |r| r.get(0),
        )?)
    }

    pub fn trend(&self, chat: i64, now: i64) -> Result<Vec<Value>> {
        let mut stmt = self.0.prepare(
            "SELECT day,joins,leaves FROM activity
            WHERE chat=?1 AND day BETWEEN date(?2,'unixepoch','-29 days') AND date(?2,'unixepoch')
            ORDER BY day",
        )?;
        Ok(stmt.query_map([chat,now], |r| Ok(json!({
            "day":r.get::<_,String>(0)?, "joins":r.get::<_,i64>(1)?, "leaves":r.get::<_,i64>(2)?
        })))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn config(&self, chat: i64) -> Result<Value> {
        let raw: Option<String> = self
            .0
            .prepare_cached("SELECT config FROM settings WHERE chat=?1")?
            .query_row([chat], |r| r.get(0))
            .optional()?;
        match raw {
            Some(data) => Ok(serde_json::from_str(&data)?),
            None => Ok(json!({})),
        }
    }

    pub fn configured_chats(&self) -> Result<Vec<i64>> {
        let mut stmt = self
            .0
            .prepare("SELECT chat FROM settings WHERE chat<0 ORDER BY chat")?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn save(&self, chat: i64, config: &Value, _now: i64) -> Result<()> {
        let tx = self.write()?;
        Self::write_settings(&tx, chat, config)?;
        tx.commit()?;
        Ok(())
    }

    pub fn clear_invite_gates(&self, chat: i64) -> Result<()> {
        Self::drop_invite_gates(&self.0, chat)
    }

    fn drop_invite_gates(db: &Connection, chat: i64) -> Result<()> {
        db.execute(
            "DELETE FROM state WHERE key GLOB ?1",
            [format!("invite-gate:{chat}:*")],
        )?;
        db.execute(
            "DELETE FROM state WHERE key GLOB ?1",
            [format!("reminder:{chat}:*:entryInvites")],
        )?;
        Ok(())
    }

    fn write_settings(tx: &Transaction<'_>, chat: i64, config: &Value) -> Result<()> {
        ensure!(config.is_object(), "Настройки должны быть объектом");
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM group_upgrades WHERE old_chat=?1)",
                [chat],
                |r| r.get::<_, bool>(0)
            )?,
            "Откройте настройки новой супергруппы."
        );
        if config["checkInvite"] != "gate" {
            Self::drop_invite_gates(tx, chat)?;
        }
        if config["lockMass"] != true || config["massAction"] != "mute" {
            tx.execute(
                "DELETE FROM state WHERE key GLOB ?1",
                [format!("mass-mute:{chat}:*")],
            )?;
        }
        if config["blockBots"] != true
            || !matches!(
                config["botPenalty"].as_str(),
                Some("warn" | "mute" | "kick" | "ban")
            )
        {
            tx.execute(
                "DELETE FROM state WHERE key GLOB ?1",
                [format!("bot-added:{chat}:*")],
            )?;
        }
        if config["quickClean"] != true {
            for prefix in ["quick-posts", "quick-left"] {
                tx.execute(
                    "DELETE FROM state WHERE key GLOB ?1",
                    [format!("{prefix}:{chat}:*")],
                )?;
            }
        }
        // Preserve the original table layout when upgrading existing databases.
        // Each recurring publication now has its own persistent state entry.
        tx.execute("INSERT INTO settings(chat,config,repeat_text,period,next_send)
            VALUES (?1,?2,'',0,0) ON CONFLICT(chat) DO UPDATE SET config=excluded.config, next_send=0",
            params![chat,config.to_string()])?;
        tx.execute(
            "DELETE FROM named_grants WHERE chat=?1 AND role NOT IN
            (SELECT r.key FROM settings AS s,json_each(s.config,'$.namedRoles') AS r
             WHERE s.chat=?1 AND r.type='object')",
            [chat],
        )?;
        // Reply and recurring-post timers have their own settings. The
        // member timer must not override them on unrelated changes.
        tx.execute(
            "UPDATE deletion_queue SET due=0,kind=NULL,author=NULL
             WHERE chat=?1 AND due>0 AND (kind GLOB '*NoticeAfter' OR kind GLOB 'repeatDeleteAfter[1-9]*')
             AND coalesce(json_extract((SELECT config FROM settings WHERE chat=?1),'$.'||kind),0)<=0",
            [chat],
        )?;
        if config["deleteAfter"].as_i64().unwrap_or_default() == 0 {
            tx.execute(
                "UPDATE deletion_queue SET due=0,author=NULL,kind=NULL WHERE chat=?1 AND due>0
                    AND coalesce(kind,'') NOT GLOB '*NoticeAfter'
                    AND coalesce(kind,'') NOT GLOB 'repeatDeleteAfter[1-9]*'",
                [chat],
            )?;
        } else {
            let ignore = config["timerIgnore"].as_array().filter(|v| !v.is_empty());
            let channels = config["timerIgnoreChannels"] == true;
            if ignore.is_some() || channels {
                tx.execute(
                    "UPDATE deletion_queue SET due=0,author=NULL,kind=NULL WHERE chat=?1 AND due>0
                     AND coalesce(kind,'') NOT GLOB '*NoticeAfter'
                    AND coalesce(kind,'') NOT GLOB 'repeatDeleteAfter[1-9]*'
                     AND (kind IS NULL OR (?2 AND author<0) OR kind IN (SELECT value FROM json_each(?3)))",
                    params![chat,channels,serde_json::to_string(&ignore)?],
                )?;
            }
        }
        Ok(())
    }

    pub fn record(&self, chat: i64, message: &Value, window: i64) -> Result<(i64, bool)> {
        self.record_rate(chat, message, window, true)
    }

    pub fn record_rate(
        &self,
        chat: i64,
        message: &Value,
        window: i64,
        albums: bool,
    ) -> Result<(i64, bool)> {
        let now = match message["date"].as_i64() {
            Some(date) => date,
            None => SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64,
        };
        let sender = message["sender_chat"]["id"]
            .as_i64()
            .or_else(|| message["from"]["id"].as_i64())
            .context("У сообщения нет отправителя")?;
        let message_id = message["message_id"].as_i64().filter(|id| *id != 0);
        let projection = crate::article::projected(message);
        let message = projection.as_ref();
        let raw = message["text"]
            .as_str()
            .or_else(|| message["caption"].as_str())
            .unwrap_or("")
            .trim();
        let body = (!raw.is_empty()).then(|| fingerprint(&raw.to_lowercase()));
        let media = media_id(message).map(fingerprint).or_else(|| {
            let ids = message["article_media"]
                .as_array()?
                .iter()
                .filter_map(media_id)
                .collect::<Vec<_>>();
            (!ids.is_empty()).then(|| fingerprint(&ids.join("|")))
        });
        let album = message["media_group_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(fingerprint);
        let window = window.clamp(1, 300);
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO messages(chat,sender,message_id,at,body_key,media_key,album_key)
            VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(chat,message_id) DO NOTHING",
            params![chat, sender, message_id, now, body, media, album],
        )?;
        let result = tx
            .prepare_cached(
                "SELECT
                COUNT(*) FILTER (WHERE at > ?3-?4 AND (NOT ?7 OR album_key IS NULL))
                + COUNT(DISTINCT album_key) FILTER (WHERE ?7 AND at > ?3-?4),
                COUNT(*) FILTER (WHERE at > ?3-30 AND (body_key=?5 OR media_key=?6)) > 1
            FROM messages WHERE chat=?1 AND sender=?2 AND at > ?3-MAX(30,?4) AND at<=?3",
            )?
            .query_row(
                params![chat, sender, now, window, body, media, albums],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
        tx.commit()?;
        Ok(result)
    }

    pub fn get(&self, key: &str, now: i64) -> Result<Value> {
        let raw: Option<String> = self
            .0
            .prepare_cached("SELECT value FROM state WHERE key=?1 AND (expires=0 OR expires>?2)")?
            .query_row(params![key, now], |r| r.get(0))
            .optional()?;
        match raw {
            Some(data) => Ok(serde_json::from_str(&data)?),
            None => Ok(Value::Null),
        }
    }

    pub fn put(&self, key: &str, value: &Value, expires: i64) -> Result<()> {
        self.0.execute(
            "INSERT INTO state(key,value,expires) VALUES (?1,?2,?3)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value, expires=excluded.expires",
            params![key, value.to_string(), expires],
        )?;
        Ok(())
    }

    /// Only links returned by createChatInviteLink and displayed in this
    /// specific group may be revoked. Never accept arbitrary primary links.
    pub fn issued_invite(&self, chat: i64, url: &str, now: i64) -> Result<Option<i64>> {
        let prefix = format!("invite:{chat}:");
        let key:Option<String>=self.0.query_row(
            "SELECT key FROM state WHERE key GLOB ?1 AND (expires=0 OR expires>?2)
                AND json_extract(value,'$.phase') IN ('live','confirm') AND json_extract(value,'$.url')=?3 LIMIT 1",
                params![format!("{prefix}*"),now,url],|r|r.get(0)).optional()?;
        Ok(key
            .and_then(|k| k.strip_prefix(&prefix)?.parse::<i64>().ok())
            .filter(|id| *id > 0))
    }

    pub fn remove(&self, key: &str) -> Result<()> {
        self.0.execute("DELETE FROM state WHERE key=?1", [key])?;
        Ok(())
    }

    // Reading never consumes a task. Remove only after successful processing.
    pub fn due(&self, prefix: &str, now: i64) -> Result<Vec<(String, Value)>> {
        let mut stmt = self.0.prepare(
            "SELECT key,value FROM state WHERE expires>0 AND expires<=?2
            AND substr(key,1,length(?1))=?1 ORDER BY expires,key",
        )?;
        let rows = stmt.query_map(params![prefix, now], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (key, data) = row?;
            Ok((key, serde_json::from_str(&data)?))
        })
        .collect()
    }

    pub fn cleanup(&self, now: i64) -> Result<()> {
        let tx = self.write()?;
        tx.execute("DELETE FROM messages WHERE at<=?1-300", [now])?;
        tx.execute("DELETE FROM deletion_queue WHERE sent<=?1-172800", [now])?;
        tx.execute("DELETE FROM arrivals WHERE at<=?1-60", [now])?;
        // Negative member rows are counters created by the warning trigger.
        tx.execute(
            "DELETE FROM members WHERE id<0 AND warns=0 AND active=0 AND role='user'",
            [],
        )?;
        tx.execute(
            "DELETE FROM deny_entries WHERE expires>0 AND expires<=?1",
            [now],
        )?;
        tx.execute(
            "UPDATE deny_lists SET code=NULL,valid_until=0 WHERE valid_until>0 AND valid_until<=?1",
            [now],
        )?;
        tx.execute(
            "DELETE FROM admission_daily WHERE day<=?1-30",
            [now.div_euclid(86400)],
        )?;
        tx.execute(
            "DELETE FROM population WHERE day<=?1-30",
            [now.div_euclid(86400)],
        )?;
        tx.execute(
            "DELETE FROM member_days WHERE day<=?1-30",
            [now.div_euclid(86400)],
        )?;
        tx.execute(
            "DELETE FROM state WHERE expires>0 AND expires<=?1
            AND substr(key,1,6)!='night:' AND substr(key,1,11)!='population:' AND substr(key,1,7)!='repeat:' AND substr(key,1,9)!='sanction:' AND substr(key,1,10)!='multi-run:' AND substr(key,1,14)!='multisend-job:'
            AND (substr(key,1,6)!='react:' OR expires<=?1-86400) AND ((substr(key,1,8)!='captcha:' AND substr(key,1,10)!='users-job:') OR expires<=?1-86400)",
            [now],
        )?;
        tx.commit()?;
        Ok(())
    }
}

// Retain message and topic IDs separately from the short duplicate window.
impl Store {
    pub fn track_deletion(
        &self,
        chat: i64,
        id: i64,
        sent: i64,
        due: i64,
        topic: i64,
    ) -> Result<()> {
        self.track_retention(chat, id, sent, due, topic, None)
    }

    pub fn track_retention(
        &self,
        chat: i64,
        id: i64,
        sent: i64,
        due: i64,
        topic: i64,
        source: Option<(i64, &str)>,
    ) -> Result<()> {
        let (author, kind) = source.unzip();
        self.0
            .prepare_cached(
                "INSERT INTO deletion_queue(chat,message_id,sent,due,topic,author,kind)
                 VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(chat,message_id) DO NOTHING",
            )?
            .execute(params![chat, id, sent, due, topic, author, kind])?;
        Ok(())
    }

    // A preview stores constant-size bounds, even for a very large group. The
    // sequence cutoff excludes updates arriving late with an older message date.
    pub fn deletion_preview(&self, chat: i64, now: i64, limit: Option<i64>) -> Result<Value> {
        Ok(self
            .0
            .query_row(
                "SELECT COUNT(*) OVER (), MAX(seq) OVER (), sent, message_id FROM (
                SELECT seq, sent, message_id FROM deletion_queue
                 WHERE chat=?1 AND sent>?2-172800 AND sent<=?2
                 ORDER BY sent DESC, message_id DESC LIMIT ?3
             ) ORDER BY sent, message_id LIMIT 1",
                [chat, now, limit.map_or(-1, |n| n.clamp(1, 100))],
                |r| {
                    Ok(json!({
                        "count":r.get::<_,i64>(0)?, "cutoff":r.get::<_,i64>(1)?,
                        "oldest":r.get::<_,i64>(2)?, "first":r.get::<_,i64>(3)?, "until":now
                    }))
                },
            )
            .optional()?
            .unwrap_or(Value::Null))
    }

    pub fn deletion_batch(&self, chat: i64, now: i64, preview: &Value) -> Result<Vec<i64>> {
        if preview["topic"].is_i64() {
            return self.scoped_batch(chat, now, preview);
        }
        let mut stmt = self.0.prepare_cached(
            "SELECT message_id FROM deletion_queue WHERE chat=?1 AND sent>?2-172800
             AND sent<=?6 AND seq<=?3 AND (sent,message_id)>=(?4,?5)
             ORDER BY sent, message_id LIMIT 100",
        )?;
        let rows = stmt.query_map(
            params![
                chat,
                now,
                preview["cutoff"].as_i64(),
                preview["oldest"].as_i64(),
                preview["first"].as_i64(),
                preview["until"].as_i64()
            ],
            |r| r.get::<_, i64>(0),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // Consume the exact snapshot before contacting Telegram, so duplicated
    // updates and simultaneous clicks cannot submit the same request twice.
    /// Saving all selected source exceptions and consuming the private preview
    /// form a single transaction. A failed write leaves a usable confirmation.
    pub fn commit_source_exceptions(
        &self,
        key: &str,
        ticket: &Value,
        cfg: &Value,
        now: i64,
    ) -> Result<bool> {
        let group = ticket["chat"].as_i64().unwrap_or_default();
        ensure!(
            ticket["op"] == "trust" && group < 0,
            "Недействительное подтверждение."
        );
        let tx = self.write()?;
        if !self.consume_preview(key, ticket, now)? {
            return Ok(false);
        }
        Self::write_settings(&tx, group, cfg)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn consume_preview(&self, key: &str, state: &Value, now: i64) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM state WHERE key=?1 AND value=?2 AND expires>?3",
            params![key, state.to_string(), now],
        )? == 1)
    }

    pub fn due_deletions(&self, now: i64) -> Result<Vec<(i64, i64)>> {
        self.0
            .prepare_cached("DELETE FROM deletion_queue WHERE sent<=?1-172800")?
            .execute([now])?;
        let mut stmt = self.0.prepare_cached(
            "SELECT chat, message_id FROM deletion_queue
             WHERE due>0 AND due<=?1 ORDER BY due LIMIT 500",
        )?;
        let rows = stmt.query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Postpone the entire chat, including batches beyond the current fetch.
    /// The zero deadline is a cancelled timer and must remain cancelled.
    pub fn defer_deletions(&self, chat: i64, until: i64) -> Result<()> {
        self.0.execute(
            "UPDATE deletion_queue SET due=?2 WHERE chat=?1 AND due>0 AND due<?2",
            params![chat, until],
        )?;
        Ok(())
    }

    pub fn finish_deletions(&self, chat: i64, ids: &[i64], retry: Option<i64>) -> Result<()> {
        let tx = self.write()?;
        if let Some(at) = retry {
            let mut stmt = tx.prepare_cached(
                "UPDATE deletion_queue SET due=?3, author=CASE WHEN ?3>0 THEN author END,
                 kind=CASE WHEN ?3>0 THEN kind END WHERE chat=?1 AND message_id=?2 AND due>0",
            )?;
            for &id in ids {
                stmt.execute([chat, id, at])?;
            }
        } else {
            let mut stmt =
                tx.prepare_cached("DELETE FROM deletion_queue WHERE chat=?1 AND message_id=?2")?;
            for &id in ids {
                stmt.execute([chat, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const CHAT: i64 = -1001234567890;

    #[test]
    fn failed_source_exception_write_does_not_consume_the_preview() -> Result<()> {
        let store = Store::open(":memory:")?;
        let key = "edit:10:10";
        let ticket = json!({"op":"trust","chat":CHAT,"revision":"abc"});
        store.put(key, &ticket, 300)?;
        assert!(
            store
                .commit_source_exceptions(key, &ticket, &Value::Null, 100)
                .is_err()
        );
        assert_eq!(store.get(key, 100)?, ticket);
        let cfg = json!({"trustedQuotes":{"-55":{"revision":"test"}}});
        assert!(store.commit_source_exceptions(key, &ticket, &cfg, 110)?);
        assert!(store.get(key, 111)?.is_null());
        assert!(!store.commit_source_exceptions(key, &ticket, &json!({}), 120)?);
        assert_eq!(store.config(CHAT)?, cfg);
        Ok(())
    }

    #[test]
    fn member_identity_roles_and_counts_are_local() -> Result<()> {
        let store = Store::open(":memory:")?;
        let mut user = json!({"id":8_000_000_001i64,"username":"Test_123","first_name":"Имя","last_name":"Фамилия"});
        let id = user["id"].as_i64().unwrap();
        assert_eq!(store.member(CHAT, id)?, Value::Null);
        store.invite(CHAT, id)?;
        store.set_role(CHAT, id, "moderator")?;
        let member = store.observe(CHAT, &user, 1, "seen")?;
        assert_eq!(member["name"], "Имя Фамилия");
        assert_eq!(member["role"], "moderator");
        assert_eq!(member["count"], 0);
        assert_eq!(member["invited"], 1);
        assert_eq!(store.by_username(CHAT, "@tEsT_123")?, member);
        assert!(store.set_role(CHAT, id, "admin").is_err());
        assert_eq!(store.observe(CHAT, &user, 2, "message")?["count"], 1);
        assert_eq!(store.observe(CHAT, &user, 3, "message")?["last"], 3);
        assert_eq!(store.observe(-2, &user, 6, "message")?["role"], "user");
        assert_eq!(store.member(CHAT, id)?["count"], 2);
        user["id"] = json!(2);
        store.observe(CHAT, &user, 9, "seen")?;
        assert_eq!(store.by_username(CHAT, "test_123")?["id"], 2);
        assert_eq!(store.member(CHAT, id)?["username"], "");
        assert_eq!(store.list(CHAT)?.len(), 2);
        Ok(())
    }

    #[test]
    fn duplicate_membership_updates_and_window_cleanup() -> Result<()> {
        let store = Store::open(":memory:")?;
        let who = json!({"id":3,"first_name":"Тест"});
        store.observe(CHAT, &who, 1, "seen")?;
        store.observe(CHAT, &who, 2, "join")?;
        store.observe(CHAT, &who, 2, "join")?;
        store.observe(CHAT, &who, 4, "message")?;
        assert_eq!(store.recent_joins(CHAT, 61)?, 1);
        assert_eq!(store.recent_joins(CHAT, 62)?, 0);
        assert_eq!(store.observe(CHAT, &who, 9, "leave")?["active"], false);
        store.observe(CHAT, &who, 9, "leave")?;
        let rejoined = store.observe(CHAT, &who, 86_400, "join")?;
        assert_eq!(rejoined["joined"], 86400);
        assert_eq!(rejoined["last"], 0);
        assert_eq!(rejoined["active"], true);
        store.cleanup(90_000)?;
        assert_eq!(
            store.trend(CHAT, 90_000)?,
            vec![
                json!({"day":"1970-01-01","joins":1,"leaves":1}),
                json!({"day":"1970-01-02","joins":1,"leaves":0})
            ]
        );
        assert_eq!(store.trend(CHAT, 30 * 86400)?.len(), 1);
        assert!(store.trend(-7, 90_000)?.is_empty());
        Ok(())
    }

    #[test]
    fn warning_threshold_is_consumed_once() -> Result<()> {
        let store = Store::open(":memory:")?;
        assert!(!store.remove_latest_warning(CHAT, 1)?);
        for n in 1..=4 {
            assert_eq!(store.add_warning(CHAT, 1, 2, n, 0, "")?.1, n);
        }
        assert!(store.reset_warnings(CHAT, 1, 3)?);
        assert!(!store.reset_warnings(CHAT, 1, 3)?);
        assert_eq!(store.member(CHAT, 1)?["warns"], 1);
        assert!(store.remove_latest_warning(CHAT, 1)?);
        assert_eq!(store.member(CHAT, 1)?["warns"], 0);
        assert!(store.reset_warnings(CHAT, 1, 0).is_err());
        Ok(())
    }

    #[test]
    fn schedules_survive_cleanup_and_unrelated_edits() -> Result<()> {
        let store = Store::open(":memory:")?;
        let mut config = json!({"repeatText":"Привет!", "repeatMinutes":5});
        store.save(CHAT, &config, 100)?;
        store.put("repeat:-1:1", &json!({"next":400}), 400)?;
        config["rules"] = "текст".into();
        store.save(CHAT, &config, 350)?;
        store.cleanup(90000)?;
        assert_eq!(store.configured_chats()?, vec![CHAT]);
        assert_eq!(store.config(CHAT)?, config);
        assert!(store.due("repeat:", 399)?.is_empty());
        assert_eq!(store.due("repeat:", 90000)?.len(), 1);
        Ok(())
    }

    #[test]
    fn rolling_counts_use_message_ids_senders_and_file_identity() -> Result<()> {
        let store = Store::open(":memory:")?;
        let event = |id, date, uid, text| json!({"message_id":id,"date":date,"from":{"id":uid},"text":text});
        assert_eq!(store.record(CHAT, &event(1, 1, 5, "Текст"), 3)?, (1, false));
        assert_eq!(store.record(CHAT, &event(1, 1, 5, "Текст"), 3)?, (1, false));
        assert_eq!(store.record(CHAT, &event(2, 2, 5, "текст"), 3)?, (2, true));
        assert_eq!(store.record(CHAT, &event(3, 2, 6, "текст"), 3)?, (1, false));
        assert_eq!(store.record(-7, &event(1, 2, 5, "текст"), 3)?, (1, false));
        assert_eq!(store.record(CHAT, &event(4, 4, 5, "текст"), 3)?, (2, true));
        assert_eq!(
            store.record(CHAT, &event(5, 34, 5, "текст"), 3)?,
            (1, false)
        );
        let mut photo = json!({"date":35, "from":{"id":5},"photo":[{"file_unique_id":"abc"}]});
        assert_eq!(store.record(CHAT, &photo, 3)?, (2, false));
        photo["caption"] = json!("новая подпись");
        assert_eq!(store.record(CHAT, &photo, 3)?, (3, true));
        store.cleanup(335)?;
        assert_eq!(
            store
                .0
                .query_row("SELECT count(*) FROM messages", [], |row| row
                    .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }

    #[test]
    fn expiry_and_due_tasks_have_different_read_semantics() -> Result<()> {
        let store = Store::open(":memory:")?;
        store.put("captcha:one", &json!({"id":123}), 120)?;
        store.put("session", &json!(1), 120)?;
        store.put("always", &json!(2), 0)?;
        assert_eq!(store.get("captcha:one", 119)?["id"], 123);
        assert_eq!(store.get("captcha:one", 120)?, Value::Null);
        assert!(store.due("captcha:", 119)?.is_empty());
        store.cleanup(121)?;
        assert_eq!(
            store.due("captcha:", 121)?,
            vec![("captcha:one".into(), json!({"id":123}))]
        );
        assert!(store.due("session", 121)?.is_empty());
        assert_eq!(store.get("always", 12345)?, 2);
        store.remove("always")?;
        assert!(store.get("always", 0)?.is_null());
        store.cleanup(120 + 86400)?;
        assert!(store.due("captcha:", 120 + 86400)?.is_empty());
        Ok(())
    }
}
