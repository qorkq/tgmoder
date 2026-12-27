//! Shared lists are separate from portable group settings. A sharing code
//! authorizes a connection only. It never grants read or write access to IDs.
use super::{OptionalExtension, Result, Store, Value, ensure, json, params};
use std::collections::BTreeSet;

const STALE: &str = "Список изменился. Откройте его заново.";
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS deny_lists (
    id TEXT PRIMARY KEY, owner INTEGER NOT NULL, title TEXT NOT NULL COLLATE NOCASE,
    revision INTEGER NOT NULL DEFAULT 1, code TEXT UNIQUE, valid_until INTEGER NOT NULL DEFAULT 0,
    UNIQUE (owner, title)
);
CREATE TABLE IF NOT EXISTS deny_editors (
    list_id TEXT NOT NULL, actor INTEGER NOT NULL, PRIMARY KEY(list_id,actor)
);
CREATE INDEX IF NOT EXISTS editor_lists ON deny_editors(actor);
CREATE TABLE IF NOT EXISTS deny_entries (
    list_id TEXT NOT NULL, member INTEGER NOT NULL, expires INTEGER NOT NULL,
    editor INTEGER NOT NULL, changed INTEGER NOT NULL, note TEXT NOT NULL,
    PRIMARY KEY (list_id,member)
);
CREATE INDEX IF NOT EXISTS due_entries ON deny_entries(expires) WHERE expires>0;
CREATE TABLE IF NOT EXISTS deny_groups (
    chat INTEGER NOT NULL, list_id TEXT NOT NULL, actor INTEGER NOT NULL,
    link TEXT NOT NULL, PRIMARY KEY(chat,list_id)
);
CREATE INDEX IF NOT EXISTS linked_groups ON deny_groups(list_id);
";
const LIST_SELECT: &str = "SELECT l.id, l.owner, l.title, l.revision, l.valid_until,
    (SELECT count(*) FROM deny_entries e WHERE e.list_id=l.id AND (e.expires=0 OR e.expires>?1)),
    (SELECT count(*) FROM deny_groups g WHERE g.list_id=l.id),
    (SELECT count(*) FROM deny_editors d WHERE d.list_id=l.id)
    FROM deny_lists l ";

fn info(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":row.get::<_,String>(0)?,"owner":row.get::<_,i64>(1)?,
        "title":row.get::<_,String>(2)?,"revision":row.get::<_,i64>(3)?,
        "until":row.get::<_,i64>(4)?,"count":row.get::<_,i64>(5)?,
        "groups":row.get::<_,i64>(6)?,"editors":row.get::<_,i64>(7)?}),
    )
}

fn check_title(name: &str) -> Result<()> {
    ensure!(
        (1..=48).contains(&name.chars().count())
            && !name
                .chars()
                .any(|c| c.is_control()
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "Укажите название в одну строку, от 1 до 48 символов."
    );
    Ok(())
}

pub struct ListEntry {
    pub member: i64,
    pub expires: i64,
    pub note: String,
}

impl Store {
    pub(super) fn init_lists(&self) -> Result<()> {
        self.0.execute_batch(SCHEMA)?;
        Ok(())
    }

    pub fn create_list(&self, actor: i64, title: &str) -> Result<String> {
        let title = title.trim();
        check_title(title)?;
        ensure!(actor > 0, "Некорректный владелец списка.");
        let id = format!("{:016x}", rand::random::<u64>());
        let changed = self.0.execute(
            "INSERT OR IGNORE INTO deny_lists (id,owner,title)
            SELECT ?1,?2,?3 WHERE (SELECT count(*) FROM deny_lists WHERE owner=?2)<20",
            params![id, actor, title],
        )?;
        ensure!(
            changed == 1,
            "Название уже занято или достигнут предел в 20 списков."
        );
        Ok(id)
    }

    pub fn manageable_lists(&self, actor: i64, offset: i64, now: i64) -> Result<Vec<Value>> {
        ensure!(actor > 0 && (0..=1_000_000).contains(&offset), "{STALE}");
        let mut stmt = self.0.prepare(&format!(
            "{LIST_SELECT} WHERE l.owner=?2
            OR l.id IN (SELECT list_id FROM deny_editors WHERE actor=?2)
            ORDER BY (l.owner=?2) DESC,l.title,l.id LIMIT 9 OFFSET ?3"
        ))?;
        Ok(stmt
            .query_map(params![now, actor, offset], info)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn editable_list(&self, id: &str, actor: i64, now: i64) -> Result<Value> {
        let item = self
            .0
            .query_row(
                &format!(
                    "{LIST_SELECT} WHERE id=?2 AND (owner=?3
            OR EXISTS (SELECT 1 FROM deny_editors WHERE list_id=l.id AND actor=?3))"
                ),
                params![now, id, actor],
                info,
            )
            .optional()?;
        item.ok_or_else(|| anyhow::anyhow!(STALE))
    }

    pub fn shared_list(&self, code: &str, now: i64) -> Result<Value> {
        ensure!(
            code.len() == 32 && code.bytes().all(|c| c.is_ascii_hexdigit()),
            "Код списка недействителен."
        );
        self.0
            .query_row(
                &format!("{LIST_SELECT} WHERE code=?2 AND valid_until>?1"),
                params![now, code],
                info,
            )
            .optional()?
            .ok_or_else(|| {
                anyhow::anyhow!("Код списка истёк или отозван. Попросите владельца прислать новый.")
            })
    }

    pub fn rename_list(&self, id: &str, owner: i64, title: &str, revision: i64) -> Result<()> {
        let title = title.trim();
        check_title(title)?;
        ensure!(
            self.0.execute(
                "UPDATE OR IGNORE deny_lists SET title=?1,revision=revision+1
            WHERE id=?2 AND owner=?3 AND revision=?4",
                params![title, id, owner, revision]
            )? == 1,
            "Название уже занято или список изменился."
        );
        Ok(())
    }

    pub fn list_share_code(&self, id: &str, owner: i64, until: i64) -> Result<Option<String>> {
        let code = (until > 0).then(|| format!("{:032x}", rand::random::<u128>()));
        ensure!(
            until >= 0
                && self.0.execute(
                    "UPDATE deny_lists SET code=?1,valid_until=?2,revision=revision+1
            WHERE id=?3 AND owner=?4",
                    params![code, until, id, owner]
                )? == 1,
            "{STALE}"
        );
        Ok(code)
    }

    pub fn list_editors(&self, id: &str, owner: i64) -> Result<Vec<i64>> {
        let mut q = self.0.prepare(
            "SELECT actor FROM deny_editors d JOIN deny_lists l ON l.id=d.list_id
            WHERE l.id=?1 AND l.owner=?2 ORDER BY actor",
        )?;
        Ok(q.query_map(params![id, owner], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_editor(
        &self,
        id: &str,
        owner: i64,
        editor: i64,
        add: bool,
        revision: i64,
    ) -> Result<()> {
        ensure!(
            editor != owner && (1..(1i64 << 52)).contains(&editor),
            "Укажите ID другого пользователя."
        );
        let tx = self.write()?;
        ensure!(tx.execute("UPDATE deny_lists SET revision=revision+1 WHERE id=?1 AND owner=?2 AND revision=?3",
            params![id,owner,revision])?==1,"{STALE}");
        let n = if add {
            tx.execute(
                "INSERT OR IGNORE INTO deny_editors SELECT ?1,?2
                WHERE (SELECT count(*) FROM deny_editors WHERE list_id=?1)<10",
                params![id, editor],
            )?
        } else {
            tx.execute(
                "DELETE FROM deny_editors WHERE list_id=?1 AND actor=?2",
                params![id, editor],
            )?
        };
        ensure!(
            n == 1,
            "Проверьте ID редактора. В списке может быть до 10 редакторов."
        );
        tx.commit()?;
        Ok(())
    }

    pub fn list_entries(&self, id: &str, actor: i64, offset: i64, now: i64) -> Result<Vec<Value>> {
        self.editable_list(id, actor, now)?;
        ensure!((0..=10_000).contains(&offset), "{STALE}");
        let mut q=self.0.prepare("SELECT member,expires,note,editor,changed FROM deny_entries
            WHERE list_id=?1 AND (expires=0 OR expires>?2) ORDER BY changed DESC,member LIMIT 9 OFFSET ?3")?;
        Ok(q.query_map(params![id, now, offset], |r| {
            Ok(json!({"member":r.get::<_,i64>(0)?,
            "expires":r.get::<_,i64>(1)?,"note":r.get::<_,String>(2)?,"editor":r.get::<_,i64>(3)?,
            "changed":r.get::<_,i64>(4)?}))
        })?
        .collect::<rusqlite::Result<_>>()?)
    }

    pub fn edit_list_entries(
        &self,
        id: &str,
        actor: i64,
        revision: i64,
        rows: &[ListEntry],
        remove: bool,
        now: i64,
    ) -> Result<usize> {
        ensure!(
            (1..=100).contains(&rows.len()),
            "Укажите от 1 до 100 пользователей."
        );
        let tx = self.write()?;
        let meta = self.editable_list(id, actor, now)?;
        ensure!(meta["revision"] == revision, "{STALE}");
        let mut seen = BTreeSet::new();
        let mut count = 0;
        for row in rows {
            ensure!(
                (1..(1i64 << 52)).contains(&row.member)
                    && seen.insert(row.member)
                    && (row.expires == 0 || row.expires > now)
                    && row.note.chars().count() <= 180,
                "Проверьте ID, срок и причину. Повторять ID не нужно."
            );
            if remove {
                count += tx.execute(
                    "DELETE FROM deny_entries WHERE list_id=?1 AND member=?2",
                    params![id, row.member],
                )?;
            } else {
                count+=tx.execute("INSERT INTO deny_entries(list_id,member,expires,editor,changed,note)
                    VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(list_id,member) DO UPDATE SET
                    expires=excluded.expires,editor=excluded.editor,changed=excluded.changed,note=excluded.note",
                    params![id,row.member,row.expires,actor,now,row.note])?;
                Self::queue_list_change(&tx, id, row.member, now)?;
            }
        }
        let size: i64 = tx.query_row(
            "SELECT count(*) FROM deny_entries WHERE list_id=?1 AND (expires=0 OR expires>?2)",
            params![id, now],
            |r| r.get(0),
        )?;
        ensure!(
            size <= 10_000,
            "В списке может быть до 10 000 пользователей."
        );
        if count > 0 {
            tx.execute(
                "UPDATE deny_lists SET revision=revision+1 WHERE id=?1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(count)
    }

    pub fn linked_lists(&self, chat: i64, now: i64) -> Result<Vec<Value>> {
        let mut q=self.0.prepare(&format!("{LIST_SELECT} JOIN deny_groups dg ON dg.list_id=l.id WHERE dg.chat=?2 ORDER BY l.title,l.id"))?;
        let mut result = q
            .query_map(params![now, chat], info)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for entry in &mut result {
            let id = entry["id"].as_str().unwrap_or_default();
            entry["link"] = json!(self.0.query_row(
                "SELECT link FROM deny_groups WHERE chat=?1 AND list_id=?2",
                params![chat, id],
                |r| r.get::<_, String>(0)
            )?);
        }
        Ok(result)
    }

    pub fn attach_list(
        &self,
        chat: i64,
        actor: i64,
        id: &str,
        code: Option<&str>,
        revision: i64,
        now: i64,
    ) -> Result<()> {
        ensure!(chat < 0 && actor > 0, "{STALE}");
        let link = format!("{:016x}", rand::random::<u64>());
        let n = self.0.execute(
            "INSERT OR IGNORE INTO deny_groups (chat,list_id,actor,link)
            SELECT ?1,l.id,?2,?3 FROM deny_lists l WHERE l.id=?4 AND l.revision=?5
                AND (l.owner=?2 OR (l.code=?6 AND l.valid_until>?7))
                AND (SELECT count(*) FROM deny_groups WHERE chat=?1)<10",
            params![chat, actor, link, id, revision, code, now],
        )?;
        ensure!(
            n == 1,
            "Не удалось подключить список. Проверьте код и список подключений. В группе может быть до 10 списков."
        );
        Ok(())
    }

    pub fn detach_list(&self, chat: i64, link: &str) -> Result<()> {
        ensure!(
            self.0.execute(
                "DELETE FROM deny_groups WHERE chat=?1 AND link=?2",
                params![chat, link]
            )? == 1,
            "{STALE}"
        );
        Ok(())
    }

    pub fn on_shared_list(&self, chat: i64, member: i64, now: i64) -> Result<bool> {
        Ok(self
            .0
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM deny_groups g
            JOIN deny_entries e ON e.list_id=g.list_id WHERE g.chat=?1 AND e.member=?2
            AND (e.expires=0 OR e.expires>?3))",
            )?
            .query_row([chat, member, now], |r| r.get(0))?)
    }

    pub fn delete_list(&self, id: &str, owner: i64, revision: i64) -> Result<()> {
        let tx = self.write()?;
        ensure!(
            tx.execute(
                "DELETE FROM deny_lists WHERE id=?1 AND owner=?2 AND revision=?3",
                params![id, owner, revision]
            )? == 1,
            "{STALE}"
        );
        for table in ["deny_entries", "deny_groups", "deny_editors"] {
            tx.execute(&format!("DELETE FROM {table} WHERE list_id=?1"), [id])?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(member: i64, expires: i64) -> ListEntry {
        ListEntry {
            member,
            expires,
            note: "флуд".into(),
        }
    }

    #[test]
    fn only_a_current_editor_can_edit_and_shared_codes_never_grant_read_access() -> Result<()> {
        let db = Store::open(":memory:")?;
        let id = db.create_list(5, "Мой список")?;
        assert!(db.create_list(5, "Мой список").is_err());
        assert!(db.create_list(5, "\n  ").is_err());
        assert!(db.create_list(5, "анти\nспам").is_err());
        assert!(db.list_editor(&id, 6, 6, true, 1).is_err());
        db.list_editor(&id, 5, 6, true, 1)?;
        assert_eq!(db.list_editors(&id, 5)?, [6]);
        assert_eq!(db.manageable_lists(6, 0, 50)?[0]["id"], id);
        assert!(db.delete_list(&id, 6, 2).is_err());
        assert!(db.list_share_code(&id, 6, 100).is_err());
        assert!(
            db.edit_list_entries(&id, 6, 1, &[row(42, 0)], false, 50)
                .is_err()
        );
        db.edit_list_entries(&id, 6, 2, &[row(42, 0), row(43, 75)], false, 50)?;
        let items = db.list_entries(&id, 5, 0, 51)?;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["editor"], 6);
        assert_eq!(items[1]["note"], "флуд");
        assert_eq!(db.list_entries(&id, 6, 0, 75)?.len(), 1);
        let code = db.list_share_code(&id, 5, 200)?.unwrap();
        let info = db.shared_list(&code, 52)?;
        assert_eq!(info["count"], 2);
        assert!(db.list_entries(&id, 7, 0, 52).is_err());
        assert!(db.attach_list(-1, 7, &id, None, 4, 52).is_err());
        db.attach_list(-1, 7, &id, Some(&code), 4, 52)?;
        assert!(db.on_shared_list(-1, 42, 100)?);
        assert!(!db.on_shared_list(-2, 42, 100)?);
        assert!(db.on_shared_list(-1, 43, 74)?);
        assert!(!db.on_shared_list(-1, 43, 75)?);
        assert!(db.attach_list(-2, 7, &id, Some(&code), 4, 200).is_err());
        db.list_editor(&id, 5, 6, false, 4)?;
        assert!(db.list_entries(&id, 6, 0, 60).is_err());
        assert!(
            db.edit_list_entries(&id, 6, 5, &[row(42, 0)], true, 60)
                .is_err()
        );
        assert_eq!(db.edit_list_entries(&id, 5, 5, &[row(42, 0)], true, 60)?, 1);
        assert!(!db.on_shared_list(-1, 42, 61)?);
        assert!(db.on_shared_list(-1, 43, 61)?);
        db.cleanup(201)?;
        assert!(db.shared_list(&code, 201).is_err());
        assert!(db.list_entries(&id, 5, 0, 201)?.is_empty());
        Ok(())
    }

    #[test]
    fn invalid_bulk_input_rolls_back_and_disconnecting_never_affects_other_groups() -> Result<()> {
        let db = Store::open(":memory:")?;
        let id = db.create_list(50, "Правила")?;
        assert!(
            db.edit_list_entries(&id, 50, 1, &[row(11, 0), row(0, 0)], false, 1)
                .is_err()
        );
        assert_eq!(db.editable_list(&id, 50, 1)?["count"], 0);
        db.edit_list_entries(&id, 50, 1, &[row(11, 0)], false, 1)?;
        let code = db.list_share_code(&id, 50, 600)?.unwrap();
        db.attach_list(-50, 50, &id, None, 3, 100)?;
        db.attach_list(-51, 70, &id, Some(&code), 3, 100)?;
        db.list_share_code(&id, 50, 0)?;
        assert!(db.shared_list(&code, 100).is_err());
        assert!(db.attach_list(-52, 70, &id, Some(&code), 4, 100).is_err());
        assert!(db.on_shared_list(-51, 11, 101)?);
        let link = db.linked_lists(-50, 100)?[0]["link"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(db.detach_list(-51, &link).is_err());
        db.detach_list(-50, &link)?;
        assert!(!db.on_shared_list(-50, 11, 101)?);
        assert!(db.on_shared_list(-51, 11, 101)?);
        db.attach_list(-50, 50, &id, None, 4, 102)?;
        assert!(db.detach_list(-50, &link).is_err());
        db.rename_list(&id, 50, "новое имя", 4)?;
        assert_eq!(db.linked_lists(-51, 104)?[0]["title"], "новое имя");
        db.delete_list(&id, 50, 5)?;
        assert!(db.linked_lists(-50, 105)?.is_empty());
        assert!(!db.on_shared_list(-51, 11, 105)?);
        Ok(())
    }
}
