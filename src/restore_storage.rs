//! A restore and its rollback ticket must either both commit or both vanish.
use super::{Result, Store, Value, ensure, json, params};

impl Store {
    pub fn commit_restore(&self, key: &str, ticket: &Value, now: i64) -> Result<bool> {
        let group = ticket["group"].as_i64().unwrap_or_default();
        let before = &ticket["before"];
        let after = &ticket["after"];
        ensure!(
            key.starts_with("restore:") && group < 0 && before.is_object() && after.is_object(),
            "Некорректная копия настроек."
        );
        let tx = self.write()?;
        if self.config(group)? != *before || !self.consume_preview(key, ticket, now)? {
            return Ok(false);
        }
        let undo = ticket["undo"] == true;
        if !undo {
            let code = ticket["code"].as_str().unwrap_or_default();
            let backup = self.get(&format!("backup:{code}"), now)?;
            if backup["user"] != ticket["user"]
                || backup["source"] != ticket["source"]
                || backup["revision"] != ticket["revision"]
                || !backup["config"].is_object()
            {
                return Ok(false);
            }
            let mut rollback = ticket.clone();
            rollback["before"] = after.clone();
            rollback["after"] = before.clone();
            rollback["undo"] = json!(true);
            self.put(key, &rollback, now + 600)?;
        }
        Self::write_settings(&tx, group, after)?;
        // A schedule with the same numeric interval may hold a message count
        // from the previous group policy. Start the new schedule afresh.
        if ticket["reschedule"] != false {
            tx.execute(
                "DELETE FROM state WHERE key GLOB ?1",
                params![format!("repeat:{group}:*")],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_restore_never_consumes_the_ticket_or_changes_the_destination() -> Result<()> {
        let store = Store::open(":memory:")?;
        let key = "restore:r";
        let ticket = json!({"user":4,"source":-2,"group":-1,"code":"code","before":{},"after":{"rules":"A"}});
        store.put(key, &ticket, 300)?;
        assert!(!store.commit_restore(key, &ticket, 100)?);
        assert_eq!(store.get(key, 100)?, ticket);
        store.put(
            "backup:code",
            &json!({"config":{},"user":4,"source":-2}),
            300,
        )?;
        store.put("repeat:-1:1", &json!(1), 110)?;
        store.put("repeat:-11:1", &json!(1), 110)?;
        assert!(store.commit_restore(key, &ticket, 101)?);
        assert!(store.get("repeat:-1:1", 0)?.is_null());
        assert_eq!(store.get("repeat:-11:1", 0)?, 1);
        assert!(!store.commit_restore(key, &ticket, 102)?);
        let rollback = store.get(key, 103)?;
        assert_eq!(rollback["undo"], true);
        store.save(-1, &json!({"rules":"new"}), 104)?;
        assert!(!store.commit_restore(key, &rollback, 105)?);
        assert_eq!(store.config(-1)?["rules"], "new");
        assert!(store.get(key, 701)?.is_null());
        Ok(())
    }
}
