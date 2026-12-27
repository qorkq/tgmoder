//! Per-member exemptions. The group policy is never rewritten by this editor.
use super::{Card, STALE};
use crate::{
    app::{Context, num, present},
    moderation::{mention, timestamp},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tgmoderator::storage::Store;

const OPTIONS: &[(&str, &str)] = &[
    ("flood", "🌊 Флуд и повторы"),
    ("spam", "🔗 Спам и ссылки"),
    ("media", "📷 Медиа и 18+"),
    ("checks", "📋 Слова и проверки"),
    ("night", "🌙 Ночной режим"),
];

fn key(chat: i64, id: i64) -> String {
    format!("free:{chat}:{id}")
}
fn exempt(state: &Value, name: &str) -> bool {
    // Pre-existing free roles were exempt from all filters.
    state[name] != false
}

pub(crate) fn skips_checks(store: &Store, chat: i64, id: i64) -> Result<bool> {
    Ok(exempt(&store.get(&key(chat, id), 0)?, "checks"))
}

impl Context<'_> {
    pub(crate) fn filter_policy(&self) -> Result<Value> {
        let state = self.store.get(&key(self.group(), self.actor()), 0)?;
        if OPTIONS.iter().all(|(name, _)| exempt(&state, name)) {
            return Ok(Value::Null);
        }
        let mut policy = self.config.clone();
        let groups: &[(&str, &[&str])] = &[
            ("flood", &["flood", "repeated"]),
            (
                "spam",
                &[
                    "links", "telegram", "mentions", "block", "forward", "quote", "channel",
                ],
            ),
            ("media", &["media", "porn"]),
            (
                "checks",
                &[
                    "checks",
                    "surname",
                    "avatar",
                    "subscription",
                    "checkInvite",
                    "nameFilter",
                    "spamName",
                    "length",
                    "words",
                    "words2",
                    "alphabet",
                ],
            ),
            ("night", &["night"]),
        ];
        for (name, rules) in groups {
            if exempt(&state, name) {
                for rule in *rules {
                    policy[rule] = json!("off");
                }
            }
        }
        if exempt(&state, "media") {
            policy["mediaRules"] = Value::Null;
            policy["blockedMedia"] = Value::Null;
        }
        if exempt(&state, "spam") {
            policy["channelDelete"] = json!(false);
            policy["linksDelete"] = json!(false);
            policy["telegramDelete"] = json!(false);
            policy["forwardRules"] = Value::Null;
            policy["quoteRules"] = Value::Null;
        }
        if exempt(&state, "checks") {
            for rule in [
                "deleteEdited",
                "deleteLateEdits",
                "discussionOnly",
                "lengthDelete",
                "wordsDelete",
                "words2Delete",
            ] {
                policy[rule] = json!(false);
            }
            policy["alphabetRules"] = Value::Null;
            policy["nameRules"] = Value::Null;
            policy["topicIds"] = json!([]);
        }
        Ok(policy)
    }

    pub(crate) async fn free_card(&self, user: &Value, dest: i64, edit: bool) -> Result<()> {
        let id = num(&user["id"]);
        let selected = self.store.get(&key(self.group(), id), 0)?;
        let mut body = format!(
            "🔓 <b>Свободный</b>\n\n👤 {}\n\nОтметьте проверки, от которых освобождён участник. Остальные правила группы продолжают действовать.\n\n✅ — пропускать проверку\n❌ — проверять как обычно",
            mention(user)
        );
        if let Some(until) = self.store.role_deadlines(self.group(), id)?["free"].as_i64() {
            body.push_str(&format!(
                "\n\n🕒 <b>До:</b> {}",
                timestamp(until, self.config)
            ));
        }
        let mut card = Card::new(id, body, json!({"action":"free","selected":selected}));
        for (name, label) in OPTIONS {
            let flag = if exempt(&selected, name) {
                "✅"
            } else {
                "❌"
            };
            let op = format!("free.{name}");
            card.row(&[(label, &op), (flag, &op)]);
        }
        card.row(&[("🔙 Назад", "roles")]);
        card.publish(self, edit, dest, false).await
    }

    pub(super) async fn change_exemption(
        &self,
        op: &str,
        state: &Value,
        member: &Value,
    ) -> Result<()> {
        let id = num(&state["target"]);
        let dest = num(&state["dest"]);
        let group = self.group();
        ensure!(
            self.allowed("free")
                && present(member)
                && member["user"]["is_bot"] != true
                && self.store.member(group, id)?["role"] == "free",
            "Нельзя изменить исключения этого участника."
        );
        if op != "free" {
            let rule = op.strip_prefix("free.").unwrap_or_default();
            ensure!(OPTIONS.iter().any(|(name, _)| *name == rule), "{STALE}");
            let k = key(group, id);
            let mut selected = self.store.get(&k, 0)?;
            ensure!(
                state["operation"]["action"] == "free"
                    && selected == state["operation"]["selected"],
                "Исключения уже изменились. Откройте /free заново."
            );
            selected[rule] = json!(!exempt(&selected, rule));
            selected["revision"] = json!(format!("{:032x}", rand::random::<u128>()));
            self.store.put(&k, &selected, 0)?;
            let labels = OPTIONS
                .iter()
                .filter(|(name, _)| exempt(&selected, name))
                .map(|(_, label)| *label)
                .collect::<Vec<_>>()
                .join(", ");
            self.event(
                crate::audit::Event::Permissions,
                &format!(
                    "Администратор {} изменил исключения для {id} · {}",
                    self.actor(),
                    if labels.is_empty() { "нет" } else { &labels }
                ),
            )
            .await;
        }
        self.free_card(&member["user"], dest, true).await
    }
}
