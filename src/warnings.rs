//! One row per active warning. The cached count in members is kept in sync
//! by the same SQLite transaction, including when an individual warning expires.
use super::{Result, Store, ensure, params};

const SCHEMA: &str = "
CREATE INDEX IF NOT EXISTS warned_members ON members(chat, warns DESC, id) WHERE warns>0;
CREATE TABLE IF NOT EXISTS warnings (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    chat INTEGER NOT NULL, member INTEGER NOT NULL,
    issued INTEGER NOT NULL, expires INTEGER NOT NULL,
    moderator INTEGER NOT NULL, reason TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS warnings_by_member ON warnings(chat, member, seq);
CREATE INDEX IF NOT EXISTS expiring_warnings ON warnings(expires) WHERE expires > 0;
CREATE TRIGGER IF NOT EXISTS warning_added AFTER INSERT ON warnings BEGIN
    INSERT INTO members(chat,id,warns) VALUES (NEW.chat,NEW.member,1)
    ON CONFLICT(chat,id) DO UPDATE SET warns=warns+1;
END;
CREATE TRIGGER IF NOT EXISTS warning_removed AFTER DELETE ON warnings BEGIN
    UPDATE members SET warns=warns-1 WHERE chat=OLD.chat AND id=OLD.member;
END;
";

impl Store {
    pub(super) fn init_warnings(&self) -> Result<()> {
        let tx = self.write()?;
        tx.execute_batch(SCHEMA)?;
        if tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 1 {
            // The previous schema kept counts only. Preserve those as permanent
            // warnings without inventing a reason, administrator or date.
            tx.execute_batch(
                "
                CREATE TEMP TABLE old_counts AS SELECT chat,id,warns FROM members WHERE warns>0;
                UPDATE members SET warns=0 WHERE warns>0;
                WITH RECURSIVE legacy(chat,id,n) AS (
                    SELECT chat,id,warns FROM old_counts
                    UNION ALL SELECT chat,id,n-1 FROM legacy WHERE n>1
                )
                INSERT INTO warnings(chat,member,issued,expires,moderator,reason)
                SELECT chat,id,0,0,0,'' FROM legacy;
                DROP TABLE old_counts;
                PRAGMA user_version=1;",
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_warning(
        &self,
        chat: i64,
        id: i64,
        moderator: i64,
        issued: i64,
        expires: i64,
        reason: &str,
    ) -> Result<(i64, i64)> {
        ensure!(
            expires == 0 || expires > issued,
            "Срок предупреждения истёк."
        );
        let tx = self.write()?;
        let seq = tx.query_row(
            "INSERT INTO warnings(chat,member,moderator,issued,expires,reason)
            VALUES(?1,?2,?3,?4,?5,?6) RETURNING seq",
            params![chat, id, moderator, issued, expires, reason],
            |r| r.get(0),
        )?;
        let count = tx.query_row(
            "SELECT warns FROM members WHERE chat=?1 AND id=?2",
            [chat, id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok((seq, count))
    }

    pub fn expire_warnings(&self, now: i64) -> Result<usize> {
        Ok(self.0.execute(
            "DELETE FROM warnings WHERE expires>0 AND expires<=?1",
            [now],
        )?)
    }

    pub fn cancel_warning(&self, chat: i64, id: i64, seq: i64) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM warnings WHERE chat=?1 AND member=?2 AND seq=?3",
            [chat, id, seq],
        )? == 1)
    }

    pub fn remove_latest_warning(&self, chat: i64, id: i64) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM warnings WHERE seq=(
            SELECT MAX(seq) FROM warnings WHERE chat=?1 AND member=?2)",
            [chat, id],
        )? == 1)
    }

    pub fn reset_warnings(&self, chat: i64, id: i64, limit: i64) -> Result<bool> {
        ensure!(limit > 0, "Лимит должен быть положительным.");
        Ok(self.0.execute(
            "DELETE FROM warnings WHERE seq IN (
            SELECT seq FROM warnings WHERE chat=?1 AND member=?2
            AND (SELECT warns FROM members WHERE chat=?1 AND id=?2)>=?3
            ORDER BY seq LIMIT ?3)",
            [chat, id, limit],
        )? > 0)
    }

    pub fn clear_warnings(&self, chat: i64, id: Option<i64>, through: i64) -> Result<usize> {
        Ok(self.0.execute(
            "DELETE FROM warnings WHERE chat=?1 AND (?2 IS NULL OR member=?2)
            AND seq<=?3",
            params![chat, id, through],
        )?)
    }

    pub fn warning_snapshot(&self, chat: i64, id: Option<i64>) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM warnings
            WHERE chat=?1 AND (?2 IS NULL OR member=?2)",
            params![chat, id],
            |r| r.get(0),
        )?)
    }

    /// Fetch one extra row to decide if another page exists. Avoid materializing
    /// the entire group and sorting it for every press on a navigation button.
    pub fn warned_members(
        &self,
        chat: i64,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<serde_json::Value>> {
        ensure!(
            offset >= 0 && (1..=100).contains(&limit),
            "Укажите страницу списка."
        );
        let mut stmt = self.0.prepare_cached(
            "SELECT * FROM members WHERE chat=?1 AND warns>0
                ORDER BY warns DESC, id LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map([chat, limit + 1, offset], super::decode_member)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn warning_list(&self, chat: i64, id: i64) -> Result<Vec<serde_json::Value>> {
        self.warning_page(chat, id, 0, 100)
    }

    pub fn warning_target(&self, chat: i64, seq: i64, now: i64) -> Result<Option<i64>> {
        use rusqlite::OptionalExtension;
        Ok(self.0.query_row("SELECT member FROM warnings WHERE chat=?1 AND seq=?2 AND (expires=0 OR expires>?3)",
            [chat,seq,now], |row|row.get(0)).optional()?)
    }

    pub fn warning_page(
        &self,
        chat: i64,
        id: i64,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<serde_json::Value>> {
        ensure!(
            offset >= 0 && (1..=100).contains(&limit),
            "Укажите страницу списка."
        );
        let mut stmt = self.0.prepare_cached(
            "SELECT seq,issued,expires,moderator,reason FROM warnings
            WHERE chat=?1 AND member=?2 ORDER BY seq DESC LIMIT ?3 OFFSET ?4",
        )?;
        Ok(stmt
            .query_map([chat, id, limit, offset], |r| {
                Ok(serde_json::json!({
                    "seq":r.get::<_,i64>(0)?, "issued":r.get::<_,i64>(1)?,
                    "expires":r.get::<_,i64>(2)?, "moderator":r.get::<_,i64>(3)?,
                    "reason":r.get::<_,String>(4)?
                }))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_preserves_counts_once() -> Result<()> {
        let connection = rusqlite::Connection::open_in_memory()?;
        connection.execute_batch(super::super::SCHEMA)?;
        connection.execute(
            "INSERT INTO members(chat,id,warns) VALUES(-1,42,3),(-1,43,1)",
            [],
        )?;
        let db = Store(connection);
        db.init_warnings()?;
        db.init_warnings()?;
        assert_eq!(db.member(-1, 42)?["warns"], 3);
        assert_eq!(db.warning_list(-1, 42)?.len(), 3);
        assert_eq!(db.expire_warnings(1000)?, 0);
        assert!(db.reset_warnings(-1, 42, 3)?);
        assert!(!db.reset_warnings(-1, 42, 3)?);
        assert_eq!(db.member(-1, 43)?["warns"], 1);
        Ok(())
    }

    #[test]
    fn expiry_undo_and_bulk_clear_are_independent() -> Result<()> {
        let db = Store::open(":memory:")?;
        let (first, _) = db.add_warning(-1, 42, 10, 100, 180, "spam")?;
        let (second, _) = db.add_warning(-1, 42, 10, 110, 120, "noise")?;
        db.add_warning(-1, 43, 11, 110, 0, "other")?;
        db.add_warning(-2, 42, 11, 110, 0, "different chat")?;
        assert!(!db.cancel_warning(-1, 43, first)?);
        assert!(!db.cancel_warning(-2, 42, first)?);
        assert_eq!(db.expire_warnings(119)?, 0);
        assert_eq!(db.expire_warnings(120)?, 1);
        assert!(!db.cancel_warning(-1, 42, second)?);
        assert_eq!(db.member(-1, 42)?["warns"], 1);
        assert_eq!(db.warning_list(-1, 42)?[0]["reason"], "spam");
        let through = db.warning_snapshot(-1, None)?;
        db.add_warning(-1, 42, 10, 125, 0, "later")?;
        assert_eq!(db.clear_warnings(-1, None, through)?, 2);
        assert_eq!(db.clear_warnings(-1, None, through)?, 0);
        assert_eq!(db.member(-1, 42)?["warns"], 1);
        assert_eq!(db.member(-1, 43)?["warns"], 0);
        assert_eq!(db.member(-2, 42)?["warns"], 1);
        assert!(db.remove_latest_warning(-1, 42)?);
        assert!(!db.remove_latest_warning(-1, 42)?);
        Ok(())
    }
}
