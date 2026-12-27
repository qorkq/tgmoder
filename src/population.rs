//! Daily snapshots from Telegram. Missing observations remain missing.
use super::{Result, Store, ensure, params};

impl Store {
    pub fn record_population(&self, group: i64, at: i64, members: i64) -> Result<()> {
        ensure!(
            group < 0 && at > 0 && members > 0,
            "Некорректная численность группы."
        );
        self.0.execute(
            "INSERT INTO population(chat,day,at,members) VALUES (?1,?2,?3,?4)
            ON CONFLICT(chat,day) DO UPDATE SET at=excluded.at,members=excluded.members
            WHERE excluded.at>=population.at",
            params![group, at.div_euclid(86400), at, members],
        )?;
        Ok(())
    }

    pub fn population(&self, group: i64, now: i64) -> Result<Vec<(i64, i64)>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT day,members FROM population
            WHERE chat=?1 AND day BETWEEN ?2-29 AND ?2 AND at<=?3 ORDER BY day",
        )?;
        Ok(stmt
            .query_map(params![group, now.div_euclid(86400), now], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn population_samples_only_replace_earlier_observations_in_the_same_group_and_day() -> Result<()>
    {
        let store = Store::open(":memory:")?;
        for (chat, at, n) in [
            (-1, 500, 40),
            (-1, 600, 45),
            (-1, 510, 42),
            (-2, 600, 77),
            (-1, 86400, 60),
            (-1, 259200, 30),
        ] {
            store.record_population(chat, at, n)?;
        }
        assert_eq!(store.population(-1, 259201)?, [(0, 45), (1, 60), (3, 30)]);
        assert_eq!(store.population(-2, 259201)?, [(0, 77)]);
        assert_eq!(store.population(-1, 86401)?, [(0, 45), (1, 60)]);
        store.cleanup(30 * 86400)?;
        assert_eq!(store.population(-1, 30 * 86400)?, [(1, 60), (3, 30)]);
        Ok(())
    }
}
