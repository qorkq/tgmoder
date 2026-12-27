//! These controls are only reached from the private, permission-checked
//! connection panel. The group admin never receives the entries or notes.
use super::{App, STALE, escape, group_button, num, text, view};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::fmt::Write as _;

const OWNER: &str = "Настройка доступна только владельцу супергруппы.";

impl App {
    fn instant_info(&self, chat: &Value, item: &Value) -> Result<Value> {
        let group = num(&chat["id"]);
        let link = text(&item["link"]);
        let status = self.store.instant_status(group, link)?;
        let active = status["paused"] == false;
        let mode = if active {
            "Включены ✅"
        } else if status["paused"] == true {
            "Приостановлены ⏸"
        } else {
            "Выключены ❌"
        };
        let mut body = format!(
            "⚡ <b>Мгновенные баны</b>\n\n👥 {}\n📋 {} · {mode}\n\nЕсли владелец или редактор списка добавит или обновит запись, бот проверит этого участника в группе. Уже имеющиеся записи можно проверить отдельно. Включить режим может только владелец супергруппы.",
            escape(text(&chat["title"])),
            escape(text(&item["title"]))
        );
        if status.is_object() {
            let _ = write!(
                body,
                "\n\n🕗 В очереди — {}\n🚷 Заблокировано — {}\n🛡 Пропущено — {}\n⚠️ Не подтверждено — {}",
                status["pending"], status["banned"], status["skipped"], status["failed"]
            );
        }
        let button =
            |title: &str, action: &str| group_button(group, title, &format!("{action}.{link}"));
        let mut rows = vec![];
        if active {
            rows.push(vec![button("🔎 Проверить участников", "review")]);
            rows.push(vec![group_button(
                group,
                "⏸ Остановить и очистить очередь",
                &format!("pause.{}", text(&status["permit"])),
            )]);
        } else {
            rows.push(vec![button("⚡ Включить", "enable")]);
        }
        rows.push(vec![
            group_button(group, "🔙 К спискам", "open"),
            button("🔄 Обновить", "instant"),
        ]);
        Ok(view(&body, rows))
    }

    async fn instant_owner(&self, chat: &Value, uid: i64) -> Result<()> {
        let group = num(&chat["id"]);
        ensure!(
            chat["type"] == "supergroup",
            "Для мгновенных банов нужна супергруппа."
        );
        let (owner, bot) = tokio::try_join!(
            self.api
                .call("getChatMember", json!({"chat_id":group,"user_id":uid})),
            self.api.call(
                "getChatMember",
                json!({"chat_id":group,"user_id":self.bot["id"]})
            )
        )?;
        ensure!(
            owner["status"] == "creator" && owner["user"]["id"] == uid,
            "{OWNER}"
        );
        ensure!(
            bot["status"] == "administrator"
                && bot["user"]["id"] == self.bot["id"]
                && bot["can_restrict_members"] == true,
            "Дайте боту право блокировать участников."
        );
        Ok(())
    }

    pub(super) async fn instant_menu(
        &self,
        q: &Value,
        chat: &Value,
        op: &str,
        arg: &str,
        now: i64,
    ) -> Result<Value> {
        let group = num(&chat["id"]);
        let uid = num(&q["from"]["id"]);
        let mid = num(&q["message"]["message_id"]);
        ensure!(group < 0 && uid > 0 && mid > 0, "{STALE}");
        let key = format!("list-mode:{group}:{uid}:{mid}");
        let items = self.store.linked_lists(group, now)?;
        let find = |link: &str| {
            items
                .iter()
                .find(|row| row["link"] == link)
                .ok_or_else(|| anyhow::anyhow!(STALE))
        };
        let changed = |cfg| self.settings_note(chat, &q["from"], cfg, "blacklist", now);
        if op == "pause" {
            self.connection_rights(group, uid, false).await?;
            for item in &items {
                if self.store.instant_status(group, text(&item["link"]))?["permit"] == arg {
                    self.store.pause_instant(group, Some(arg))?;
                    self.store.remove(&key)?;
                    changed(&self.config(group)?).await;
                    return self.instant_info(chat, item);
                }
            }
            bail!("{STALE}")
        }
        if op == "instant" {
            self.store.remove(&key)?;
            return self.instant_info(chat, find(arg)?);
        }
        self.instant_owner(chat, uid).await?;
        if op == "run" {
            let ticket = self.store.get(&key, now)?;
            ensure!(arg.len() == 32 && ticket["nonce"] == arg, "{STALE}");
            let link = text(&ticket["link"]);
            let item = find(link)?;
            let previous = self.store.instant_status(group, link)?;
            ensure!(
                ticket["revision"] == item["revision"]
                    && ticket["permit"] == previous["permit"]
                    && self.store.consume_preview(&key, &ticket, now)?,
                "{STALE}"
            );
            if ticket["enable"] == true {
                self.store
                    .enable_instant(group, link, uid, num(&item["revision"]), now)?;
            } else {
                let ids: Vec<i64> = serde_json::from_value(ticket["members"].clone())?;
                ensure!(
                    previous["owner"] == uid && previous["paused"] == false,
                    "{STALE}"
                );
                self.store
                    .enqueue_candidates(group, link, text(&ticket["permit"]), &ids, now)?;
            }
            changed(&self.config(group)?).await;
            return self.instant_info(chat, item);
        }

        let item = find(arg)?;
        let previous = self.store.instant_status(group, arg)?;
        let enable = op == "enable";
        let mut members = vec![];
        let (body, next) = if enable {
            ensure!(previous["paused"] != false, "{STALE}");
            (
                format!(
                    "⚡ <b>Включить мгновенные баны?</b>\n\n👥 {}\n📋 {}\nВладелец списка · <code>{}</code>\nРедакторов · {}\n\nВсе они смогут добавлять и обновлять записи, по которым бот заблокирует обычных участников этой группы. Доверяйте эту возможность только знакомым людям.\n\nСейчас никто не будет заблокирован. Временный бан действует до конца срока записи, бессрочный сохраняется до ручного снятия.",
                    escape(text(&chat["title"])),
                    escape(text(&item["title"])),
                    item["owner"],
                    item["editors"]
                ),
                "Подтвердить включение".to_string(),
            )
        } else {
            ensure!(
                op == "review" && previous["paused"] == false && previous["owner"] == uid,
                "{STALE}"
            );
            self.store.expire_roles(now)?;
            members = self.store.instant_candidates(group, arg, now)?;
            if members.is_empty() {
                return Ok(view(
                    "Среди известных боту участников нет новых совпадений для блокировки. Участники с ролями и действующими банами пропускаются.",
                    vec![vec![group_button(
                        group,
                        "🔙 Назад",
                        &format!("instant.{arg}"),
                    )]],
                ));
            }
            let n = members.len();
            (
                format!(
                    "⚡ <b>Заблокировать совпавших участников?</b>\n\n👥 {}\n📋 {}\nК проверке · {n}\n\nЗа один раз бот проверит до 20 участников, которых видел в группе. Перед каждым баном он сверит запись, статус и права в Telegram. Администраторы, боты и участники с ролями защищены.\n\nБан действует до конца срока записи. Бессрочные баны нужно снимать вручную. Остановка очереди не снимает уже выданные баны.",
                    escape(text(&chat["title"])),
                    escape(text(&item["title"]))
                ),
                format!("Проверить и заблокировать · {n}"),
            )
        };
        let nonce = format!("{:032x}", rand::random::<u128>());
        self.store.put(
            &key,
            &json!({"link":arg,"permit":previous["permit"],"revision":item["revision"],
            "enable":enable,"nonce":nonce,"members":members}),
            now + 120,
        )?;
        Ok(view(
            &format!("{body}\n\nНа подтверждение есть две минуты."),
            vec![
                vec![group_button(group, &next, &format!("run.{nonce}"))],
                vec![group_button(group, "Отмена", &format!("instant.{arg}"))],
            ],
        ))
    }
}
