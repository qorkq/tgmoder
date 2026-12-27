//! Telegram administrator rights are independent of local bot roles. The
//! group owner chooses explicit privileges in a private, expiring dialogue.
use crate::{
    api::Api,
    app::{App, Context, num, text},
    moderation::{escape, mention},
};
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};

const STALE: &str = "Кнопка устарела. Снова отправьте /admin или /unadmin в группе.";
const RIGHTS: &[(&str, &str)] = &[
    ("can_delete_messages", "Удалять сообщения"),
    ("can_restrict_members", "Блокировать участников"),
    ("can_pin_messages", "Закреплять сообщения"),
    ("can_invite_users", "Приглашать участников"),
    ("can_change_info", "Менять профиль группы"),
    ("can_manage_video_chats", "Управлять видеочатами"),
    ("can_manage_topics", "Управлять темами"),
    ("can_manage_tags", "Менять метки участников"),
    ("can_send_welcome_messages", "Управлять приветствиями"),
    ("can_post_stories", "Публиковать истории"),
    ("can_edit_stories", "Изменять истории"),
    ("can_delete_stories", "Удалять истории"),
    ("can_promote_members", "Назначать других администраторов"),
    ("is_anonymous", "Оставаться анонимным"),
];

fn key(actor: i64, group: i64) -> String {
    format!("promote:{actor}:{group}")
}
fn nonce() -> String {
    format!("{:016x}", rand::random::<u64>())
}

async fn read(api: &Api, group: i64, user: i64) -> Result<Value> {
    let live = api
        .call("getChatMember", json!({"chat_id":group,"user_id":user}))
        .await?;
    ensure!(live["user"]["id"] == user, "{STALE}");
    Ok(live)
}

fn flags(member: &Value) -> Value {
    let mut result = json!({"can_manage_chat":member["can_manage_chat"]==true});
    for &(k, _) in RIGHTS {
        result[k] = json!(member[k] == true);
    }
    result
}

async fn live_state(
    api: &Api,
    bot: i64,
    group: i64,
    owner: i64,
    user: i64,
    remove: bool,
) -> Result<Value> {
    ensure!(
        group < 0 && user > 0 && owner > 0 && user != bot && user != owner,
        "Нельзя менять права этого участника."
    );
    let actor = read(api, group, owner).await?;
    ensure!(
        actor["status"] == "creator",
        "Настройка доступна только владельцу группы."
    );
    let me = read(api, group, bot).await?;
    ensure!(
        me["status"] == "administrator" && me["can_promote_members"] == true,
        "Дайте боту право назначать администраторов в Telegram."
    );
    let target = read(api, group, user).await?;
    ensure!(
        target["user"]["is_bot"] != true,
        "Нельзя менять права ботов этой командой."
    );
    let existing = target["status"] == "administrator";
    if existing {
        ensure!(
            target["can_be_edited"] == true,
            "Нельзя изменить права этого администратора через бота."
        );
    } else {
        ensure!(
            !remove && target["status"] == "member",
            "Участник должен состоять в группе без ограничений."
        );
    }
    let previous = if existing {
        flags(&target)
    } else {
        flags(&Value::Null)
    };
    let mut allowed = flags(&me);
    // Anonymity is a separate visibility choice, not a capability that the
    // bot must itself use to grant an administrator.
    allowed["is_anonymous"] = json!(true);
    Ok(json!({"previous":previous,"allowed":allowed,"existing":existing,"user":target["user"]}))
}

fn render(d: &Value) -> Value {
    let remove = d["remove"] == true;
    let review = d["review"] == true;
    let cfg = &d["choice"];
    let caption = match (remove, d["live"]["existing"] == true) {
        (true, _) => "Снять права администратора",
        (false, true) => "Изменить права администратора",
        _ => "Назначить администратором",
    };
    let mut body = format!(
        "👑 <b>{caption}</b>\n\n{}\nГруппа «{}» [<code>{}</code>]\n",
        mention(&d["live"]["user"]),
        escape(text(&d["title"])),
        d["group"]
    );
    let button = |title: &str, op: &str| json!({"text":title,"callback_data":format!("tgadm:{}:{}:{op}",d["group"],text(&d["nonce"]))});
    let mut rows = vec![];
    if remove {
        body.push_str("\nУчастник останется в группе. Все его права администратора Telegram будут сняты. Локальные роли бота не изменятся.");
    } else {
        body.push_str(
            "\nАдминистратор получит доступ к журналу действий и скрытому списку участников.",
        );
        if !review {
            body.push_str(
                " Выберите остальные права ниже. Доступны только те, которые может выдать бот.",
            );
        }
        for (i, &(field, label)) in RIGHTS.iter().enumerate() {
            if review {
                if cfg[field] == true {
                    body.push_str(&format!("\n• {label}"));
                }
            } else if d["live"]["allowed"][field] == true || cfg[field] == true {
                let mark = if cfg[field] == true { "✅" } else { "▫️" };
                rows.push(json!([button(
                    &format!("{mark} {label}"),
                    &format!("r{i}")
                )]));
            }
        }
        if cfg["can_promote_members"] == true {
            body.push_str("\n\n⚠️ Этот администратор сможет назначать других администраторов.");
        }
    }
    if review {
        if !remove {
            rows.push(json!([button("🔙 Изменить права", "back")]));
        }
        let mut yes = button(
            if remove {
                "Снять права"
            } else {
                "✅ Подтвердить"
            },
            "yes",
        );
        yes["style"] = json!(if remove { "danger" } else { "success" });
        rows.push(json!([button("Отмена", "cancel"), yes]));
    } else {
        rows.push(json!([
            button("Отмена", "cancel"),
            button("Далее →", "review")
        ]));
    }
    json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

impl Context<'_> {
    pub(crate) async fn admin_dialog(&self, user: i64, remove: bool) -> Result<()> {
        ensure!(
            self.chat["type"] == "supergroup",
            "Укажите супергруппу. В обычной группе назначение недоступно."
        );
        let live = live_state(
            self.api,
            num(&self.bot["id"]),
            self.group(),
            self.actor(),
            user,
            remove,
        )
        .await?;
        let mut choice = if remove {
            flags(&Value::Null)
        } else {
            live["previous"].clone()
        };
        choice["can_manage_chat"] = json!(!remove);
        let mut draft = json!({"nonce":nonce(),"actor":self.actor(),"group":self.group(),"title":self.chat["title"],
            "target":user,"remove":remove,"review":remove,"live":live,"choice":choice});
        let sent = self.api.send(self.actor(), render(&draft)).await?;
        ensure!(num(&sent["message_id"]) > 0, "{STALE}");
        draft["panel"] = sent["message_id"].clone();
        self.store
            .put(&key(self.actor(), self.group()), &draft, self.now + 180)?;
        self.send(
            "📩 Проверьте права в личных сообщениях. Без вашего подтверждения они не изменятся.",
            json!({}),
        )
        .await?;
        Ok(())
    }
}

impl App {
    pub(crate) async fn admin_callback(&self, q: &Value, now: i64) -> Result<String> {
        let actor = num(&q["from"]["id"]);
        let m = &q["message"];
        ensure!(
            m["chat"]["id"] == actor && m["chat"]["type"] == "private" && num(&m["message_id"]) > 0,
            "{STALE}"
        );
        let mut pieces = text(&q["data"])
            .strip_prefix("tgadm:")
            .context(STALE)?
            .split(':');
        let group = pieces
            .next()
            .and_then(|n| n.parse::<i64>().ok())
            .context(STALE)?;
        let token = pieces.next().context(STALE)?;
        let op = pieces.next().context(STALE)?;
        let k = key(actor, group);
        let draft = self.store.get(&k, now)?;
        ensure!(
            pieces.next().is_none()
                && draft["actor"] == actor
                && draft["group"] == group
                && draft["nonce"] == token
                && draft["panel"] == m["message_id"],
            "{STALE}"
        );
        if op == "cancel" {
            ensure!(self.store.consume_preview(&k, &draft, now)?, "{STALE}");
            self.edit(m,json!({"text":"Отменено. Права не изменены.","reply_markup":{"inline_keyboard":[]}})).await?;
            return Ok(String::new());
        }
        let target = num(&draft["target"]);
        let remove = draft["remove"] == true;
        let live = live_state(
            &self.api,
            num(&self.bot["id"]),
            group,
            actor,
            target,
            remove,
        )
        .await?;
        ensure!(
            live["previous"] == draft["live"]["previous"]
                && live["existing"] == draft["live"]["existing"]
                && live["allowed"] == draft["live"]["allowed"],
            "Кнопка устарела. Права в группе уже изменились."
        );
        let mut next = draft.clone();
        let review = draft["review"] == true;
        match op {
            "review" if !review && !remove => {
                ensure!(
                    next["choice"] != live["previous"],
                    "Укажите новые права. Сейчас они совпадают с действующими."
                );
                next["review"] = json!(true);
            }
            "back" if review && !remove => next["review"] = json!(false),
            "yes" if review => {
                let mut payload = draft["choice"].clone();
                if remove {
                    ensure!(payload == flags(&Value::Null), "{STALE}");
                } else {
                    for &(name, _) in RIGHTS {
                        ensure!(
                            payload[name] != true || live["allowed"][name] == true,
                            "Нельзя выдать право, которого нет у бота. Снимите его в списке."
                        );
                    }
                }
                payload["chat_id"] = json!(group);
                payload["user_id"] = json!(target);
                // Even on an ambiguous response, a second click must never
                // submit another change. Ask Telegram for the current state.
                ensure!(self.store.consume_preview(&k, &draft, now)?, "{STALE}");
                let result = self.api.call("promoteChatMember", payload).await;
                let confirmed = match result {
                    Ok(Value::Bool(true)) => true,
                    _ => read(&self.api, group, target).await.is_ok_and(|after| {
                        if remove {
                            after["status"] == "member"
                        } else {
                            after["status"] == "administrator" && flags(&after) == draft["choice"]
                        }
                    }),
                };
                if !confirmed {
                    self.edit(m,json!({"text":"Telegram не подтвердил изменение. Проверьте права участника в группе перед новой попыткой.","reply_markup":{"inline_keyboard":[]}})).await?;
                    return Ok(String::new());
                }
                if remove {
                    self.store.forget_group(group, Some(target))?;
                } else {
                    self.store.remember_group(group, target)?;
                }
                let status = if remove {
                    "Права администратора сняты"
                } else {
                    "Права администратора обновлены"
                };
                let chat = json!({"id":group,"title":draft["title"]});
                let cfg = self.config(group)?;
                self.context(&chat, &q["from"], m, &cfg, "owner", now)
                    .event(
                        crate::audit::Event::Permissions,
                        &format!("{status} · участник {target} · владелец {actor}"),
                    )
                    .await;
                self.edit(m,json!({"text":format!("✅ {status}.\n{}\nГруппа «{}»",mention(&live["user"]),escape(text(&draft["title"]))),
                    "parse_mode":"HTML","reply_markup":{"inline_keyboard":[]}})).await?;
                return Ok(String::new());
            }
            value if value.starts_with('r') && !review && !remove => {
                let n = value[1..].parse::<usize>().ok().context(STALE)?;
                let &(field, _) = RIGHTS.get(n).context(STALE)?;
                ensure!(
                    live["allowed"][field] == true || draft["choice"][field] == true,
                    "{STALE}"
                );
                next["choice"][field] = json!(draft["choice"][field] != true);
            }
            _ => bail!("{STALE}"),
        }
        next["live"] = live;
        next["nonce"] = json!(nonce());
        self.edit(m, render(&next)).await?;
        ensure!(
            self.store.replace_state(&k, &draft, &next, now + 180)?,
            "{STALE}"
        );
        Ok(String::new())
    }
}
