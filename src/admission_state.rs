//! Keep the challenge in SQLite while a Telegram request is in flight.
//! A newer join, a new prompt or cancellation wins over a late API response.
use super::{Result, Store, Value, params};
use rusqlite::OptionalExtension;

impl Store {
    // A service message may precede the chat_member update carrying
    // invite-link and approval details. Record the provisional credit in the
    // same short-lived membership marker as the join, never in the log.
    pub fn provisional_invitation(
        &self,
        chat: i64,
        user: i64,
        date: i64,
        inviter: Option<i64>,
    ) -> Result<()> {
        let tx = self.write()?;
        let changed = tx.execute(
            "UPDATE state SET value=json_set(value,'$.credit',?2)
              WHERE key=?1 AND json_extract(value,'$.kind')='join'
                AND json_extract(value,'$.date')=?3 AND json_type(value,'$.credit') IS NULL",
            params![
                format!("membership:{chat}:{user}"),
                inviter.unwrap_or(0),
                date
            ],
        )?;
        if changed == 1
            && let Some(id) = inviter
        {
            Self::invite_in(&tx, chat, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn confirm_invitation(
        &self,
        chat: i64,
        user: i64,
        date: i64,
        inviter: Option<i64>,
        now: i64,
    ) -> Result<()> {
        let tx = self.write()?;
        let key = format!("membership:{chat}:{user}");
        let prior: Option<i64> = tx
            .query_row(
                "SELECT json_extract(value,'$.credit') FROM state
             WHERE key=?1 AND expires>?2 AND json_extract(value,'$.kind')='join'
             AND json_type(value,'$.credit')='integer' AND abs(json_extract(value,'$.date')-?3)<=2",
                params![key, now, date],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = prior {
            tx.execute(
                "UPDATE state SET value=json_remove(value,'$.credit') WHERE key=?1",
                [key],
            )?;
            if id != inviter.unwrap_or(0) {
                if id > 0 {
                    tx.execute(
                        "UPDATE members SET invited=max(0,invited-1) WHERE chat=?1 AND id=?2",
                        [chat, id],
                    )?;
                }
                if let Some(person) = inviter {
                    Self::invite_in(&tx, chat, person)?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_state(
        &self,
        key: &str,
        before: &Value,
        after: &Value,
        expires: i64,
    ) -> Result<bool> {
        Ok(self.0.execute(
            "UPDATE state SET value=?3,expires=?4 WHERE key=?1 AND value=?2",
            params![key, before.to_string(), after.to_string(), expires],
        )? == 1)
    }

    pub fn remove_state(&self, key: &str, before: &Value) -> Result<bool> {
        Ok(self.0.execute(
            "DELETE FROM state WHERE key=?1 AND value=?2",
            params![key, before.to_string()],
        )? == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn old_retries_and_expiry_cannot_replace_a_new_request() -> Result<()> {
        let db = Store::open(":memory:")?;
        let key = "captcha:-1001:45";
        let earlier = json!({"nonce":"first","expires":120});
        let reserved = json!({"nonce":"first","answering":true,"expires":120});
        let later = json!({"nonce":"second","expires":250});
        db.put(key, &earlier, 120)?;
        assert!(db.replace_state(key, &earlier, &reserved, 200)?);
        assert!(!db.replace_state(key, &earlier, &reserved, 200)?);
        db.put(key, &later, 250)?;
        assert!(!db.replace_state(key, &reserved, &earlier, 120)?);
        assert!(!db.remove_state(key, &reserved)?);
        assert!(!db.remove_state(key, &earlier)?);
        assert_eq!(db.get(key, 220)?, later);
        assert!(db.remove_state(key, &later)?);
        assert!(!db.replace_state(key, &reserved, &earlier, 120)?);
        assert!(db.get(key, 0)?.is_null());
        Ok(())
    }
}
