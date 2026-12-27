//! Telegram may report a basic group upgrade in the old chat, the new chat,
//! or both. The move is atomic and never reuses a message ID across chats.
use super::{OptionalExtension, Result, Store, Transaction, Value, ensure, json, params};

fn patch_references(cfg: &mut Value, old: i64, new: i64) -> bool {
    let mut changed = false;
    for key in ["staffChat", "requiredChannel"] {
        if cfg[key] == old {
            cfg[key] = json!(new);
            changed = true;
        }
    }
    if let Some(ids) = cfg.get_mut("requiredChats").and_then(Value::as_array_mut) {
        for id in ids {
            if *id == old {
                *id = json!(new);
                changed = true;
            }
        }
    }
    if let Some(labels) = cfg
        .get_mut("subscriptionTitles")
        .and_then(Value::as_object_mut)
        && let Some(title) = labels.remove(&old.to_string())
    {
        labels.entry(new.to_string()).or_insert(title);
        changed = true;
    }
    changed
}

fn settings(tx: &Transaction<'_>, store: &Store, old: i64, new: i64) -> Result<()> {
    let mut merged = store.config(old)?;
    // Basic groups cannot have forum topics. Never target a coincidentally
    // equal thread ID with content from the old chat.
    if let Some(fields) = merged.as_object_mut() {
        fields.retain(|name, _| {
            !matches!(
                name.as_str(),
                "captchaTopic" | "defaultTopic" | "topicIds" | "welcomeTopic"
            ) && !name.starts_with("repeatTopic")
        });
        if let Some(current) = store.config(new)?.as_object() {
            fields.extend(current.clone());
        }
    }
    patch_references(&mut merged, old, new);
    if merged.as_object().is_some_and(|fields| !fields.is_empty()) {
        Store::write_settings(tx, new, &merged)?;
    }
    tx.execute("DELETE FROM settings WHERE chat=?1", [old])?;
    // Only inspect configurations that actually mention the retired ID. A
    // number inside a rule, phrase or response is never replaced as text.
    let mut q =
        tx.prepare("SELECT chat,config FROM settings WHERE chat!=?1 AND instr(config,?2)>0")?;
    let others = q
        .query_map(params![new, old.to_string()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (chat, raw) in others {
        let mut cfg: Value = serde_json::from_str(&raw)?;
        if patch_references(&mut cfg, old, new) {
            tx.execute(
                "UPDATE settings SET config=?2 WHERE chat=?1",
                params![chat, cfg.to_string()],
            )?;
        }
    }
    Ok(())
}

fn people(tx: &Transaction<'_>, old: i64, new: i64) -> Result<()> {
    // A grant already made in the new chat, or a more recent departure, takes
    // precedence over any older local roles or expiry records.
    for (table, cols) in [
        ("additional_roles", "member,role"),
        ("role_expiry", "member,role,expires"),
        ("named_grants", "member,role,expires"),
    ] {
        tx.execute(
            &format!(
                "INSERT OR IGNORE INTO {table}(chat,{cols})
            SELECT ?2,{cols} FROM {table} AS src WHERE chat=?1 AND NOT EXISTS
            (SELECT 1 FROM members m WHERE m.chat=?2 AND m.id=src.member
            AND (m.role!='user' OR m.membership=-1))"
            ),
            [old, new],
        )?;
        tx.execute(&format!("DELETE FROM {table} WHERE chat=?1"), [old])?;
    }
    tx.execute("INSERT INTO members(chat,id,username,name,role,is_bot,active,warns,messages,invited,last_sent,joined,changed,membership)
        SELECT ?2,id,username,name,role,is_bot,active,warns,messages,invited,last_sent,joined,changed,membership
        FROM members WHERE chat=?1 ON CONFLICT(chat,id) DO UPDATE SET
          username=CASE WHEN members.changed=0 THEN excluded.username ELSE members.username END,
          name=CASE WHEN members.name='' THEN excluded.name ELSE members.name END,
          is_bot=CASE WHEN members.changed=0 THEN excluded.is_bot ELSE members.is_bot END,
          role=CASE WHEN members.membership=-1 OR members.role!='user' THEN members.role ELSE excluded.role END,
          active=CASE WHEN members.changed=0 THEN excluded.active ELSE members.active END,
          warns=members.warns+excluded.warns,
          messages=members.messages+excluded.messages, invited=members.invited+excluded.invited,
          last_sent=max(members.last_sent,excluded.last_sent),
          joined=CASE WHEN members.joined=0 THEN excluded.joined WHEN excluded.joined=0 THEN members.joined ELSE min(members.joined,excluded.joined) END,
          changed=max(members.changed,excluded.changed),
          membership=CASE WHEN members.membership=0 AND members.changed=0 THEN excluded.membership ELSE members.membership END",
          [old,new])?;
    tx.execute("UPDATE warnings SET chat=?2 WHERE chat=?1", [old, new])?;
    tx.execute("DELETE FROM members WHERE chat=?1", [old])?;
    tx.execute("INSERT OR IGNORE INTO management_chats(actor,chat) SELECT actor,?2 FROM management_chats
       WHERE chat=?1 AND NOT EXISTS(SELECT 1 FROM members WHERE chat=?2 AND id=actor AND membership=-1)",[old,new])?;
    tx.execute("DELETE FROM management_chats WHERE chat=?1", [old])?;
    tx.execute(
        "INSERT OR IGNORE INTO deny_groups(chat,list_id,actor,link)
        SELECT ?2,list_id,actor,link FROM deny_groups AS old WHERE chat=?1
        AND NOT EXISTS(SELECT 1 FROM deny_groups WHERE chat=?2 AND list_id=old.list_id)
        ORDER BY list_id LIMIT max(0,10-(SELECT count(*) FROM deny_groups WHERE chat=?2))",
        [old, new],
    )?;
    tx.execute("DELETE FROM deny_groups WHERE chat=?1", [old])?;
    Ok(())
}

fn stats(tx: &Transaction<'_>, old: i64, new: i64) -> Result<()> {
    for sql in [
        "INSERT INTO admission_daily(chat,day,kind,total,latest)
            SELECT ?2,day,kind,total,latest FROM admission_daily WHERE chat=?1
            ON CONFLICT(chat,day,kind) DO UPDATE SET total=admission_daily.total+excluded.total,latest=max(admission_daily.latest,excluded.latest)",
        "INSERT INTO member_days(chat,day,member,messages)
            SELECT ?2,day,member,messages FROM member_days WHERE chat=?1
            ON CONFLICT(chat,day,member) DO UPDATE SET messages=member_days.messages+excluded.messages",
        "INSERT INTO activity(chat,day,joins,leaves)
            SELECT ?2,day,joins,leaves FROM activity WHERE chat=?1
            ON CONFLICT(chat,day) DO UPDATE SET joins=activity.joins+excluded.joins, leaves=activity.leaves+excluded.leaves",
        "INSERT INTO population(chat,day,at,members)
            SELECT ?2,day,at,members FROM population WHERE chat=?1
            ON CONFLICT(chat,day) DO UPDATE SET at=excluded.at,members=excluded.members WHERE excluded.at>population.at",
        "UPDATE arrivals SET chat=?2 WHERE chat=?1",
    ] { tx.execute(sql,[old,new])?; }
    for table in [
        "activity",
        "admission_daily",
        "member_days",
        "population",
        "messages",
        "deletion_queue",
    ] {
        tx.execute(&format!("DELETE FROM {table} WHERE chat=?1"), [old])?;
    }
    Ok(())
}

fn state(tx: &Transaction<'_>, old: i64, new: i64) -> Result<()> {
    let mut q = tx.prepare("SELECT key,value,expires FROM state WHERE key GLOB ?1")?;
    for family in [
        "free",
        "welcomed",
        "invite-gate",
        "sanction",
        "react",
        "repeat",
        "population",
        "night",
        "post-delay",
        "channel-role",
        "sender-seen",
    ] {
        let suffix = if matches!(family, "population" | "night" | "post-delay") {
            ""
        } else {
            ":*"
        };
        let pattern = format!("{family}:{old}{suffix}");
        let records = q
            .query_map([&pattern], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (key, raw, expires) in records {
            let dest = key.replacen(&format!("{family}:{old}"), &format!("{family}:{new}"), 1);
            let mut item: Value = serde_json::from_str(&raw)?;
            if family == "repeat" {
                item["chat"] = json!(new);
                item["last"] = Value::Null;
            } else if matches!(family, "sanction" | "react" | "population" | "night") {
                item["group"] = json!(new);
            } else if family == "free" {
                let member = key.rsplit(':').next().unwrap_or_default().parse::<i64>()?;
                if !tx.query_row("SELECT EXISTS(SELECT 1 FROM members WHERE chat=?1 AND id=?2 AND role='free'
                    UNION ALL SELECT 1 FROM additional_roles WHERE chat=?1 AND member=?2 AND role='free')",[new,member],|r|r.get::<_,bool>(0))? { continue; }
            }
            tx.execute(
                "INSERT OR IGNORE INTO state(key,value,expires) VALUES(?1,?2,?3)",
                params![dest, item.to_string(), expires],
            )?;
        }
        tx.execute("DELETE FROM state WHERE key GLOB ?1", [pattern])?;
    }
    for family in [
        "captcha",
        "membership",
        "recentJoin",
        "joinmsg",
        "quick-posts",
        "mass-mute",
        "bot-added",
        "quick-left",
        "join-log",
        "verified",
        "guard-greeted",
        "guard-seen",
        "request-date",
        "request-greeted",
        "subscription-ok",
        "post",
        "scan",
        "clean",
        "edit",
        "range",
        "invite-input",
    ] {
        tx.execute(
            "DELETE FROM state WHERE key GLOB ?1",
            [format!("{family}:{old}:*")],
        )?;
    }
    tx.execute(
        "DELETE FROM state WHERE (key GLOB 'users-job:*' OR key GLOB 'multi-run:*')
        AND json_extract(value,'$.group')=?1",
        [old],
    )?;
    Ok(())
}

impl Store {
    pub fn upgraded_to(&self, chat: i64) -> Result<Option<i64>> {
        Ok(self
            .0
            .prepare_cached("SELECT new_chat FROM group_upgrades WHERE old_chat=?1")?
            .query_row([chat], |r| r.get(0))
            .optional()?)
    }

    pub fn upgrade_group(&self, old: i64, new: i64) -> Result<bool> {
        ensure!(
            old != new && [old, new].into_iter().all(|n| n < 0 && n > -(1i64 << 52)),
            "Неверные ID при переходе в супергруппу."
        );
        let tx = self.write()?;
        if let Some(prior) = self.upgraded_to(old)? {
            ensure!(prior == new, "Конфликт ID при переходе в супергруппу.");
            return Ok(false);
        }
        ensure!(
            self.upgraded_to(new)?.is_none()
                && !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM group_upgrades WHERE new_chat IN (?1,?2))",
                    [old, new],
                    |r| r.get::<_, bool>(0)
                )?,
            "Конфликт ID при переходе в супергруппу."
        );
        tx.execute(
            "INSERT INTO group_upgrades(old_chat,new_chat) VALUES (?1,?2)",
            [old, new],
        )?;
        people(&tx, old, new)?;
        stats(&tx, old, new)?;
        settings(&tx, self, old, new)?;
        state(&tx, old, new)?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::ListEntry;

    #[test]
    fn upgrade_combines_counts_and_live_roles_without_reusing_old_message_ids() -> Result<()> {
        let db = Store::open(":memory:")?;
        let (old, new) = (-56, -1000000000056i64);
        db.save(
            old,
            &json!({"rules":"старые","lang":"ru","words":"ban","namedRoles":{"r1":{"name":"Моя"}},
            "defaultTopic":44,"topicIds":[55],"repeatTopic1":58,"captchaTopic":62}),
            10,
        )?;
        db.save(new, &json!({"rules":"новые","defaultTopic":99}), 20)?;
        db.save(-5,&json!({"staffChat":old,"requiredChats":[old,-58],"requiredChannel":-59,"subscriptionTitles":{"-56":"Группа"},"welcome":"Мой номер -56"}),15)?;
        let person = json!({"id":33,"first_name":"Первый"});
        db.observe(old, &person, 12, "join")?;
        db.observe(old, &person, 13, "message")?;
        db.observe(new, &json!({"id":33,"first_name":"Второй"}), 21, "message")?;
        db.edit_roles(
            old,
            33,
            &["helper".into(), "free".into()],
            Some(("helper", 300)),
        )?;
        db.set_named_grant(old, 33, "r1", Some(350))?;
        db.set_role(old, 34, "cofounder")?;
        db.set_role(old, 35, "cofounder")?;
        db.observe(new, &json!({"id":35}), 20, "leave")?;
        let (seq, _) = db.add_warning(old, 33, 12, 14, 1000, "первая")?;
        db.add_warning(new, 33, 11, 20, 0, "вторая")?;
        db.record_population(old, 10, 40)?;
        db.record_population(new, 21, 41)?;
        db.track_deletion(old, 7, 10, 44, 0)?;
        db.track_deletion(new, 8, 11, 0, 0)?;
        db.put(
            "sanction:-56:33",
            &json!({"group":old,"id":33,"stamp":"x","action":"mute"}),
            80,
        )?;
        db.put(
            "repeat:-56:1",
            &json!({"chat":old,"last":[7],"count":3,"next":200}),
            200,
        )?;
        db.put("night:-56", &json!({"group":old,"start":true}), 300)?;
        db.put("population:-56", &json!({"group":old,"until":3000}), 250)?;
        db.put(
            "captcha:-56:35",
            &json!({"chat":{"id":old},"target":old,"message_id":88}),
            200,
        )?;
        db.put("captcha:-561:35", &json!(1), 200)?;
        let list = db.create_list(33, "Чёрный список")?;
        db.edit_list_entries(
            &list,
            33,
            1,
            &[ListEntry {
                member: 70,
                expires: 0,
                note: "".into(),
            }],
            false,
            22,
        )?;
        db.attach_list(old, 33, &list, None, 2, 23)?;
        assert!(db.upgrade_group(old, new)?);
        assert!(!db.upgrade_group(old, new)?);
        assert_eq!(db.upgraded_to(old)?, Some(new));
        assert!(db.upgrade_group(old, -77).is_err());
        assert!(db.upgrade_group(new, old).is_err());
        assert!(db.save(old, &json!({}), 24).is_err());
        assert!(db.list(old)?.is_empty());
        assert_eq!(db.config(old)?, json!({}));
        let cfg = db.config(new)?;
        assert_eq!(cfg["rules"], "новые");
        assert_eq!(cfg["lang"], "ru");
        assert_eq!(cfg["words"], "ban");
        assert_eq!(cfg["defaultTopic"], 99);
        assert!(
            cfg["topicIds"].is_null()
                && cfg["captchaTopic"].is_null()
                && cfg["repeatTopic1"].is_null()
        );
        let refs = db.config(-5)?;
        assert_eq!(refs["staffChat"], new);
        assert_eq!(refs["requiredChats"], json!([new, -58]));
        assert_eq!(refs["subscriptionTitles"][new.to_string()], "Группа");
        assert_eq!(refs["welcome"], "Мой номер -56");
        assert_eq!(db.member(new, 33)?["name"], "Второй");
        assert_eq!(db.member(new, 33)?["count"], 2);
        assert_eq!(db.member(new, 33)?["warns"], 2);
        assert_eq!(db.warning_list(new, 33)?.len(), 2);
        assert!(db.cancel_warning(new, 33, seq)?);
        assert_eq!(db.member(new, 33)?["warns"], 1);
        assert_eq!(db.management_groups(34, 8, 0)?, vec![new]);
        assert!(db.management_groups(35, 8, 0)?.is_empty());
        assert_eq!(db.member(new, 35)?["role"], "user");
        assert_eq!(db.roles(new, 33)?, ["free", "helper"]);
        assert_eq!(db.role_deadlines(new, 33)?, json!({"helper":300}));
        assert_eq!(db.named_grants(new, 33, 100)?, json!({"r1":350}));
        assert!(db.get(&format!("free:{new}:33"), 24)?.is_object());
        assert_eq!(db.population(new, 50)?, [(0, 41)]);
        assert_eq!(db.recent_joins(new, 25)?, 1);
        assert_eq!(db.trend(new, 25)?[0]["joins"], 1);
        assert!(db.on_shared_list(new, 70, 25)?);
        assert!(!db.on_shared_list(old, 70, 25)?);
        assert_eq!(db.get(&format!("sanction:{new}:33"), 25)?["group"], new);
        assert_eq!(db.get(&format!("population:{new}"), 25)?["group"], new);
        assert_eq!(db.get(&format!("night:{new}"), 25)?["group"], new);
        let repeat = db.get(&format!("repeat:{new}:1"), 25)?;
        assert_eq!(repeat["chat"], new);
        assert!(repeat["last"].is_null());
        assert_eq!(repeat["count"], 3);
        assert!(db.get("captcha:-56:35", 25)?.is_null());
        assert_eq!(db.get("captcha:-561:35", 25)?, 1);
        assert!(db.due_deletions(60)?.is_empty());
        assert_eq!(db.deletion_preview(new, 60, None)?["count"], 1);
        Ok(())
    }

    #[test]
    fn a_failed_move_is_atomic_and_can_be_retried() -> Result<()> {
        let db = Store::open(":memory:")?;
        db.observe(-22, &json!({"id":1}), 10, "message")?;
        db.save(-22, &json!({"rules":"сохранить"}), 10)?;
        db.0.execute_batch("CREATE TRIGGER stop_upgrade BEFORE DELETE ON settings BEGIN SELECT RAISE(ABORT,'test'); END;")?;
        assert!(db.upgrade_group(-22, -200).is_err());
        assert!(db.upgraded_to(-22)?.is_none());
        assert_eq!(db.member(-22, 1)?["count"], 1);
        assert!(db.member(-200, 1)?.is_null());
        assert_eq!(db.config(-22)?["rules"], "сохранить");
        db.0.execute_batch("DROP TRIGGER stop_upgrade;")?;
        assert!(db.upgrade_group(-22, -200)?);
        assert_eq!(db.member(-200, 1)?["count"], 1);
        assert_eq!(db.config(-200)?["rules"], "сохранить");
        Ok(())
    }
}
