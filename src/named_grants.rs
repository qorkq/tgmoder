//! A role definition lives in the group's settings. Only an opaque role ID is
//! stored with a member, so reusing a name cannot revive a deleted grant.
use super::{Result, Store, Value, ensure, json, params};
use std::collections::BTreeSet;

impl Store {
    pub fn named_grants(&self, group: i64, member: i64, now: i64) -> Result<Value> {
        let mut q = self.0.prepare_cached(
            "SELECT role,expires FROM named_grants
             WHERE chat=?1 AND member=?2 AND (expires=0 OR expires>?3) ORDER BY role",
        )?;
        let mut grants = json!({});
        for row in q.query_map([group, member, now], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (key, expires) = row?;
            grants[key] = json!(expires);
        }
        Ok(grants)
    }

    pub fn named_members(&self, group: i64, now: i64) -> Result<BTreeSet<i64>> {
        let mut q = self.0.prepare_cached(
            "SELECT DISTINCT member FROM named_grants
             WHERE chat=?1 AND (expires=0 OR expires>?2)",
        )?;
        Ok(q.query_map([group, now], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// None revokes, Some(0) is permanent, and a positive value is the deadline.
    pub fn set_named_grant(
        &self,
        group: i64,
        member: i64,
        role: &str,
        expires: Option<i64>,
    ) -> Result<()> {
        ensure!(
            group < 0 && member > 0 && !role.is_empty() && expires.is_none_or(|at| at >= 0),
            "Недопустимая роль."
        );
        if let Some(until) = expires {
            let count = self.0.execute(
                "INSERT INTO named_grants(chat,member,role,expires)
              SELECT ?1,?2,?3,?4 WHERE EXISTS(
                  SELECT 1 FROM settings AS s,json_each(s.config,'$.namedRoles') AS r
                  WHERE s.chat=?1 AND r.key=?3 AND r.type='object')
              AND EXISTS(SELECT 1 FROM members WHERE chat=?1 AND id=?2 AND active=1 AND is_bot=0)
              ON CONFLICT(chat,member,role) DO UPDATE SET expires=excluded.expires",
                params![group, member, role, until],
            )?;
            ensure!(count == 1, "Участник вышел из группы или роль уже удалена.");
        } else {
            self.0.execute(
                "DELETE FROM named_grants WHERE chat=?1 AND member=?2 AND role=?3",
                params![group, member, role],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grant_lifetime_is_scoped_to_a_member_chat_and_role_definition() -> Result<()> {
        let db = Store::open(":memory:")?;
        for chat in [-1001, -1002] {
            db.save(
                chat,
                &json!({"namedRoles":{"abc":{"name":"Первая"},"def":{"name":"Вторая"}}}),
                10,
            )?;
            db.observe(chat, &json!({"id":42,"first_name":"Тест"}), 10, "join")?;
            db.set_named_grant(chat, 42, "abc", Some(500))?;
            db.set_named_grant(chat, 42, "def", Some(0))?;
        }
        assert!(db.set_named_grant(-1001, 43, "def", Some(0)).is_err());
        assert!(db.set_named_grant(-1001, 42, "unknown", Some(0)).is_err());
        assert_eq!(db.named_grants(-1001, 42, 499)?, json!({"abc":500,"def":0}));
        assert_eq!(db.named_grants(-1001, 42, 500)?, json!({"def":0}));
        db.save(
            -1001,
            &json!({"namedRoles":{"new":{"name":"Первая"},"def":{"name":"Вторая"}}}),
            100,
        )?;
        assert_eq!(db.named_grants(-1001, 42, 100)?, json!({"def":0}));
        assert_eq!(db.named_grants(-1002, 42, 100)?, json!({"abc":500,"def":0}));
        db.expire_roles(500)?;
        assert_eq!(db.named_members(-1001, 500)?, BTreeSet::from([42]));
        db.observe(-1001, &json!({"id":42}), 501, "leave")?;
        db.observe(-1001, &json!({"id":42}), 502, "join")?;
        assert!(db.named_members(-1001, 502)?.is_empty());
        assert_eq!(db.named_grants(-1002, 42, 502)?, json!({"def":0}));
        db.set_role(-1002, 42, "user")?;
        assert!(db.named_members(-1002, 502)?.is_empty());
        Ok(())
    }
}
