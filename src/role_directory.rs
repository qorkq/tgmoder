//! Special roles are private. Each page re-reads current assignments and
//! deadlines and contains no Telegram administrator names inferred from title.
use super::{Context, Result, Value, display_name, json, label, num, text};
use std::fmt::Write;

const PAGE: i64 = 9;

impl Context<'_> {
    pub(crate) fn assigned_page(&self, mut offset: i64) -> Result<Value> {
        let group = self.group();
        let mut assignments = self.store.assigned_roles(group, self.now, offset, PAGE)?;
        if assignments.is_empty() && offset > 0 {
            offset = 0;
            assignments = self.store.assigned_roles(group, self.now, offset, PAGE)?;
        }
        let title = "Назначенные роли";
        let length = title.encode_utf16().count();
        let mut body = title.to_string();
        let mut entities = vec![
            json!({"type":"bold","offset":0,"length":length}),
            json!({"type":"underline","offset":0,"length":length}),
        ];
        if assignments.is_empty() {
            body.push_str("\n\nВ этой группе пока нет назначенных ролей. Список администраторов доступен по команде /staff.");
        }
        for (i, p) in assignments.iter().take(PAGE as usize).enumerate() {
            let uid = num(&p["id"]);
            let role = text(&p["role"]);
            let role = if p["custom"] == true {
                self.config["namedRoles"][role]["name"]
                    .as_str()
                    .unwrap_or("Особая роль")
            } else {
                label(role)
            };
            let name = display_name(p).chars().take(90).collect::<String>();
            let _ = write!(body, "\n\n{}. ", offset + i as i64 + 1);
            if uid < 0 {
                body.push_str("📢 ");
            } else {
                entities.push(
                    json!({"type":"text_link","url":format!("tg://user?id={uid}"),
                    "offset":body.encode_utf16().count(),"length":name.encode_utf16().count()}),
                );
            }
            let _ = write!(body, "{name} ({uid}) — {role}");
            let until = num(&p["expires"]);
            if until > 0
                && let Some(date) = chrono::DateTime::from_timestamp(until, 0)
            {
                let _ = write!(body, " до {} UTC", date.format("%d.%m.%Y %H:%M"));
            }
        }
        let mut result =
            json!({"text":body,"entities":entities,"link_preview_options":{"is_disabled":true}});
        let mut nav = Vec::new();
        let button = |name: &str, index: i64| json!({"text":name,"callback_data":format!("roster:{group}:listroles.page.{index}")});
        if offset > 0 {
            nav.push(button("⬅️", offset.saturating_sub(PAGE).max(0)));
        }
        if assignments.len() > PAGE as usize {
            nav.push(button("➡️", offset + PAGE));
        }
        if !nav.is_empty() {
            result["reply_markup"] = json!({"inline_keyboard":[nav]});
        }
        Ok(result)
    }

    pub(super) async fn special_roles(&self) -> Result<()> {
        let mut page = self.assigned_page(0)?;
        page["protect_content"] = json!(true);
        if self.api.send(self.actor(), page).await.is_err() {
            return self.ask_to_start().await;
        }
        self.send(
            "<i>Отправил вам список ролей в личный чат.</i>",
            json!({"parse_mode":"HTML"}),
        )
        .await?;
        Ok(())
    }
}
