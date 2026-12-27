//! Daily admission events are scoped to a group. No user, invitation, answer,
//! query, session identifier or provider token is part of this table.
use super::{Result, Store, ensure, params};
use std::collections::BTreeMap;

// Explicit values are part of the on-disk format. Append future events.
#[repr(i64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionEvent {
    Native = 1,
    Ordinary = 2,
    Late = 3,
    Web = 4,
    Private = 5,
    Group = 6,
    Approved = 7,
    Declined = 8,
    Queued = 9,
    Passed = 10,
    Wrong = 11,
    Expired = 12,
    Error = 13,
    Interrupted = 14,
}

#[derive(Default)]
pub struct AdmissionStats(BTreeMap<i64, (i64, i64)>);

impl AdmissionStats {
    pub fn count(&self, kind: AdmissionEvent) -> i64 {
        self.0.get(&(kind as i64)).map_or(0, |x| x.0)
    }
    pub fn last(&self, kind: AdmissionEvent) -> Option<i64> {
        self.0.get(&(kind as i64)).map(|x| x.1)
    }
}

impl Store {
    pub fn record_admission(&self, chat: i64, now: i64, kind: AdmissionEvent) -> Result<()> {
        ensure!(
            chat < 0 && now >= 0,
            "Некорректная группа или время проверки"
        );
        self.0.prepare_cached("INSERT INTO admission_daily(chat,day,kind,total,latest) VALUES(?1,?2,?3,1,?4)
            ON CONFLICT(chat,day,kind) DO UPDATE SET total=admission_daily.total+1, latest=max(admission_daily.latest,excluded.latest)")?
            .execute(params![chat,now.div_euclid(86400),kind as i64,now])?;
        Ok(())
    }

    pub fn admission_stats(&self, chat: i64, now: i64, days: i64) -> Result<AdmissionStats> {
        ensure!(
            chat < 0 && matches!(days, 1 | 7 | 30),
            "Некорректный период статистики"
        );
        let day = now.div_euclid(86400);
        let mut q = self.0.prepare_cached(
            "SELECT kind,sum(total),max(latest) FROM admission_daily
            WHERE chat=?1 AND day BETWEEN ?2 AND ?3 GROUP BY kind",
        )?;
        let rows = q.query_map(params![chat, day - days + 1, day], |r| {
            Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
        })?;
        Ok(AdmissionStats(rows.collect::<rusqlite::Result<_>>()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AdmissionEvent::*;
    #[test]
    fn daily_totals_are_bounded_and_survive_a_group_upgrade() -> Result<()> {
        let db = Store::open(":memory:")?;
        let day = 86400;
        let now = 50 * day + 120;
        for t in [
            now - 30 * day,
            now - 29 * day,
            now - 7 * day,
            now - 6 * day,
            now,
            now - 1,
        ] {
            db.record_admission(-10, t, Native)?;
        }
        db.record_admission(-10, now, Declined)?;
        db.record_admission(-20, now - 1, Native)?;
        assert!(db.record_admission(20, now, Native).is_err());
        assert!(db.admission_stats(-10, now, 31).is_err());
        for (days, want) in [(1, 2), (7, 3), (30, 5)] {
            let report = db.admission_stats(-10, now, days)?;
            assert_eq!(report.count(Native), want);
            assert_eq!(report.last(Native), Some(now));
            assert_eq!(report.last(Private), None);
        }
        assert_eq!(db.admission_stats(-20, now, 1)?.count(Declined), 0);
        db.cleanup(now)?;
        assert_eq!(
            db.0.query_row(
                "SELECT min(day) FROM admission_daily WHERE chat=-10",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            21
        );
        db.upgrade_group(-10, -20)?;
        assert_eq!(db.admission_stats(-10, now, 30)?.count(Native), 0);
        let combined = db.admission_stats(-20, now, 30)?;
        assert_eq!(combined.count(Native), 6);
        assert_eq!(combined.count(Declined), 1);
        assert_eq!(combined.last(Native), Some(now));
        Ok(())
    }
}
