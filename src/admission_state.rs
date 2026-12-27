//! Keep the challenge in SQLite while a Telegram request is in flight.
//! A newer join, a new prompt or cancellation wins over a late API response.
use super::{Result, Store, Value, params};

impl Store {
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
