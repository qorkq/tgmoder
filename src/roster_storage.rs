//! Group-scoped queries for the moderation diary and activity lists.
use super::{Result, Store, Value, ensure, json, params};

impl Store {
    pub fn draw_candidates(&self, group: i64) -> Result<Vec<i64>> {
        let mut q = self.0.prepare_cached(
            "SELECT id FROM members WHERE chat=?1 AND id>0 AND is_bot=0 AND active=1",
        )?;
        Ok(q.query_map([group], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn sanctions(&self, chat: i64, action: &str, now: i64, offset: i64) -> Result<Vec<Value>> {
        ensure!(
            matches!(action, "mute" | "ban") && chat < 0 && offset >= 0,
            "Некорректный список."
        );
        let mut stmt = self.0.prepare_cached(
            "SELECT value FROM state WHERE key GLOB ?1
            AND json_extract(value,'$.action')=?2 AND json_extract(value,'$.group')=?3
            AND (expires=0 OR expires>?4)
            AND (json_extract(value,'$.until')=0 OR json_extract(value,'$.until')>?4)
            ORDER BY coalesce(json_extract(value,'$.issued'),0) DESC, key
            LIMIT 8 OFFSET ?5",
        )?;
        stmt.query_map(
            params![format!("sanction:{chat}:*"), action, chat, now, offset],
            |r| r.get::<_, String>(0),
        )?
        .map(|r| Ok(serde_json::from_str(&r?)?))
        .collect()
    }

    /// Keep a bounded daily roll-up in addition to the pre-existing lifetime
    /// counter. An older group starts recording daily totals at upgrade time.
    pub fn ranking(
        &self,
        chat: i64,
        now: i64,
        days: i64,
        offset: i64,
        sort_invites: bool,
    ) -> Result<Vec<Value>> {
        ensure!(
            matches!(days, 0 | 1 | 7 | 30) && offset >= 0,
            "Некорректный период."
        );
        let floor = now.div_euclid(86400) + 1 - days;
        let mut stmt=self.0.prepare_cached(
            "WITH totals AS (
                SELECT member,SUM(messages) AS sent FROM member_days
                WHERE chat=?1 AND ?2>0 AND day BETWEEN ?3 AND ?4 GROUP BY member
            )
            SELECT m.id,m.username,m.name,CASE WHEN ?2=0 THEN m.messages ELSE coalesce(t.sent,0) END AS n,
            m.last_sent,m.invited,COUNT(*) OVER ()
            FROM members m LEFT JOIN totals t ON t.member=m.id
            WHERE m.chat=?1 AND m.id>0 AND m.active=1 AND m.is_bot=0
            AND ((?2=0 AND m.messages>0) OR (?2>0 AND t.sent>0))
            ORDER BY CASE WHEN ?5 THEN m.invited ELSE 0 END DESC,n DESC,m.last_sent DESC,m.id
            LIMIT 10 OFFSET ?6")?;
        Ok(stmt.query_map(params![chat,days,floor,now.div_euclid(86400),sort_invites,offset],|r|Ok(json!({
            "id":r.get::<_,i64>(0)?,"username":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
            "count":r.get::<_,i64>(3)?,"last":r.get::<_,i64>(4)?,"invited":r.get::<_,i64>(5)?,"total":r.get::<_,i64>(6)?
        })))?.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_sanctions_exclude_expired_retries_and_other_groups() -> Result<()> {
        let db = Store::open(":memory:")?;
        for (chat, id, action, until) in [
            (-1, 1, "mute", 0),
            (-1, 2, "mute", 150),
            (-1, 3, "ban", 0),
            (-11, 1, "mute", 0),
            (-1, 8, "mute", 80),
        ] {
            db.put(
                &format!("sanction:{chat}:{id}"),
                &json!({"group":chat,"id":id,"action":action,"until":until,"issued":id}),
                if until == 80 { 500 } else { until },
            )?;
        }
        let rows = db.sanctions(-1, "mute", 100, 0)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], 2);
        assert_eq!(db.sanctions(-1, "mute", 150, 0)?.len(), 1);
        assert!(db.sanctions(-1, "mute", 150, 1)?.is_empty());
        assert_eq!(db.sanctions(-1, "ban", 150, 0)?[0]["id"], 3);
        Ok(())
    }

    #[test]
    fn rankings_count_messages_in_utc_days_and_skip_bots_or_departures() -> Result<()> {
        let db = Store::open(":memory:")?;
        let now = 40 * 86400 + 30;
        for (id, age) in [(1, 0), (2, 0), (2, 1), (3, 7), (4, 30), (5, 0), (6, 0)] {
            db.observe(
                -1,
                &json!({"id":id,"is_bot":id==5}),
                now - age * 86400,
                "message",
            )?;
        }
        db.observe(-1, &json!({"id":6}), now, "leave")?;
        db.invite(-1, 1)?;
        db.observe(-2, &json!({"id":1}), now, "message")?;
        assert_eq!(db.ranking(-1, now, 0, 0, false)?.len(), 4);
        assert_eq!(db.ranking(-1, now, 1, 0, false)?.len(), 2);
        assert_eq!(db.ranking(-1, now, 7, 0, false)?[0]["id"], 2);
        assert_eq!(db.ranking(-1, now, 7, 0, true)?[0]["id"], 1);
        db.cleanup(now)?;
        assert_eq!(db.ranking(-1, now, 30, 0, false)?.len(), 3);
        assert_eq!(db.ranking(-1, now, 30, 0, false)?[0]["count"], 2);
        assert_eq!(db.ranking(-1, now, 0, 3, false)?[0]["total"], 4);
        Ok(())
    }
}
