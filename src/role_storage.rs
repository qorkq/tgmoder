//! Individual role deadlines survive restarts. Primary and additional roles
//! are rewritten together so permission checks never see a partial change.
use super::{Result, Store, Value, ensure, json, params};

impl Store {
    pub(super) fn clear_grants(
        tx: &rusqlite::Transaction<'_>,
        chat: i64,
        member: i64,
    ) -> Result<()> {
        for statement in [
            "DELETE FROM additional_roles WHERE chat=?1 AND member=?2",
            "DELETE FROM role_expiry WHERE chat=?1 AND member=?2",
            "DELETE FROM named_grants WHERE chat=?1 AND member=?2",
            "DELETE FROM management_chats WHERE chat=?1 AND actor=?2",
        ] {
            tx.prepare_cached(statement)?.execute([chat, member])?;
        }
        tx.execute(
            "DELETE FROM state WHERE key=?1",
            [format!("free:{chat}:{member}")],
        )?;
        Ok(())
    }

    /// Older databases retained built-in privileges after a departure. Only an
    /// explicit leave event qualifies. An unseen or inactive member does not.
    pub(super) fn clear_departed_roles(&self) -> Result<()> {
        let tx = self.write()?;
        let stale = tx
            .prepare("SELECT chat,id FROM members WHERE membership=-1 AND role!='user'")?
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (chat, member) in stale {
            Self::clear_grants(&tx, chat, member)?;
            tx.execute(
                "UPDATE members SET role='user' WHERE chat=?1 AND id=?2",
                [chat, member],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_role(&self, chat: i64, id: i64, role: &str) -> Result<()> {
        let roles = if role == "user" {
            vec![]
        } else {
            vec![role.to_string()]
        };
        self.edit_roles(chat, id, &roles, Some((role, 0)))
    }

    pub fn channel_handle(&self, chat: i64, username: &str, now: i64) -> Result<Option<i64>> {
        let mut stmt=self.0.prepare_cached(
            "SELECT json_extract(value,'$.item.id') FROM state
             WHERE key GLOB ?1 AND expires>?2 AND json_extract(value,'$.item.username')=?3 COLLATE NOCASE LIMIT 2")?;
        let matches = stmt
            .query_map(
                params![format!("sender-seen:{chat}:*"), now, username],
                |r| r.get::<_, i64>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(match matches.as_slice() {
            [id] => Some(*id),
            _ => None,
        })
    }

    pub fn channel_staff(&self, chat: i64, now: i64) -> Result<Vec<Value>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT value FROM state WHERE key GLOB ?1 AND (expires=0 OR expires>?2) ORDER BY key",
        )?;
        let rows = stmt.query_map(params![format!("channel-role:{chat}:*"), now], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn revoke_channel_grants(&self, chat: i64) -> Result<()> {
        self.0.execute("DELETE FROM state WHERE key GLOB ?1 OR (key GLOB 'chrole:*' AND json_extract(value,'$.group')=?2)",
            params![format!("channel-role:{chat}:*"),chat])?;
        Ok(())
    }

    pub fn roles(&self, chat: i64, id: i64) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT role FROM members WHERE chat=?1 AND id=?2 AND role!='user'
            UNION ALL SELECT role FROM additional_roles WHERE chat=?1 AND member=?2 ORDER BY role",
        )?;
        Ok(stmt
            .query_map([chat, id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_roles(&self, chat: i64, id: i64, roles: &[String]) -> Result<()> {
        self.edit_roles(chat, id, roles, None)
    }

    /// A card toggle preserves the timers of untouched roles. A named grant
    /// replaces only its own previous deadline, including an explicit zero.
    pub fn edit_roles(
        &self,
        chat: i64,
        id: i64,
        roles: &[String],
        grant: Option<(&str, i64)>,
    ) -> Result<()> {
        // Keep a primary role for legacy lookups, reporting and filter exemptions.
        const ORDER: &[&str] = &[
            "cofounder",
            "moderator",
            "manager",
            "muter",
            "cleaner",
            "helper",
            "free",
        ];
        let mut selected = ORDER
            .iter()
            .copied()
            .filter(|r| roles.iter().any(|s| s == r))
            .collect::<Vec<_>>();
        ensure!(
            selected.len() == roles.len()
                && (selected.len() <= 1 || !selected.contains(&"cofounder")),
            "Неверное сочетание ролей."
        );
        let tx = self.write()?;
        if let Some((role, until)) = grant {
            ensure!(
                until >= 0
                    && ((role == "user" && selected.is_empty() && until == 0)
                        || selected.contains(&role)),
                "Неверный срок назначения роли."
            );
            tx.execute(
                "DELETE FROM role_expiry WHERE chat=?1 AND member=?2 AND role=?3",
                params![chat, id, role],
            )?;
            if until > 0 {
                tx.execute(
                    "INSERT INTO role_expiry(chat,member,role,expires) VALUES(?1,?2,?3,?4)",
                    params![chat, id, role, until],
                )?;
            }
        }
        if grant.is_some_and(|(role, _)| role == "user" || role == "cofounder") {
            tx.execute(
                "DELETE FROM named_grants WHERE chat=?1 AND member=?2",
                [chat, id],
            )?;
        }
        let free_key = format!("free:{chat}:{id}");
        if selected.contains(&"free") {
            tx.execute(
                "INSERT OR IGNORE INTO state(key,value,expires) VALUES (?1,?2,0)",
                params![
                    free_key,
                    json!({"revision":format!("{:032x}",rand::random::<u128>())}).to_string()
                ],
            )?;
        } else {
            tx.execute("DELETE FROM state WHERE key=?1", [free_key])?;
        }
        let primary = if selected.is_empty() {
            "user"
        } else {
            selected.remove(0)
        };
        if primary == "cofounder" {
            tx.execute(
                "INSERT OR IGNORE INTO management_chats(actor,chat) VALUES (?1,?2)",
                [id, chat],
            )?;
        } else {
            tx.execute(
                "DELETE FROM management_chats WHERE chat=?1 AND actor=?2
                 AND EXISTS(SELECT 1 FROM members WHERE chat=?1 AND id=?2 AND role='cofounder')",
                [chat, id],
            )?;
        }
        tx.execute(
            "INSERT INTO members(chat,id,role) VALUES (?1,?2,?3)
            ON CONFLICT(chat,id) DO UPDATE SET role=excluded.role",
            params![chat, id, primary],
        )?;
        tx.execute(
            "DELETE FROM additional_roles WHERE chat=?1 AND member=?2",
            [chat, id],
        )?;
        for role in selected {
            tx.execute(
                "INSERT INTO additional_roles(chat,member,role) VALUES (?1,?2,?3)",
                params![chat, id, role],
            )?;
        }
        tx.execute(
            "DELETE FROM role_expiry WHERE chat=?1 AND member=?2 AND role NOT IN (
                SELECT role FROM members WHERE chat=?1 AND id=?2
                UNION SELECT role FROM additional_roles WHERE chat=?1 AND member=?2
            )",
            [chat, id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn role_deadlines(&self, chat: i64, id: i64) -> Result<Value> {
        let mut stmt = self.0.prepare_cached(
            "SELECT role,expires FROM role_expiry WHERE chat=?1 AND member=?2 ORDER BY role",
        )?;
        let mut result = json!({});
        for row in stmt.query_map([chat, id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (role, until) = row?;
            result[role] = json!(until);
        }
        Ok(result)
    }

    pub fn expire_roles(&self, now: i64) -> Result<usize> {
        let due = self
            .0
            .prepare_cached("SELECT DISTINCT chat,member FROM role_expiry WHERE expires<=?1")?
            .query_map([now], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut removed = self.0.execute(
            "DELETE FROM named_grants WHERE expires>0 AND expires<=?1",
            [now],
        )?;
        for (chat, id) in due {
            let deadlines = self.role_deadlines(chat, id)?;
            let mut roles = self.roles(chat, id)?;
            let old = roles.len();
            roles.retain(|role| deadlines[role].as_i64().is_none_or(|until| until > now));
            removed += old - roles.len();
            self.set_roles(chat, id, &roles)?;
        }
        Ok(removed)
    }
}

impl Store {
    /// One row per live group-local assignment. Telegram administrators without
    /// a special role belong in /staff and are not implicit assignments here.
    pub fn assigned_roles(
        &self,
        chat: i64,
        now: i64,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<Value>> {
        ensure!(
            chat < 0 && (0..=10_000_000).contains(&offset) && (1..=64).contains(&limit),
            "Укажите страницу списка."
        );
        let mut stmt = self.0.prepare_cached(
            "WITH grants(member,role) AS (
                SELECT id, role FROM members WHERE chat=?1 AND role!='user'
                UNION ALL SELECT member,role FROM additional_roles WHERE chat=?1
            ), assignments(member,role,expires,custom) AS (
                SELECT g.member,g.role,COALESCE(e.expires,0),0 FROM grants g
                    LEFT JOIN role_expiry e ON e.chat=?1 AND e.member=g.member AND e.role=g.role
                UNION ALL SELECT member,role,expires,1 FROM named_grants WHERE chat=?1
            ), staff(id,name,username,role,expires,custom) AS (
                SELECT m.id,m.name,m.username,a.role,a.expires,a.custom
                FROM assignments a JOIN members m ON m.chat=?1 AND m.id=a.member
                WHERE m.active=1 AND m.is_bot=0 AND m.id>0 AND (a.expires=0 OR a.expires>?2)
                UNION ALL
                SELECT json_extract(value,'$.id'),json_extract(value,'$.title'),'',
                       json_extract(value,'$.role'),expires,0
                FROM state WHERE key GLOB ?3 AND (expires=0 OR expires>?2)
            )
            SELECT * FROM staff ORDER BY id,custom,role LIMIT ?4 OFFSET ?5",
        )?;
        let rows=stmt.query_map(params![chat,now,format!("channel-role:{chat}:*"),limit+1,offset], |r|{
            Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,"username":r.get::<_,String>(2)?,
                "role":r.get::<_,String>(3)?,"expires":r.get::<_,i64>(4)?,"custom":r.get::<_,bool>(5)?}))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_databases_only_lose_roles_after_explicit_departures() -> Result<()> {
        let db = Store::open(":memory:")?;
        db.set_role(-7, 1, "cofounder")?;
        db.edit_roles(
            -7,
            2,
            &["muter".into(), "free".into()],
            Some(("muter", 500)),
        )?;
        db.0.execute("UPDATE members SET membership=-1 WHERE id=2", [])?;
        db.clear_departed_roles()?;
        db.clear_departed_roles()?;
        assert_eq!(db.roles(-7, 1)?, ["cofounder"]);
        assert!(db.roles(-7, 2)?.is_empty());
        assert_eq!(db.role_deadlines(-7, 2)?, json!({}));
        assert!(db.get("free:-7:2", 0)?.is_null());
        db.set_role(-7, 1, "user")?;
        assert!(db.management_groups(1, 10, 0)?.is_empty());
        Ok(())
    }

    #[test]
    fn primary_role_can_expire_without_revoking_a_different_grant() -> Result<()> {
        let db = Store::open(":memory:")?;
        let roles = vec!["muter".into(), "moderator".into()];
        db.edit_roles(-7, 1, &roles, Some(("moderator", 250)))?;
        db.edit_roles(-7, 1, &roles, Some(("muter", 350)))?;
        db.set_role(-8, 1, "moderator")?;
        assert_eq!(db.expire_roles(249)?, 0);
        assert_eq!(db.expire_roles(250)?, 1);
        assert_eq!(db.member(-7, 1)?["role"], "muter");
        assert_eq!(db.member(-8, 1)?["role"], "moderator");
        assert_eq!(db.role_deadlines(-7, 1)?, json!({"muter":350}));
        db.set_role(-7, 1, "muter")?;
        assert_eq!(db.expire_roles(350)?, 0);
        assert_eq!(db.roles(-7, 1)?, ["muter"]);
        Ok(())
    }

    #[test]
    fn later_grants_do_not_inherit_removed_timers_or_exemptions() -> Result<()> {
        let db = Store::open(":memory:")?;
        db.edit_roles(-7, 1, &["free".into()], Some(("free", 250)))?;
        let before = db.get("free:-7:1", 0)?;
        db.set_roles(-7, 1, &[])?;
        assert!(db.get("free:-7:1", 0)?.is_null());
        db.set_roles(-7, 1, &["free".into()])?;
        assert_ne!(before, db.get("free:-7:1", 0)?);
        assert_eq!(db.expire_roles(300)?, 0);
        db.edit_roles(-7, 1, &["free".into()], Some(("free", 400)))?;
        assert_eq!(db.expire_roles(400)?, 1);
        assert!(db.get("free:-7:1", 0)?.is_null());
        assert_eq!(db.member(-7, 1)?["role"], "user");
        assert!(db.edit_roles(-7, 1, &[], Some(("free", 950))).is_err());
        Ok(())
    }
}
