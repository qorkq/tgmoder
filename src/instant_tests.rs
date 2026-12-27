use super::*;
use tgmoderator::storage::ListEntry;

const G: i64 = -1001;
fn record(member: i64, expires: i64) -> ListEntry {
    ListEntry {
        member,
        expires,
        note: "Текст редактора".into(),
    }
}

impl Fixture {
    fn connected(&mut self, active: bool) -> Result<(String, String)> {
        self.bot_admin();
        self.track_target(20).borrow_mut()["status"] = json!("creator");
        let db = &self.app.store;
        let key = db.create_list(55, "Внешний список")?;
        let code = db.list_share_code(&key, 55, 600)?.unwrap();
        let rev = num(&db.editable_list(&key, 55, 92)?["revision"]);
        db.attach_list(G, 20, &key, Some(&code), rev, 92)?;
        let link = text(&db.linked_lists(G, 93)?[0]["link"]).to_string();
        if active {
            db.enable_instant(G, &link, 20, rev, 94)?;
        }
        Ok((key, link))
    }

    fn list_edit(&self, key: &str, entries: &[ListEntry], remove: bool, now: i64) -> Result<()> {
        let db = &self.app.store;
        let revision = num(&db.editable_list(key, 55, now)?["revision"]);
        db.edit_list_entries(key, 55, revision, entries, remove, now)?;
        Ok(())
    }

    fn latest(&self) -> Value {
        self.requests("editMessageText").pop().unwrap()
    }
    async fn private_press(&self, label: &str) -> Result<()> {
        let command = callback_for(&self.latest(), label);
        assert!(command.len() <= 64);
        self.click(20, 20, &command).await
    }
}

#[tokio::test]
async fn the_group_owner_can_confirm_a_snapshot_but_connecting_or_enabling_alone_never_bans()
-> Result<()> {
    let mut f = Fixture::new()?;
    let (key, link) = f.connected(false)?;
    f.app.store.observe(G, &json!({"id":42}), 90, "message")?;
    f.list_edit(&key, &[record(42, 660), record(45, 0)], false, 98)?;
    let open = format!("blg:{G}:instant.{link}");
    f.click(10, 10, &open).await?;
    let enable = callback_for(&f.latest(), "⚡ Включить");
    f.click(10, 10, &enable).await?;
    assert!(f.app.store.instant_status(G, &link)?.is_null());
    f.click(20, 20, &open).await?;
    f.private_press("⚡ Включить").await?;
    let ticket = callback_for(&f.latest(), "Подтвердить включение");
    f.click(10, 10, &ticket).await?;
    assert!(f.app.store.instant_status(G, &link)?.is_null());
    f.click(20, 20, &ticket).await?;
    assert_eq!(f.app.store.instant_status(G, &link)?["paused"], false);
    assert!(f.app.store.next_list_task(105)?.is_none());
    f.private_press("🔎 Проверить участников").await?;
    let preview = f.latest();
    let review = callback_for(&preview, "Проверить и заблокировать · 1");
    assert!(!preview.to_string().contains("Текст редактора"));
    f.app.store.set_role(G, 42, "free")?;
    f.click(20, 20, &review).await?;
    assert!(f.app.store.next_list_task(105)?.is_none());
    f.app.store.set_role(G, 42, "user")?;
    f.click(20, 20, &open).await?;
    f.private_press("🔎 Проверить участников").await?;
    f.private_press("Проверить и заблокировать · 1").await?;
    assert_eq!(f.app.store.instant_status(G, &link)?["pending"], 1);
    f.app.instant_step(101).await?;
    f.app.instant_step(102).await?;
    assert_eq!(
        f.requests("banChatMember"),
        [json!({"chat_id":G,"user_id":42,"until_date":660})]
    );
    let ticket = f.app.store.get("sanction:-1001:42", 102)?;
    assert_eq!(ticket["until"], 660);
    assert!(!ticket.to_string().contains("Текст редактора"));
    assert_eq!(f.app.store.instant_status(G, &link)?["banned"], 1);
    assert!(f.app.store.list_entries(&key, 20, 0, 103).is_err());
    Ok(())
}

#[tokio::test]
async fn roles_live_permissions_and_expiry_are_checked_even_after_the_list_editor_clicks_save()
-> Result<()> {
    for mode in [
        "staff",
        "admin",
        "free",
        "left",
        "bot",
        "owner",
        "lost",
        "near",
        "removed",
        "pause",
        "unlinked",
        "duplicate",
        "named",
        "success",
    ] {
        let mut f = Fixture::new()?;
        let (key, link) = f.connected(true)?;
        f.app.store.observe(G, &json!({"id":42}), 95, "message")?;
        f.list_edit(
            &key,
            &[record(42, if mode == "near" { 159 } else { 0 })],
            false,
            96,
        )?;
        assert_eq!(f.app.store.next_list_task(100)?.unwrap().member, 42);
        match mode {
            "staff" => f.app.store.set_role(G, 42, "helper")?,
            "free" => f.app.store.set_role(G, 42, "free")?,
            "named" => {
                f.app.store.save(G, &json!({"namedRoles":{"ed":{}}}), 97)?;
                f.app.store.set_named_grant(G, 42, "ed", Some(500))?;
            }
            "admin" => f.track_target(42).borrow_mut()["status"] = json!("administrator"),
            "owner" => f.track_target(20).borrow_mut()["status"] = json!("administrator"),
            "lost" => f.track_target(999).borrow_mut()["status"] = json!("member"),
            "left" => f.track_target(42).borrow_mut()["status"] = json!("left"),
            "bot" => f.track_target(42).borrow_mut()["user"]["is_bot"] = json!(true),
            "removed" => f.list_edit(&key, &[record(42, 0)], true, 98)?,
            "unlinked" => f.app.store.detach_list(G, &link)?,
            "pause" => {
                f.click(20, 20, &format!("blg:{G}:instant.{link}")).await?;
                f.private_press("⏸ Остановить и очистить очередь").await?;
            }
            "duplicate" => {
                f.app
                    .store
                    .put("sanction:-1001:42", &json!({"action":"ban","until":0}), 0)?
            }
            _ => {}
        }
        f.app.instant_step(100).await?;
        assert_eq!(
            f.requests("banChatMember").len(),
            usize::from(mode == "success"),
            "{mode}"
        );
        assert!(f.app.store.next_list_task(500)?.is_none(), "{mode}");
        if matches!(mode, "owner" | "lost" | "pause") {
            assert_eq!(f.app.store.instant_status(G, &link)?["paused"], true);
        }
        if mode == "success" {
            assert_eq!(f.requests("banChatMember")[0]["until_date"], 0);
        }
    }
    Ok(())
}

#[tokio::test]
async fn only_a_definite_rate_limit_retries_an_in_flight_list_ban() -> Result<()> {
    for mode in ["429", "ambiguous", "false"] {
        let mut f = Fixture::new()?;
        let (key, link) = f.connected(true)?;
        f.app.store.observe(G, &json!({"id":42}), 95, "message")?;
        f.list_edit(&key, &[record(42, 0)], false, 99)?;
        let first = Cell::new(true);
        let base = f.app.api.mock.take().unwrap();
        f.app.api.mock = Some(Box::new(move |method, body| {
            let v = base(method, body)?;
            if method == "banChatMember" && first.replace(false) {
                return match mode {
                    "429" => Api::decode(
                        method,
                        json!({"ok":false,"error_code":429,"parameters":{"retry_after":90}}),
                    ),
                    "false" => Ok(json!(false)),
                    _ => anyhow::bail!("соединение прервано"),
                };
            }
            Ok(v)
        }));
        f.app.instant_step(100).await?;
        f.app.instant_step(189).await?;
        assert_eq!(f.requests("banChatMember").len(), 1);
        assert!(f.app.store.get("sanction:-1001:42", 0)?.is_null());
        f.app.instant_step(190).await?;
        let status = f.app.store.instant_status(G, &link)?;
        assert_eq!(
            f.requests("banChatMember").len(),
            if mode == "429" { 2 } else { 1 }
        );
        assert_eq!(status["banned"], i64::from(mode == "429"));
        assert_eq!(status["failed"], i64::from(mode != "429"));
    }
    Ok(())
}

#[tokio::test]
async fn short_remaining_periods_and_basic_groups_never_produce_a_lifetime_ban() -> Result<()> {
    for (kind, lifetime, expected) in [
        ("supergroup", 55, "kick"),
        ("group", 7200, "basic_removal"),
        ("supergroup", 180, "ban"),
        ("supergroup", 0, "ban"),
        ("supergroup", -5, "expired"),
    ] {
        let mut f = Fixture::new()?;
        let (key, _) = f.connected(false)?;
        let now = chrono::Utc::now().timestamp();
        let end = if lifetime == 0 { 0 } else { now + lifetime };
        f.list_edit(&key, &[record(42, end)], false, now - 20)?;
        let db = &f.app.store;
        db.save(G, &json!({"checkJoin":false}), now - 20)?;
        // The update might have been received before the list entry expired.
        f.app
            .update(
                &json!({"message":{"chat":{"id":G,"type":kind},"message_id":88,
           "from":{"id":42},"new_chat_members":[{"id":42}],"date":now-8}}),
                now - 8,
            )
            .await?;
        let bans = f.requests("banChatMember");
        let kicks = f.requests("unbanChatMember");
        assert_eq!(
            kicks.len(),
            usize::from(expected == "kick"),
            "{kind} · {lifetime}"
        );
        assert_eq!(
            bans.len(),
            usize::from(matches!(expected, "ban" | "basic_removal")),
            "{kind} · {lifetime}"
        );
        if expected == "ban" {
            assert_eq!(bans[0]["until_date"], end);
            assert_eq!(db.get("sanction:-1001:42", now)?["until"], end);
        } else {
            assert!(db.get("sanction:-1001:42", now)?.is_null());
        }
        if expected == "basic_removal" {
            assert_eq!(bans[0], json!({"chat_id":G,"user_id":42}));
        }
        if expected == "kick" {
            assert_eq!(kicks[0]["only_if_banned"], false);
        }
    }
    Ok(())
}
