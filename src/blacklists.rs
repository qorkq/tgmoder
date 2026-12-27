//! List owners and editors work in private. Group administrators can subscribe
//! to a list without receiving the membership records or their reasons.
use crate::{
    app::{App, num, text},
    moderation::{escape, timestamp},
    panel,
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::fmt::Write;
use tgmoderator::{commands, storage::ListEntry};

#[path = "list_connections.rs"]
mod connections;
#[path = "list_qr.rs"]
mod qr;

const STALE: &str = "Список изменился. Откройте /blacklist заново.";
const PAGE: i64 = 8;

fn btn(label: &str, data: impl AsRef<str>) -> Value {
    json!({"text":label,"callback_data":data.as_ref()})
}
fn view(body: &str, rows: Vec<Vec<Value>>) -> Value {
    json!({"text":body,"parse_mode":"HTML","link_preview_options":{"is_disabled":true},
        "reply_markup":{"inline_keyboard":rows}})
}
fn nav(rows: &mut Vec<Vec<Value>>, offset: i64, more: bool, prefix: &str) {
    let mut arrows = vec![];
    if offset > 0 {
        arrows.push(btn("‹", format!("{prefix}.{}", (offset - PAGE).max(0))));
    }
    if more {
        arrows.push(btn("›", format!("{prefix}.{}", offset + PAGE)));
    }
    if !arrows.is_empty() {
        rows.push(arrows);
    }
}
fn back(id: &str) -> Vec<Value> {
    vec![btn(
        "🔙 Назад",
        if id.is_empty() {
            "bl:root.0".into()
        } else {
            format!("bl:open.{id}")
        },
    )]
}

fn user_id(value: &str) -> Result<i64> {
    value
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|v| (1..1i64 << 52).contains(v))
        .ok_or_else(|| anyhow::anyhow!("Укажите положительный ID пользователя Telegram."))
}

fn parse_entries(raw: &str, now: i64, remove: bool) -> Result<Vec<ListEntry>> {
    let ids: Vec<_> = raw
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .collect();
    let plain = ids.iter().all(|s| s.bytes().all(|b| b.is_ascii_digit()));
    let lines = if plain {
        ids
    } else {
        raw.lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    };
    ensure!(
        (1..=100).contains(&lines.len()),
        "Укажите от 1 до 100 пользователей."
    );
    let mut seen = std::collections::BTreeSet::new();
    lines
        .into_iter()
        .map(|line| {
            let (first, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let member = user_id(first)?;
            ensure!(seen.insert(member), "Укажите каждый ID только один раз.");
            let rest = rest.trim();
            ensure!(
                !remove || rest.is_empty(),
                "Укажите только ID удаляемых пользователей."
            );
            let (duration, note) = if let Some(note) = rest.strip_prefix('|') {
                (0, note)
            } else {
                commands::duration(rest).ok_or_else(|| {
                    anyhow::anyhow!("Укажите срок от 30 секунд до 365 дней или пропустите его.")
                })?
            };
            let note = note.trim().trim_start_matches('|').trim();
            ensure!(
                note.chars().count() <= 180 && !note.chars().any(char::is_control),
                "Укажите причину длиной до 180 символов."
            );
            Ok(ListEntry {
                member,
                note: note.into(),
                expires: if duration == 0 {
                    0
                } else {
                    now + i64::from(duration)
                },
            })
        })
        .collect()
}

fn prompt(op: &str) -> Option<&'static str> {
    Some(match op {
        "new" | "rename" => "Пришлите название списка в одну строку, до 48 символов.",
        "add" => {
            "Пришлите ID через запятую или по одному в строке. Можно указать срок и причину.\n\n123456789 2ч реклама\n987654321 спам\n\nБез срока запись бессрочная. Повторное добавление заменит срок и причину."
        }
        "remove" => {
            "Пришлите ID пользователей, которых нужно убрать. Разделите их запятыми или переносами строк. Уже выданные в группах баны останутся в силе."
        }
        "editor" => {
            "Пришлите ID нового редактора. Он сможет просматривать список, добавлять записи и убирать их. Изменения будут действовать во всех подключённых группах."
        }
        "scan" => {
            "Пришлите QR-код этого бота как фото, PNG или JPEG до 2 МБ. Также подойдёт ссылка или код списка."
        }
        _ => return None,
    })
}

impl App {
    fn list_root(&self, uid: i64, offset: i64, now: i64) -> Result<Value> {
        let lists = self.store.manageable_lists(uid, offset, now)?;
        let mut rows = vec![];
        for item in lists.iter().take(PAGE as usize) {
            let mark = if item["owner"] == uid {
                "📛"
            } else {
                "✏️"
            };
            rows.push(vec![btn(
                &format!("{mark} {} · {}", text(&item["title"]), item["count"]),
                format!("bl:open.{}", text(&item["id"])),
            )]);
        }
        nav(&mut rows, offset, lists.len() > PAGE as usize, "bl:root");
        rows.push(vec![btn("➕ Создать список", "bl:new")]);
        rows.push(vec![btn("📷 Подключить по QR-коду", "bl:scan")]);
        rows.push(vec![btn("🔙 В главное меню", "h:home")]);
        Ok(view(
            "📛 <b>Мои чёрные списки</b>\n\nОдин список можно использовать в нескольких группах. Бот отклонит заявку участника из списка, а при прямом входе заблокирует его. Если владелец группы включил мгновенные баны, новые и обновлённые записи могут затронуть и тех, кто уже в группе.\n\n✏️ Так отмечены списки, в которых вы редактор.",
            rows,
        ))
    }

    fn list_card(&self, uid: i64, id: &str, now: i64) -> Result<Value> {
        let v = self.store.editable_list(id, uid, now)?;
        let mut body = format!(
            "📛 <b>{}</b>\n\n👤 Владелец · <code>{}</code>\n⛔️ Записей · {}\n👥 Подключено групп · {}\n✏️ Редакторов · {}",
            escape(text(&v["title"])),
            v["owner"],
            v["count"],
            v["groups"],
            v["editors"]
        );
        let b = |label: &str, op: &str| btn(label, format!("bl:{op}.{id}"));
        let mut rows = vec![
            vec![b("📋 Записи", "entries")],
            vec![b("➕ Добавить", "add"), b("➖ Убрать", "remove")],
        ];
        if v["owner"] == uid {
            rows.push(vec![
                b("✏️ Название", "rename"),
                b("👥 Редакторы", "editors"),
            ]);
            rows.push(vec![b("🔗 Подключить к группе", "choose")]);
            if num(&v["until"]) > now {
                let _ = write!(
                    body,
                    "\n\n🔗 Код действует до {}.",
                    timestamp(num(&v["until"]), 0)
                );
                rows.push(vec![
                    b("🔄 Новый QR-код", "share"),
                    b("Отозвать код", "revoke"),
                ]);
            } else {
                rows.push(vec![b("📲 Поделиться QR-кодом", "share")]);
            }
            rows.push(vec![b("🗑 Удалить список", "drop")]);
        }
        rows.push(back(""));
        Ok(view(&body, rows))
    }

    fn list_entries_view(&self, uid: i64, id: &str, offset: i64, now: i64) -> Result<Value> {
        let meta = self.store.editable_list(id, uid, now)?;
        let items = self.store.list_entries(id, uid, offset, now)?;
        let mut body = format!(
            "📛 <b>{}</b> · {}",
            escape(text(&meta["title"])),
            meta["count"]
        );
        if items.is_empty() {
            body.push_str("\n\nНа этой странице нет записей.");
        }
        for entry in items.iter().take(PAGE as usize) {
            let until = num(&entry["expires"]);
            let deadline = if until > 0 {
                format!("до {}", timestamp(until, 0))
            } else {
                "бессрочно".into()
            };
            let _ = write!(body, "\n\n<code>{}</code> · {deadline}", entry["member"]);
            if let Some(reason) = entry["note"].as_str().filter(|s| !s.is_empty()) {
                let _ = write!(body, "\n{}", escape(reason));
            }
            let _ = write!(
                body,
                "\n<i>Запись добавил</i> <code>{}</code>",
                entry["editor"]
            );
        }
        let mut rows = vec![];
        nav(
            &mut rows,
            offset,
            items.len() > PAGE as usize,
            &format!("bl:entries.{id}"),
        );
        rows.push(back(id));
        Ok(view(&body, rows))
    }

    fn list_editors_view(&self, uid: i64, id: &str, now: i64) -> Result<Value> {
        let meta = self.store.editable_list(id, uid, now)?;
        ensure!(meta["owner"] == uid, "{STALE}");
        let mut rows = vec![];
        for editor in self.store.list_editors(id, uid)? {
            rows.push(vec![btn(
                &format!("➖ {editor}"),
                format!("bl:fire.{id}.{editor}.{}", meta["revision"]),
            )]);
        }
        rows.push(vec![btn(
            "➕ Добавить редактора",
            format!("bl:editor.{id}"),
        )]);
        rows.push(back(id));
        Ok(view(
            "👥 <b>Редакторы списка</b>\n\nРедакторы могут менять записи во всех подключённых группах. Нажмите на ID, чтобы снять права редактора.",
            rows,
        ))
    }

    async fn list_prompt(&self, uid: i64, op: &str, id: &str, group: i64, now: i64) -> Result<()> {
        let hint = prompt(op).ok_or_else(|| anyhow::anyhow!(STALE))?;
        let revision = if matches!(op, "new" | "scan") {
            0
        } else {
            let item = self.store.editable_list(id, uid, now)?;
            ensure!(
                matches!(op, "add" | "remove") || item["owner"] == uid,
                "{STALE}"
            );
            num(&item["revision"])
        };
        self.api
            .send(
                uid,
                json!({"text":format!("{hint}\n\n/cancel для отмены.")}),
            )
            .await?;
        self.store.put(
            &panel::pending(uid, uid),
            &json!({"op":"list","action":op,"group":group,"id":id,"revision":revision}),
            now + 600,
        )?;
        Ok(())
    }

    fn confirm_list_edit(
        &self,
        uid: i64,
        state: &Value,
        raw: &str,
        label: &str,
        now: i64,
    ) -> Result<Value> {
        let token = format!("{:032x}", rand::random::<u128>());
        let key = format!("list-edit:{uid}:{token}");
        self.store
            .put(&key, &json!({"state":state,"raw":raw}), now + 180)?;
        Ok(view(
            label,
            vec![vec![
                btn("❌ Отмена", format!("bl:cancel.{token}")),
                btn("✅ Подтвердить", format!("bl:apply.{token}")),
            ]],
        ))
    }

    fn apply_list_edit(&self, uid: i64, token: &str, confirm: bool, now: i64) -> Result<Value> {
        let key = format!("list-edit:{uid}:{token}");
        let data = self.store.get(&key, now)?;
        ensure!(
            data.is_object() && self.store.consume_preview(&key, &data, now)?,
            "{STALE}"
        );
        let state = &data["state"];
        let id = text(&state["id"]);
        let revision = num(&state["revision"]);
        let raw = text(&data["raw"]);
        let op = text(&state["action"]);
        if !confirm {
            return self.list_card(uid, id, now);
        }
        match op {
            "add" | "remove" => {
                let remove = op == "remove";
                let entries = parse_entries(raw, now, remove)?;
                let changed = self
                    .store
                    .edit_list_entries(id, uid, revision, &entries, remove, now)?;
                let mut page = self.list_card(uid, id, now)?;
                page["text"] = json!(format!(
                    "✅ Изменено записей · {changed}\n\n{}",
                    text(&page["text"])
                ));
                Ok(page)
            }
            "editor" | "fire" => {
                self.store
                    .list_editor(id, uid, user_id(raw)?, op == "editor", revision)?;
                self.list_editors_view(uid, id, now)
            }
            "drop" => {
                self.store.delete_list(id, uid, revision)?;
                self.list_root(uid, 0, now)
            }
            _ => bail!("{STALE}"),
        }
    }

    fn written_list_input(&self, uid: i64, state: &Value, raw: &str, now: i64) -> Result<Value> {
        let id = text(&state["id"]);
        let op = text(&state["action"]);
        if op == "new" {
            let new = self.store.create_list(uid, raw)?;
            return self.list_card(uid, &new, now);
        }
        let item = self.store.editable_list(id, uid, now)?;
        ensure!(item["revision"] == state["revision"], "{STALE}");
        let name = escape(text(&item["title"]));
        match op {
            "rename" => {
                self.store
                    .rename_list(id, uid, raw, num(&item["revision"]))?;
                self.list_card(uid, id, now)
            }
            "editor" => {
                let editor = user_id(raw)?;
                ensure!(
                    editor != uid && self.bot["id"] != editor,
                    "Укажите ID другого пользователя."
                );
                self.confirm_list_edit(uid,state,raw,&format!("Назначить <code>{editor}</code> редактором списка <b>{name}</b>?\n\nРедактор получит доступ к записям и сможет менять их для всех подключённых групп."),now)
            }
            "add" | "remove" => {
                let entries = parse_entries(raw, now, op == "remove")?;
                let act = if op == "add" {
                    "Добавить или обновить"
                } else {
                    "Убрать"
                };
                let mut body = format!(
                    "📛 <b>{name}</b>\n\n{act} записи?\nПользователей · {}\nПодключено групп · {}",
                    entries.len(),
                    item["groups"]
                );
                for row in entries.iter().take(6) {
                    let until = if row.expires > 0 {
                        format!("до {}", timestamp(row.expires, 0))
                    } else if op == "add" {
                        "бессрочно".into()
                    } else {
                        String::new()
                    };
                    let _ = write!(
                        body,
                        "\n\n<code>{}</code> {until} {}",
                        row.member,
                        escape(&row.note)
                    );
                }
                if entries.len() > 6 {
                    let _ = write!(body, "\n\nЕщё записей · {}", entries.len() - 6);
                }
                if num(&item["groups"]) > 0 {
                    body.push_str(if op == "add" {
                        "\n\n⚡ В группах с мгновенными банами бот проверит и тех, кто уже состоит в группе. При совпадении он заблокирует участника до конца срока записи."
                    } else {
                        "\n\nПроверки в очереди будут отменены. Уже выданные баны сохранятся."
                    });
                }
                self.confirm_list_edit(uid, state, raw, &body, now)
            }
            _ => bail!("{STALE}"),
        }
    }
}

impl App {
    pub(crate) async fn list_message(&self, m: &Value, now: i64) -> Result<bool> {
        let uid = num(&m["from"]["id"]);
        if uid <= 0 || m["chat"]["id"] != uid || m["chat"]["type"] != "private" {
            return Ok(false);
        }
        let raw = text(&m["text"]).trim();
        let cmd = if tgmoderator::settings::is_forwarded(m) {
            Value::Null
        } else {
            commands::parse(&json!({"text":raw,"username":self.bot["username"]}))
        };
        let arg = text(&cmd["args"]);
        let key = panel::pending(uid, uid);
        let state = self.store.get(&key, now)?;
        let pending = state["op"] == "list";
        let result = if cmd["name"] == "blacklist" || (cmd["name"] == "start" && arg == "lists") {
            self.store.remove(&key)?;
            self.list_root(uid, 0, now)
        } else if cmd["name"] == "start"
            && let Some(code) = arg.strip_prefix("bl_")
        {
            self.store.remove(&key)?;
            self.choose_list_group(uid, code, 0, now).await
        } else if pending && cmd["name"] == "cancel" {
            self.store.remove(&key)?;
            Ok(json!({"text":"Изменение отменено."}))
        } else if pending && cmd.is_null() {
            let result = if state["action"] == "scan" {
                self.read_shared_list(uid, m, num(&state["group"]), now)
                    .await
            } else {
                self.written_list_input(uid, &state, raw, now)
            };
            if result.is_ok() {
                self.store.remove_state(&key, &state)?;
            }
            result
        } else {
            if pending {
                self.store.remove(&key)?;
            }
            return Ok(false);
        };
        let page = result.unwrap_or_else(|e| json!({"text":crate::router::public_error(&e)}));
        self.api.send(uid, page).await?;
        Ok(true)
    }

    pub(crate) async fn list_callback(&self, q: &Value, now: i64) -> Result<String> {
        let uid = num(&q["from"]["id"]);
        let message = &q["message"];
        ensure!(
            message["chat"]["id"] == uid && message["chat"]["type"] == "private",
            "Откройте /blacklist в личном чате."
        );
        let data = text(&q["data"]).strip_prefix("bl:").unwrap_or_default();
        let mut parts = data.split('.');
        let op = parts.next().unwrap_or_default();
        let id = parts.next().unwrap_or_default();
        let arg = parts.next().unwrap_or("0");
        let offset = |s: &str| {
            s.parse::<i64>()
                .ok()
                .filter(|n| (0..=1_000_000).contains(n))
                .ok_or_else(|| anyhow::anyhow!(STALE))
        };
        let key = panel::pending(uid, uid);
        if self.store.get(&key, now)?["op"] == "list" {
            self.store.remove(&key)?;
        }
        let page = match op {
            "root" => self.list_root(uid, offset(id)?, now)?,
            "open" => self.list_card(uid, id, now)?,
            "entries" => self.list_entries_view(uid, id, offset(arg)?, now)?,
            "editors" => self.list_editors_view(uid, id, now)?,
            "new" | "rename" | "add" | "remove" | "editor" | "scan" => {
                self.list_prompt(uid, op, id, 0, now).await?;
                return Ok(String::new());
            }
            "apply" | "cancel" => self.apply_list_edit(uid, id, op == "apply", now)?,
            "drop" | "fire" => {
                let item = self.store.editable_list(id, uid, now)?;
                ensure!(item["owner"] == uid, "{STALE}");
                let title = escape(text(&item["title"]));
                let (raw, label) = if op == "drop" {
                    (
                        "",
                        format!(
                            "🗑 Удалить список <b>{title}</b> вместе с записями?\n\nПодключено групп · {}. Они перестанут использовать список. Выданные ранее баны сохранятся.",
                            item["groups"]
                        ),
                    )
                } else {
                    let editor = user_id(arg)?;
                    ensure!(
                        parts.next().and_then(|v| v.parse::<i64>().ok())
                            == item["revision"].as_i64()
                            && self.store.list_editors(id, uid)?.contains(&editor),
                        "{STALE}"
                    );
                    (
                        arg,
                        format!(
                            "Снять права редактора списка <b>{title}</b> у <code>{editor}</code>?"
                        ),
                    )
                };
                self.confirm_list_edit(
                    uid,
                    &json!({"id":id,"action":op,"revision":item["revision"]}),
                    raw,
                    &label,
                    now,
                )?
            }
            "share" | "revoke" => {
                let item = self.store.editable_list(id, uid, now)?;
                ensure!(item["owner"] == uid, "{STALE}");
                if op == "share" {
                    self.send_list_code(uid, id, &item, now).await?;
                } else {
                    self.store.list_share_code(id, uid, 0)?;
                }
                self.list_card(uid, id, now)?
            }
            "choose" => self.choose_owned_group(uid, id, offset(arg)?, now).await?,
            "shared" => self.choose_list_group(uid, id, offset(arg)?, now).await?,
            _ => bail!("{STALE}"),
        };
        self.edit(message, page).await?;
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entries_support_paste_durations_and_permanent_reasons() -> Result<()> {
        let rows = parse_entries("123 2ч реклама\n456 | нежелательные ссылки", 100, false)?;
        assert_eq!(rows[0].expires, 7300);
        assert_eq!(rows[0].note, "реклама");
        assert_eq!(rows[1].expires, 0);
        assert_eq!(rows[1].note, "нежелательные ссылки");
        assert_eq!(parse_entries("1,2, 4\n3", 1, true)?.len(), 4);
        for bad in ["12 -2ч", "0", "11 2с", "42, 42", "123\n-10", "🎉"] {
            assert!(parse_entries(bad, 5, false).is_err(), "{bad}");
        }
        assert!(parse_entries("123 заметка", 1, true).is_err());
        Ok(())
    }
}
