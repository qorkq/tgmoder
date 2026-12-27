//! Scoped bulk deletion only uses message IDs actually seen by this bot.
//! A late update in the selected ID range must not enter an approved snapshot.
use super::Store;
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

pub struct DeletionTimer {
    pub message: i64,
    pub author: i64,
    pub staff: bool,
    pub notice: bool,
}

impl Store {
    /// Only message IDs, timestamps and existing duplicate fingerprints are
    /// consulted. No transcript is retained for editing tips.
    pub fn recent_text(
        &self,
        chat: i64,
        user: i64,
        mid: i64,
        sent: i64,
        topic: i64,
        reply: Option<i64>,
    ) -> Result<bool> {
        Ok(self.0.prepare_cached("SELECT EXISTS (
            SELECT 1 FROM messages m JOIN deletion_queue d ON d.chat=m.chat AND d.message_id=m.message_id
            WHERE m.chat=?1 AND m.sender=?2 AND m.message_id<?3 AND m.body_key IS NOT NULL
            AND m.at BETWEEN ?4-120 AND ?4 AND d.topic=?5
            AND (?6 IS NULL OR m.message_id=?6))")?
            .query_row(params![chat,user,mid,sent,topic,reply],|r|r.get(0))?)
    }

    pub fn track_notice(
        &self,
        chat: i64,
        mid: i64,
        sent: i64,
        seconds: i64,
        kind: &str,
    ) -> Result<()> {
        ensure!(
            (crate::settings::REPLY_TIMERS.contains(&kind)
                || crate::settings::service_field(kind).is_some())
                && chat < 0
                && mid > 0
                && sent > 0
                && (1..=172790).contains(&seconds),
            "Некорректный таймер ответа."
        );
        // Re-read the live settings. A reply still in flight when timers are
        // cancelled must not reintroduce a task after that cancellation.
        self.0
            .prepare_cached(
                "INSERT INTO deletion_queue(chat,message_id,sent,due,kind)
            SELECT ?1,?2,?3,?3+?4,?5 FROM settings WHERE chat=?1
            AND min(172790,json_extract(config,'$.'||?5))=?4
            AND (?6 IS NULL OR (coalesce(json_extract(config,'$.deleteService'),0)=0
                AND coalesce(json_extract(config,'$.'||?6),0)=0))
            ON CONFLICT(chat,message_id) DO NOTHING",
            )?
            .execute(params![
                chat,
                mid,
                sent,
                seconds,
                kind,
                crate::settings::service_field(kind)
            ])?;
        Ok(())
    }

    /// Tie every part of a delivered post to the same timer. A cancellation
    /// racing a Telegram request must not bring a timer back.
    pub fn track_post(
        &self,
        chat: i64,
        ids: &[i64],
        slot: usize,
        sent: i64,
        seconds: i64,
        topic: i64,
    ) -> Result<()> {
        ensure!(
            chat < 0
                && sent > 0
                && (1..=50).contains(&slot)
                && (1..=172740).contains(&seconds)
                && ids.iter().all(|id| *id > 0),
            "Неверные параметры удаления публикации."
        );
        let kind = format!("repeatDeleteAfter{slot}");
        self.0
            .prepare_cached(
                "INSERT INTO deletion_queue(chat,message_id,sent,due,kind,topic)
             SELECT ?1,j.value,?2,?2+?3,?4,?5 FROM settings AS s,json_each(?6) AS j
             WHERE s.chat=?1 AND json_extract(s.config,'$.'||?4)=?3
             ON CONFLICT(chat,message_id) DO NOTHING",
            )?
            .execute(params![
                chat,
                sent,
                seconds,
                kind,
                topic,
                serde_json::to_string(ids)?
            ])?;
        Ok(())
    }

    /// The scheduled post's own explicit timer can include its automatic pin.
    /// Other pins, including an ordinary timed post pinned by hand, are protected.
    pub fn protect_pin(&self, chat: i64, id: i64) -> Result<()> {
        self.0.prepare_cached(
            "UPDATE deletion_queue SET due=0,kind=NULL,author=NULL
             WHERE chat=?1 AND message_id=?2 AND due>0 AND NOT (
               coalesce(kind,'') GLOB 'repeatDeleteAfter[1-9]*'
               AND coalesce((SELECT json_extract(s.config,'$.repeatPin'||substr(kind,length('repeatDeleteAfter')+1))
                             FROM settings AS s WHERE s.chat=?1),0)=1
             )"
        )?.execute(params![chat,id])?;
        Ok(())
    }

    pub(super) fn init_history(&self) -> Result<()> {
        let tx = self.write()?;
        let has_topic: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('deletion_queue') WHERE name='topic')",
            [],
            |r| r.get(0),
        )?;
        for (column, sql) in [
            (
                "author",
                "ALTER TABLE deletion_queue ADD COLUMN author INTEGER",
            ),
            ("kind", "ALTER TABLE deletion_queue ADD COLUMN kind TEXT"),
        ] {
            let present: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('deletion_queue') WHERE name=?1)",
                [column],
                |r| r.get(0),
            )?;
            if !present {
                tx.execute_batch(sql)?;
            }
        }
        if !has_topic {
            // NULL keeps old entries available to the global cleanup screen,
            // but avoids guessing their topic when selecting a range.
            tx.execute_batch("ALTER TABLE deletion_queue ADD COLUMN topic INTEGER;")?;
        }
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS deletion_topics ON deletion_queue(chat,topic,message_id);",
        )?;
        tx.commit()?;
        Ok(())
    }

    // Recheck the queue after the Telegram request and before each deletion
    // batch. A cancelled timer must never come back via a network retry.
    pub fn pending_timers(&self, chat: i64, ids: &[i64], now: i64) -> Result<Vec<DeletionTimer>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT d.message_id, coalesce(d.author,0),
                (coalesce(m.role,'user')!='user' OR EXISTS (
                 SELECT 1 FROM named_grants AS g WHERE g.chat=d.chat AND g.member=d.author
                 AND (g.expires=0 OR g.expires>?3))),
                coalesce(d.kind GLOB '*NoticeAfter' OR d.kind GLOB 'repeatDeleteAfter[1-9]*',0)
             FROM deletion_queue AS d LEFT JOIN members AS m ON m.chat=d.chat AND m.id=d.author
             WHERE d.chat=?1 AND d.message_id IN (SELECT value FROM json_each(?2))
               AND d.due>0 AND d.due<=?3 AND d.sent>?3-172800 ORDER BY d.due,d.seq",
        )?;
        let rows = stmt.query_map(params![chat, serde_json::to_string(ids)?, now], |r| {
            Ok(DeletionTimer {
                message: r.get(0)?,
                author: r.get(1)?,
                staff: r.get(2)?,
                notice: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn scoped_preview(
        &self,
        chat: i64,
        topic: i64,
        now: i64,
        first: i64,
        last: i64,
        limit: Option<i64>,
    ) -> Result<Value> {
        ensure!(
            chat < 0
                && topic >= 0
                && first > 0
                && last >= first
                && limit.is_none_or(|n| (1..=10_000).contains(&n)),
            "Недопустимый диапазон сообщений."
        );
        Ok(self.0.query_row(
            "SELECT count(*),max(seq),min(message_id),max(message_id) FROM (
                SELECT seq,message_id FROM deletion_queue WHERE chat=?1 AND topic=?2
                AND sent>?3-172800 AND sent<=?3 AND message_id BETWEEN ?4 AND ?5
                ORDER BY message_id DESC LIMIT ?6
             ) HAVING count(*)>0",
             [chat,topic,now,first,last,limit.unwrap_or(-1)],|r|Ok(json!({
                 "count":r.get::<_,i64>(0)?,"cutoff":r.get::<_,i64>(1)?,"first":r.get::<_,i64>(2)?,
                 "last":r.get::<_,i64>(3)?,"topic":topic,"until":now
             }))).optional()?.unwrap_or(Value::Null))
    }

    pub(super) fn scoped_batch(&self, chat: i64, now: i64, snapshot: &Value) -> Result<Vec<i64>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT message_id FROM deletion_queue
            WHERE chat=?1 AND topic=?2 AND sent>?3-172800 AND sent<=?4 AND seq<=?5
            AND message_id BETWEEN ?6 AND ?7 ORDER BY message_id LIMIT 100",
        )?;
        Ok(stmt
            .query_map(
                params![
                    chat,
                    snapshot["topic"].as_i64(),
                    now,
                    snapshot["until"].as_i64(),
                    snapshot["cutoff"].as_i64(),
                    snapshot["first"].as_i64(),
                    snapshot["last"].as_i64()
                ],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_messages_and_topics_do_not_cross_the_selected_bounds() -> Result<()> {
        let s = Store::open(":memory:")?;
        for (mid, topic) in [(1, 0), (2, 9), (3, 0), (4, 9), (5, 9), (7, 9), (9, 9)] {
            s.track_deletion(-1001, mid, 100, 0, topic)?;
        }
        let range = s.scoped_preview(-1001, 9, 100, 2, 7, None)?;
        let recent = s.scoped_preview(-1001, 9, 100, 1, 7, Some(2))?;
        s.track_deletion(-1001, 6, 99, 0, 9)?;
        assert_eq!(s.deletion_batch(-1001, 100, &range)?, [2, 4, 5, 7]);
        assert_eq!(s.deletion_batch(-1001, 100, &recent)?, [5, 7]);
        assert!(s.deletion_batch(-1001, 172900, &range)?.is_empty());
        assert_eq!(s.deletion_preview(-1001, 100, None)?["count"], 8);
        Ok(())
    }

    #[test]
    fn old_rows_with_unknown_topics_remain_available_only_to_global_cleanup() -> Result<()> {
        let s = Store(rusqlite::Connection::open_in_memory()?);
        s.0.execute_batch(super::super::SCHEMA)?;
        s.0.execute(
            "INSERT INTO deletion_queue(chat,message_id,sent,due) VALUES(-1,1,100,0)",
            [],
        )?;
        s.init_history()?;
        s.init_history()?;
        assert!(s.scoped_preview(-1, 0, 100, 1, 2, None)?.is_null());
        assert_eq!(s.deletion_preview(-1, 100, None)?["count"], 1);
        Ok(())
    }
}
