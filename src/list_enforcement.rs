//! Opt-in enforcement for connected lists. Every job names the exact
//! connection and entry. Removing either also cancels queued work.
use super::{OptionalExtension, Result, Store, Value, ensure, json, params};

const STALE: &str = "Список изменился. Откройте настройки заново.";
const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS deny_auto (
    chat INTEGER NOT NULL, link TEXT NOT NULL, permit TEXT NOT NULL, owner INTEGER NOT NULL,
    since INTEGER NOT NULL, paused INTEGER NOT NULL DEFAULT 0,
    banned INTEGER NOT NULL DEFAULT 0, skipped INTEGER NOT NULL DEFAULT 0, failed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(chat,link)
);
CREATE TABLE IF NOT EXISTS deny_tasks (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, chat INTEGER NOT NULL, link TEXT NOT NULL,
    member INTEGER NOT NULL, created INTEGER NOT NULL, ready INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0, started INTEGER NOT NULL DEFAULT 0,
    UNIQUE(chat,link,member)
);
CREATE INDEX IF NOT EXISTS deny_work ON deny_tasks(ready,seq) WHERE started=0;
CREATE INDEX IF NOT EXISTS deny_age ON deny_tasks(created);
CREATE TRIGGER IF NOT EXISTS deny_disconnect AFTER DELETE ON deny_groups BEGIN
    DELETE FROM deny_auto WHERE chat=OLD.chat AND link=OLD.link;
    DELETE FROM deny_tasks WHERE chat=OLD.chat AND link=OLD.link;
END;
CREATE TRIGGER IF NOT EXISTS deny_remove AFTER DELETE ON deny_entries BEGIN
    DELETE FROM deny_tasks WHERE member=OLD.member AND (chat,link) IN
        (SELECT chat,link FROM deny_groups WHERE list_id=OLD.list_id);
END;
";
const CANDIDATES:&str="SELECT m.id FROM deny_groups g
    JOIN deny_auto a ON a.chat=g.chat AND a.link=g.link
    JOIN deny_entries e ON e.list_id=g.list_id
    JOIN members m ON m.chat=g.chat AND m.id=e.member
    WHERE g.chat=?1 AND g.link=?2 AND a.paused=0 AND m.id>0 AND m.active=1
    AND m.id!=a.owner AND m.is_bot=0 AND m.role='user'
    AND (e.expires=0 OR e.expires>?3+60)
    AND NOT EXISTS (SELECT 1 FROM named_grants r WHERE r.chat=m.chat AND r.member=m.id AND (r.expires=0 OR r.expires>?3))
    AND NOT EXISTS (SELECT 1 FROM additional_roles r WHERE r.chat=m.chat AND r.member=m.id)
    AND NOT EXISTS (SELECT 1 FROM deny_tasks t WHERE t.chat=m.chat AND t.member=m.id)
    AND NOT EXISTS (SELECT 1 FROM state s WHERE s.key='sanction:'||m.chat||':'||m.id
        AND (s.expires=0 OR s.expires>?3) AND json_extract(s.value,'$.action')='ban')
    ORDER BY m.id LIMIT 20";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListTask {
    pub seq: i64,
    pub group: i64,
    pub member: i64,
    pub owner: i64,
    pub link: String,
    pub permit: String,
    pub expires: i64,
    pub created: i64,
    pub attempts: i64,
}

pub enum ListResult {
    Banned,
    Skipped,
    Failed,
}

impl Store {
    pub(super) fn init_enforcement(&self) -> Result<()> {
        self.0.execute_batch(SCHEMA)?;
        let tx = self.write()?;
        // A crash between the reservation and Telegram's answer leaves an
        // unknown result. Report it, but never replay the write blindly.
        tx.execute(
            "UPDATE deny_auto SET failed=failed+(SELECT count(*) FROM deny_tasks t
                 WHERE t.started=1 AND t.chat=deny_auto.chat AND t.link=deny_auto.link)",
            [],
        )?;
        tx.execute("DELETE FROM deny_tasks WHERE started=1", [])?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn queue_list_change(
        tx: &rusqlite::Transaction<'_>,
        list: &str,
        id: i64,
        now: i64,
    ) -> Result<()> {
        // A new revision has a new seq, even for consecutive edits in the
        // same second. An in-flight check cannot approve a replacement.
        tx.execute(
            "INSERT OR REPLACE INTO deny_tasks(chat,link,member,created,ready)
           SELECT g.chat,g.link,?2,?3,?3 FROM deny_groups g
           JOIN deny_auto a ON a.chat=g.chat AND a.link=g.link
           JOIN members m ON m.chat=g.chat AND m.id=?2
           WHERE g.list_id=?1 AND a.paused=0 AND a.owner<>?2 AND m.active=1 AND m.is_bot=0",
            params![list, id, now],
        )?;
        Ok(())
    }

    pub fn instant_status(&self, group: i64, link: &str) -> Result<Value> {
        Ok(self
            .0
            .query_row(
                "SELECT owner,permit,since,paused,banned,skipped,failed,
            (SELECT count(*) FROM deny_tasks t WHERE t.chat=a.chat AND t.link=a.link)
            FROM deny_auto a WHERE a.chat=?1 AND a.link=?2",
                params![group, link],
                |row| {
                    Ok(json!({
                        "owner":row.get::<_,i64>(0)?,"permit":row.get::<_,String>(1)?,
                        "since":row.get::<_,i64>(2)?,"paused":row.get::<_,bool>(3)?,
                        "banned":row.get::<_,i64>(4)?,"skipped":row.get::<_,i64>(5)?,
                        "failed":row.get::<_,i64>(6)?,"pending":row.get::<_,i64>(7)?
                    }))
                },
            )
            .optional()?
            .unwrap_or(Value::Null))
    }

    pub fn enable_instant(
        &self,
        group: i64,
        link: &str,
        owner: i64,
        revision: i64,
        now: i64,
    ) -> Result<()> {
        let tx = self.write()?;
        let new = format!("{:032x}", rand::random::<u128>());
        ensure!(
            owner > 0
                && group < 0
                && tx.execute(
                    "INSERT INTO deny_auto(chat,link,owner,since,permit)
            SELECT g.chat,g.link,?3,?4,?5 FROM deny_groups g JOIN deny_lists l ON l.id=g.list_id
            WHERE g.chat=?1 AND g.link=?2 AND l.revision=?6
            ON CONFLICT(chat,link) DO UPDATE SET paused=0,owner=?3,permit=?5,since=?4,
              banned=0,skipped=0,failed=0 WHERE paused=1",
                    params![group, link, owner, now, new, revision]
                )? == 1,
            "{STALE}"
        );
        tx.commit()?;
        Ok(())
    }

    pub fn pause_instant(&self, group: i64, permit: Option<&str>) -> Result<()> {
        let tx = self.write()?;
        tx.execute(
            "UPDATE deny_auto SET paused=1 WHERE chat=?1 AND (?2 IS NULL OR permit=?2)",
            params![group, permit],
        )?;
        tx.execute(
            "DELETE FROM deny_tasks WHERE chat=?1 AND link IN
            (SELECT link FROM deny_auto WHERE chat=?1 AND paused=1)",
            [group],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn instant_candidates(&self, group: i64, link: &str, now: i64) -> Result<Vec<i64>> {
        let mut stmt = self.0.prepare_cached(CANDIDATES)?;
        let entries = stmt
            .query_map(params![group, link, now], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(entries)
    }

    pub fn enqueue_candidates(
        &self,
        group: i64,
        link: &str,
        permit: &str,
        ids: &[i64],
        now: i64,
    ) -> Result<()> {
        let tx = self.write()?;
        let status = self.instant_status(group, link)?;
        ensure!(
            !ids.is_empty()
                && ids.len() <= 20
                && status["permit"] == permit
                && status["paused"] == false
                && self.instant_candidates(group, link, now)? == ids,
            "{STALE}"
        );
        for id in ids {
            tx.execute(
                "INSERT INTO deny_tasks(chat,link,member,created,ready) VALUES (?1,?2,?3,?4,?4)",
                params![group, link, id, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn next_list_task(&self, now: i64) -> Result<Option<ListTask>> {
        Ok(self.0.prepare_cached("SELECT t.seq,t.chat,t.member,a.owner,t.link,a.permit,e.expires,t.created,t.attempts
            FROM deny_tasks t
            JOIN deny_auto a ON a.chat=t.chat AND a.link=t.link
            JOIN deny_groups g ON g.chat=t.chat AND g.link=t.link
            JOIN deny_entries e ON e.list_id=g.list_id AND e.member=t.member
            WHERE t.started=0 AND t.ready<=?1 AND a.paused=0 ORDER BY t.ready,t.seq LIMIT 1")?
            .query_row([now],|r|Ok(ListTask{seq:r.get(0)?,group:r.get(1)?,member:r.get(2)?,owner:r.get(3)?,
                link:r.get(4)?,permit:r.get(5)?,expires:r.get(6)?,created:r.get(7)?,attempts:r.get(8)?})).optional()?)
    }

    pub fn list_task_current(&self, job: &ListTask, now: i64) -> Result<bool> {
        Ok(self.0.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM deny_tasks t
             JOIN deny_auto a ON a.chat=t.chat AND a.link=t.link
             JOIN deny_groups g ON g.chat=t.chat AND g.link=t.link
             JOIN deny_entries e ON e.list_id=g.list_id AND e.member=t.member
             JOIN members m ON m.chat=t.chat AND m.id=t.member
             WHERE t.seq=?1 AND t.chat=?2 AND t.member=?3 AND t.link=?4 AND t.started=0 AND t.ready<=?5
             AND a.permit=?6 AND a.owner=?7 AND a.paused=0 AND e.expires=?8
             AND (e.expires=0 OR e.expires BETWEEN ?5+60 AND ?5+31536000)
             AND t.created>?5-86400 AND m.active=1 AND m.is_bot=0 AND m.role='user'
             AND m.id>0 AND m.id<>a.owner
             AND NOT EXISTS (SELECT 1 FROM named_grants r WHERE r.chat=m.chat AND r.member=m.id AND (r.expires=0 OR r.expires>?5))
             AND NOT EXISTS (SELECT 1 FROM additional_roles r WHERE r.chat=m.chat AND r.member=m.id)
             AND NOT EXISTS (SELECT 1 FROM state s WHERE s.key='sanction:'||m.chat||':'||m.id
                 AND (s.expires=0 OR s.expires>?5) AND json_extract(s.value,'$.action')='ban'))")?
            .query_row(params![job.seq,job.group,job.member,job.link,now,job.permit,job.owner,job.expires],|r|r.get(0))?)
    }

    pub fn claim_list_task(&self, job: &ListTask, now: i64) -> Result<bool> {
        let tx = self.write()?;
        let claimed = self.list_task_current(job, now)?
            && tx.execute(
                "UPDATE deny_tasks SET started=1 WHERE seq=?1 AND started=0",
                [job.seq],
            )? == 1;
        tx.commit()?;
        Ok(claimed)
    }

    /// Only read failures and a definite Telegram 429 may requeue an item.
    pub fn retry_list_task(&self, job: &ListTask, after: i64, group_wait: bool) -> Result<()> {
        let tx = self.write()?;
        tx.execute(
            "UPDATE deny_tasks SET started=0,attempts=attempts+1,ready=?2 WHERE seq=?1",
            params![job.seq, after],
        )?;
        if group_wait {
            tx.execute(
                "UPDATE deny_tasks SET ready=max(ready,?2) WHERE chat=?1 AND started=0",
                params![job.group, after],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish_list_task(&self, job: &ListTask, result: ListResult) -> Result<()> {
        let tx = self.write()?;
        if tx.execute("DELETE FROM deny_tasks WHERE seq=?1", [job.seq])? == 1 {
            tx.execute(
                "UPDATE deny_auto SET banned=banned+?3,skipped=skipped+?4,failed=failed+?5
                WHERE chat=?1 AND permit=?2",
                params![
                    job.group,
                    job.permit,
                    matches!(result, ListResult::Banned),
                    matches!(result, ListResult::Skipped),
                    matches!(result, ListResult::Failed)
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A time-limited entry must never become a lifetime ban by accident.
    /// Permanent entries and the longest active deadline take precedence.
    pub fn shared_block_deadline(&self, chat: i64, id: i64, now: i64) -> Result<Option<i64>> {
        Ok(self
            .0
            .prepare_cached(
                "SELECT CASE WHEN min(e.expires)=0 THEN 0 ELSE max(e.expires) END
            FROM deny_groups g JOIN deny_entries e ON e.list_id=g.list_id
            WHERE g.chat=?1 AND e.member=?2 AND (e.expires=0 OR e.expires>?3)",
            )?
            .query_row([chat, id, now], |r| r.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::ListEntry;
    fn entry(member: i64, expires: i64) -> ListEntry {
        ListEntry {
            member,
            expires,
            note: "Редакторский комментарий".into(),
        }
    }
    fn connect(db: &Store) -> Result<(String, String)> {
        let id = db.create_list(10, "Личный")?;
        db.attach_list(-1001, 10, &id, None, 1, 80)?;
        let link = db.linked_lists(-1001, 80)?[0]["link"]
            .as_str()
            .unwrap()
            .to_string();
        Ok((id, link))
    }

    #[test]
    fn only_a_current_explicit_connection_may_enqueue_changes() -> Result<()> {
        let db = Store::open(":memory:")?;
        let (id, link) = connect(&db)?;
        db.observe(-1001, &json!({"id":42}), 90, "message")?;
        db.edit_list_entries(&id, 10, 1, &[entry(42, 0)], false, 91)?;
        assert!(db.next_list_task(92)?.is_none());
        db.enable_instant(-1001, &link, 10, 2, 93)?;
        assert!(db.next_list_task(94)?.is_none());
        assert_eq!(db.instant_candidates(-1001, &link, 95)?, [42]);
        db.edit_list_entries(&id, 10, 2, &[entry(42, 4000), entry(45, 0)], false, 100)?;
        let first = db.next_list_task(100)?.unwrap();
        assert_eq!(first.member, 42);
        assert_eq!(first.expires, 4000);
        db.edit_list_entries(&id, 10, 3, &[entry(42, 5000)], false, 100)?;
        let next = db.next_list_task(100)?.unwrap();
        assert_ne!(first.seq, next.seq);
        assert!(!db.claim_list_task(&first, 100)?);
        assert_eq!(next.expires, 5000);
        assert!(!db.claim_list_task(&next, 4941)?);
        db.set_role(-1001, 42, "free")?;
        assert!(!db.claim_list_task(&next, 101)?);
        db.set_role(-1001, 42, "user")?;
        db.edit_list_entries(&id, 10, 4, &[entry(42, 0)], true, 102)?;
        assert!(db.next_list_task(102)?.is_none());
        db.edit_list_entries(&id, 10, 5, &[entry(42, 0)], false, 103)?;
        assert!(db.next_list_task(103)?.is_some());
        db.detach_list(-1001, &link)?;
        assert!(db.next_list_task(104)?.is_none());
        assert!(db.instant_status(-1001, &link)?.is_null());
        db.attach_list(-1001, 10, &id, None, 6, 104)?;
        db.edit_list_entries(&id, 10, 6, &[entry(42, 0)], false, 105)?;
        assert!(db.next_list_task(105)?.is_none());
        Ok(())
    }

    #[test]
    fn manual_batches_are_capped_and_unchanged_and_unknown_writes_are_not_replayed() -> Result<()> {
        let db = Store::open(":memory:")?;
        let (id, link) = connect(&db)?;
        let rows: Vec<_> = (1..=35).map(|i| entry(i, 0)).collect();
        for row in &rows {
            db.observe(-1001, &json!({"id":row.member}), 91, "message")?;
        }
        db.edit_list_entries(&id, 10, 1, &rows, false, 92)?;
        db.enable_instant(-1001, &link, 10, 2, 93)?;
        let status = db.instant_status(-1001, &link)?;
        let permit = status["permit"].as_str().unwrap();
        let selection = db.instant_candidates(-1001, &link, 100)?;
        assert_eq!(selection.len(), 20);
        assert!(!selection.contains(&10));
        db.save(-1001, &json!({"namedRoles":{"staff":{}}}), 95)?;
        db.set_named_grant(-1001, 3, "staff", Some(500))?;
        assert!(
            db.enqueue_candidates(-1001, &link, permit, &selection, 101)
                .is_err()
        );
        let next = db.instant_candidates(-1001, &link, 101)?;
        db.enqueue_candidates(-1001, &link, permit, &next, 101)?;
        assert!(
            db.enqueue_candidates(-1001, &link, permit, &next, 101)
                .is_err()
        );
        let first = db.next_list_task(101)?.unwrap();
        assert!(db.claim_list_task(&first, 101)?);
        assert!(!db.claim_list_task(&first, 101)?);
        db.init_enforcement()?;
        assert_ne!(db.next_list_task(102)?.unwrap().seq, first.seq);
        assert_eq!(db.instant_status(-1001, &link)?["failed"], 1);
        db.pause_instant(-1001, Some(permit))?;
        assert!(db.next_list_task(103)?.is_none());
        db.enable_instant(-1001, &link, 10, 2, 105)?;
        db.pause_instant(-1001, Some(permit))?;
        assert_eq!(db.instant_status(-1001, &link)?["paused"], false);
        db.upgrade_group(-1001, -2002)?;
        assert!(db.instant_status(-1001, &link)?.is_null());
        assert!(db.instant_status(-2002, &link)?.is_null());
        assert!(db.on_shared_list(-2002, 1, 110)?);
        Ok(())
    }

    #[test]
    fn the_longest_unexpired_block_or_a_permanent_entry_wins_across_lists() -> Result<()> {
        let db = Store::open(":memory:")?;
        for (i, t) in [120, 160, 0].into_iter().enumerate() {
            let list = db.create_list(10, &format!("Список {i}"))?;
            db.attach_list(-1001, 10, &list, None, 1, 80)?;
            db.edit_list_entries(&list, 10, 1, &[entry(42, t)], false, 90)?;
            assert_eq!(db.shared_block_deadline(-1001, 42, 100)?, Some(t));
            if t == 0 {
                db.delete_list(&list, 10, 2)?;
            }
        }
        assert_eq!(db.shared_block_deadline(-1001, 42, 125)?, Some(160));
        assert_eq!(db.shared_block_deadline(-1001, 42, 160)?, None);
        assert_eq!(db.shared_block_deadline(-1002, 42, 100)?, None);
        Ok(())
    }
}
