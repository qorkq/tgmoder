use super::{App, PAGE, STALE, btn, escape, nav, num, qr, text, timestamp, view};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;
#[path = "instant_menu.rs"]
mod instant_menu;

fn item_name(item: &Value) -> String {
    format!("📛 {} · {}", text(&item["title"]), item["count"])
}
fn group_button(group: i64, label: &str, op: &str) -> Value {
    btn(label, format!("blg:{group}:{op}"))
}
fn key(group: i64, uid: i64) -> String {
    format!("list-link:{group}:{uid}")
}

impl App {
    pub(super) async fn send_list_code(
        &self,
        uid: i64,
        id: &str,
        item: &Value,
        now: i64,
    ) -> Result<()> {
        let until = now + 7 * 86400;
        let code = self
            .store
            .list_share_code(id, uid, until)?
            .ok_or_else(|| anyhow::anyhow!(STALE))?;
        let link = qr::url(&self.bot, &code);
        let image = qr::encode(&link)?;
        let caption = format!(
            "📛 <b>{}</b>\n\nКод действует до {}. Открыть список для подключения можно по ссылке или по QR-коду. Содержимое списка и права редактора не передаются.\n\n{}",
            escape(text(&item["title"])),
            timestamp(until, 0),
            link
        );
        let payload = json!({"chat_id":uid,"text":caption,"parse_mode":"HTML","reply_markup":{"inline_keyboard":[[
            {"text":"🔗 Подключить к группе","url":link}],[{"text":"📋 Скопировать код","copy_text":{"text":code}}]]}});
        self.api.photo(payload, image).await?;
        Ok(())
    }

    pub(super) async fn read_shared_list(
        &self,
        uid: i64,
        m: &Value,
        group: i64,
        now: i64,
    ) -> Result<Value> {
        if group != 0 {
            self.panel_chat(group, uid).await?;
        }
        let from_bot = m["forward_origin"]["type"] == "user"
            && m["forward_origin"]["sender_user"]["id"] == self.bot["id"];
        let code = if let Some(code) = qr::parse(&self.bot, text(&m["text"])) {
            code
        } else if from_bot
            && let Some(code) = text(&m["caption"])
                .lines()
                .find_map(|s| qr::parse(&self.bot, s))
        {
            code
        } else {
            let file = qr::image_file(m).ok_or_else(|| {
                anyhow::anyhow!("Пришлите одно изображение или ссылку на список этого бота.")
            })?;
            let bytes = self.api.download(file, qr::MAX_BYTES).await?;
            let decoded = tokio::time::timeout(
                Duration::from_secs(5),
                tokio::task::spawn_blocking(move || qr::decode(&bytes)),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(Result::ok)
            .ok_or_else(|| {
                anyhow::anyhow!("Пришлите одно чёткое изображение QR-кода или ссылку на список.")
            })?;
            qr::parse(&self.bot, &decoded)
                .ok_or_else(|| anyhow::anyhow!("Код списка не принадлежит этому боту."))?
        };
        if group == 0 {
            return self.choose_list_group(uid, &code, 0, now).await;
        }
        let item = self.store.shared_list(&code, now)?;
        let chat = self.panel_chat(group, uid).await?;
        self.connection_preview(&chat, uid, &item, Some(&code), false, now)
    }

    async fn list_groups_page(
        &self,
        uid: i64,
        item: &Value,
        token: &str,
        offset: i64,
        shared: bool,
    ) -> Result<Value> {
        let groups = self.store.management_groups(uid, PAGE + 1, offset)?;
        let mut rows = vec![];
        let op = if shared { "qr" } else { "mine" };
        for group in groups.iter().take(PAGE as usize) {
            let Ok(chat) = self.panel_chat(*group, uid).await else {
                continue;
            };
            let name = text(&chat["title"]).chars().take(50).collect::<String>();
            let title = if name.trim().is_empty() {
                group.to_string()
            } else {
                name
            };
            rows.push(vec![group_button(*group, &title, &format!("{op}.{token}"))]);
        }
        let path = if shared { "shared" } else { "choose" };
        nav(
            &mut rows,
            offset,
            groups.len() > PAGE as usize,
            &format!("bl:{path}.{token}"),
        );
        rows.push(vec![btn("🔙 К спискам", "bl:root.0")]);
        let body = format!(
            "📛 <b>{}</b>\n\nВыберите группу для подключения. Если её нет в списке, отправьте /reload в группе и откройте ссылку снова.",
            escape(text(&item["title"]))
        );
        Ok(view(&body, rows))
    }

    pub(super) async fn choose_owned_group(
        &self,
        uid: i64,
        id: &str,
        offset: i64,
        now: i64,
    ) -> Result<Value> {
        let item = self.store.editable_list(id, uid, now)?;
        ensure!(item["owner"] == uid, "{STALE}");
        self.list_groups_page(uid, &item, id, offset, false).await
    }

    pub(super) async fn choose_list_group(
        &self,
        uid: i64,
        code: &str,
        offset: i64,
        now: i64,
    ) -> Result<Value> {
        let item = self.store.shared_list(code, now)?;
        self.list_groups_page(uid, &item, code, offset, true).await
    }

    pub(crate) fn group_lists(&self, chat: &Value, now: i64) -> Result<Value> {
        let group = num(&chat["id"]);
        let items = self.store.linked_lists(group, now)?;
        let mut rows = vec![];
        for item in &items {
            let link = text(&item["link"]);
            let active = self.store.instant_status(group, link)?["paused"] == false;
            rows.push(vec![
                group_button(
                    group,
                    &format!("➖ {}", item_name(item)),
                    &format!("off.{link}"),
                ),
                group_button(
                    group,
                    if active { "⚡ Вкл" } else { "⚡ Выкл" },
                    &format!("instant.{link}"),
                ),
            ]);
        }
        rows.push(vec![group_button(group, "➕ Выбрать мой список", "own.0")]);
        rows.push(vec![group_button(
            group,
            "📷 Подключить по QR-коду",
            "scan",
        )]);
        rows.push(vec![btn("📝 Управление списками", "bl:root.0")]);
        rows.push(vec![btn("🔙 К блокировкам", format!("s:{group}:block"))]);
        let body = format!(
            "📛 <b>Общие чёрные списки</b>\n{}\n\nПодключено · {} из 10\n\nНажмите на подключённый список, чтобы проверить владельца или отключить его. Кнопка ⚡ открывает мгновенные баны для этого списка. Собственный чёрный список группы продолжит работать отдельно.",
            escape(text(&chat["title"])),
            items.len()
        );
        Ok(view(&body, rows))
    }

    pub(crate) async fn open_group_lists(&self, group: i64, uid: i64, now: i64) -> Result<()> {
        let chat = self.panel_chat(group, uid).await?;
        self.api.send(uid, self.group_lists(&chat, now)?).await?;
        Ok(())
    }

    fn own_lists_page(&self, uid: i64, group: i64, offset: i64, now: i64) -> Result<Value> {
        let options = self.store.manageable_lists(uid, offset, now)?;
        let mut rows = vec![];
        for item in options
            .iter()
            .take(PAGE as usize)
            .filter(|r| r["owner"] == uid)
        {
            rows.push(vec![group_button(
                group,
                &item_name(item),
                &format!("mine.{}", text(&item["id"])),
            )]);
        }
        if options
            .get(PAGE as usize)
            .is_some_and(|r| r["owner"] == uid)
            || offset != 0
        {
            nav(
                &mut rows,
                offset,
                options
                    .get(PAGE as usize)
                    .is_some_and(|r| r["owner"] == uid),
                &format!("blg:{group}:own"),
            );
        }
        rows.push(vec![btn("➕ Создать список", "bl:new")]);
        rows.push(vec![group_button(group, "🔙 Назад", "open")]);
        Ok(view(
            "Выберите свой список. Для подключения списка другого владельца понадобится его QR-код или ссылка.",
            rows,
        ))
    }

    fn connection_preview(
        &self,
        chat: &Value,
        uid: i64,
        item: &Value,
        code: Option<&str>,
        detach: bool,
        now: i64,
    ) -> Result<Value> {
        let group = num(&chat["id"]);
        ensure!(group < 0 && uid > 0, "{STALE}");
        if !detach {
            ensure!(
                !self
                    .store
                    .linked_lists(group, now)?
                    .iter()
                    .any(|other| other["id"] == item["id"]),
                "Список уже подключён к этой группе."
            );
        }
        let nonce = format!("{:032x}", rand::random::<u128>());
        let ticket = json!({"id":item["id"],"revision":item["revision"],"code":code,
            "token":nonce,"link":item["link"],"detach":detach});
        self.store.put(&key(group, uid), &ticket, now + 180)?;
        let title = if detach {
            "Отключить список?"
        } else {
            "Подключить список?"
        };
        let action = if detach {
            "Отключить"
        } else {
            "Подключить"
        };
        let detail = if detach {
            "Бот перестанет проверять входящих по этому списку и отменит проверки в очереди мгновенных банов. Уже выданные баны сохранятся."
        } else {
            "Бот отклонит заявку из списка или заблокирует участника при прямом входе. Будущие изменения владельца и редакторов вступят в силу сразу. Состав текущей группы не изменится."
        };
        let body = format!(
            "📛 <b>{title}</b>\n\n👥 Группа · {}\n📋 Список · {}\n👤 Владелец · <code>{}</code>\n⛔ Записей · {}\n✏️ Редакторов · {}\n\n{detail}",
            escape(text(&chat["title"])),
            escape(text(&item["title"])),
            item["owner"],
            item["count"],
            item["editors"]
        );
        Ok(view(
            &body,
            vec![vec![
                group_button(group, "Отмена", &format!("no.{nonce}")),
                group_button(group, action, &format!("yes.{nonce}")),
            ]],
        ))
    }

    async fn connection_rights(&self, group: i64, uid: i64, adding: bool) -> Result<()> {
        let actor = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":uid}))
            .await?;
        ensure!(
            actor["user"]["id"] == uid
                && (actor["status"] == "creator"
                    || (actor["status"] == "administrator"
                        && actor["can_restrict_members"] == true)
                    || (crate::app::present(&actor)
                        && self.store.member(group, uid)?["role"] == "cofounder")),
            "Нельзя менять списки без права блокировать участников."
        );
        if adding {
            let bot = self
                .api
                .call(
                    "getChatMember",
                    json!({"chat_id":group,"user_id":self.bot["id"]}),
                )
                .await?;
            ensure!(
                bot["status"] == "administrator"
                    && bot["user"]["id"] == self.bot["id"]
                    && bot["can_restrict_members"] == true,
                "Дайте боту право блокировать участников."
            );
        }
        Ok(())
    }

    pub(crate) async fn group_list_callback(&self, q: &Value, now: i64) -> Result<String> {
        let uid = num(&q["from"]["id"]);
        let m = &q["message"];
        let (g, action) = text(&q["data"])
            .strip_prefix("blg:")
            .and_then(|s| s.split_once(':'))
            .ok_or_else(|| anyhow::anyhow!(STALE))?;
        let group = g.parse::<i64>()?;
        let (op, arg) = action.split_once('.').unwrap_or((action, ""));
        ensure!(group < 0 && uid > 0, "{STALE}");
        if m["chat"]["id"] == group && op == "open" {
            self.open_group_lists(group, uid, now).await?;
            return Ok("Откройте личный чат со мной.".into());
        }
        ensure!(
            m["chat"]["id"] == uid && m["chat"]["type"] == "private",
            "Откройте списки в личном чате."
        );
        let chat = self.panel_chat(group, uid).await?;
        let page = match op {
            "open" => self.group_lists(&chat, now)?,
            "instant" | "enable" | "review" | "run" | "pause" => {
                self.instant_menu(q, &chat, op, arg, now).await?
            }
            "own" => {
                let offset = arg
                    .parse::<i64>()
                    .ok()
                    .filter(|n| (0..=24).contains(n))
                    .ok_or_else(|| anyhow::anyhow!(STALE))?;
                self.own_lists_page(uid, group, offset, now)?
            }
            "scan" => {
                self.list_prompt(uid, "scan", "", group, now).await?;
                return Ok(String::new());
            }
            "mine" => {
                let item = self.store.editable_list(arg, uid, now)?;
                ensure!(item["owner"] == uid, "{STALE}");
                self.connection_preview(&chat, uid, &item, None, false, now)?
            }
            "qr" => {
                let item = self.store.shared_list(arg, now)?;
                self.connection_preview(&chat, uid, &item, Some(arg), false, now)?
            }
            "off" => {
                let item = self
                    .store
                    .linked_lists(group, now)?
                    .into_iter()
                    .find(|r| r["link"] == arg)
                    .ok_or_else(|| anyhow::anyhow!(STALE))?;
                self.connection_preview(&chat, uid, &item, None, true, now)?
            }
            "yes" | "no" => {
                let key = key(group, uid);
                let ticket = self.store.get(&key, now)?;
                ensure!(ticket["token"] == arg && arg.len() == 32, "{STALE}");
                let attach = ticket["detach"] == false;
                if op == "yes" {
                    self.connection_rights(group, uid, attach).await?;
                }
                ensure!(self.store.consume_preview(&key, &ticket, now)?, "{STALE}");
                if op == "yes" {
                    if attach {
                        self.store.attach_list(
                            group,
                            uid,
                            text(&ticket["id"]),
                            ticket["code"].as_str(),
                            num(&ticket["revision"]),
                            now,
                        )?;
                    } else {
                        self.store.detach_list(group, text(&ticket["link"]))?;
                    }
                    let cfg = self.config(group)?;
                    self.settings_note(&chat, &q["from"], &cfg, "blacklist", now)
                        .await;
                }
                self.group_lists(&chat, now)?
            }
            _ => bail!("{STALE}"),
        };
        self.edit(m, page).await?;
        Ok(String::new())
    }
}
