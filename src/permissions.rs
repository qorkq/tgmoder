//! Private per-member permission editor. A link identifies a moderation card,
//! never the editor. A changed membership, expiry or group policy invalidates
//! pending edits. Telegram permissions unrelated to this panel are preserved.
use crate::{
    app::{App, num, permissions, present, text},
    moderation::{escape, mention, restriction_key},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};

pub(crate) const FIELDS: &[(&str, &str)] = &[
    ("can_send_messages", "Текстовые сообщения"),
    ("can_send_photos", "Фото"),
    ("can_send_videos", "Видео"),
    ("can_send_other_messages", "Стикеры/GIF'ки"),
    ("can_send_audios", "Музыка"),
    ("can_send_voice_notes", "Голосовое"),
    ("can_send_documents", "Файл"),
    ("can_send_video_notes", "Видеосообщение"),
    ("can_send_polls", "Опросы"),
    ("can_react_to_messages", "Реакции"),
    ("can_add_web_page_previews", "Предпросмотр ссылок"),
    ("can_edit_tag", "Изменять свой тег"),
];
const EXPIRED: &str = "Кнопка устарела. Снова откройте «Разрешения» из карточки участника.";

pub(crate) fn normalized(source: &Value) -> Value {
    let mut result = permissions(false);
    for (field, v) in result.as_object_mut().unwrap() {
        let fallback = match field.as_str() {
            "can_react_to_messages" => "can_send_messages",
            "can_edit_tag" => "can_pin_messages",
            "can_manage_topics" => "can_pin_messages",
            _ => field,
        };
        *v = json!(
            source[field]
                .as_bool()
                .or_else(|| source[fallback].as_bool())
                .unwrap_or(false)
        );
    }
    result
}

fn render(token: &str, state: &Value) -> Value {
    let label = |i: usize| {
        let (key, title) = FIELDS[i];
        let flag = if state["draft"][key] == true {
            "✅"
        } else {
            "❌"
        };
        json!({"text":format!("{title} {flag}"),"callback_data":format!("perm:{token}:{i}")})
    };
    let mut rows = vec![vec![label(0)]];
    for i in [1, 3, 5, 7] {
        rows.push(vec![label(i), label(i + 1)]);
    }
    for i in 9..FIELDS.len() {
        rows.push(vec![label(i)]);
    }
    rows.push(vec![json!({"text":"Сохранить ✔️","style":"success","callback_data":format!("perm:{token}:save")})]);
    rows.push(vec![
        json!({"text":"Отмена","callback_data":format!("perm:{token}:cancel")}),
    ]);
    json!({"text":format!("<b>🕹 Разрешения</b>\n\n👤 {}\n👥 {}",mention(&state["user"]),escape(text(&state["title"]))),
        "parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}})
}

impl App {
    async fn permission_snapshot(
        &self,
        group: i64,
        actor: i64,
        id: i64,
        now: i64,
    ) -> Result<Value> {
        ensure!(
            group < 0 && actor > 0 && id > 0 && actor != id && self.bot["id"] != id,
            "Недопустимый получатель."
        );
        let who = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":actor}))
            .await?;
        ensure!(
            who["user"]["id"] == actor
                && (who["status"] == "creator"
                    || (who["status"] == "administrator" && who["can_restrict_members"] == true)),
            "Нельзя менять разрешения без права ограничивать участников."
        );
        let target = self
            .api
            .call("getChatMember", json!({"chat_id":group,"user_id":id}))
            .await?;
        let local = self.store.member(group, id)?;
        ensure!(
            present(&target)
                && target["user"]["id"] == id
                && matches!(text(&target["status"]), "member" | "restricted")
                && matches!(text(&local["role"]), "" | "free" | "user"),
            "Нельзя менять права этого участника."
        );
        ensure!(
            self.store
                .get(&format!("captcha:{group}:{id}"), 0)?
                .is_null(),
            "Участник ещё проходит проверку."
        );
        let chat = self.api.call("getChat", json!({"chat_id":group})).await?;
        ensure!(
            chat["id"] == group && chat["type"] == "supergroup" && chat["permissions"].is_object(),
            "Укажите супергруппу с доступными разрешениями."
        );
        let defaults = normalized(&chat["permissions"]);
        let active = if target["status"] == "restricted" {
            normalized(&target)
        } else {
            defaults.clone()
        };
        let until = num(&target["until_date"]);
        ensure!(
            until == 0 || until > now + 35,
            "Ограничение скоро закончится. Откройте настройки позже."
        );
        Ok(
            json!({"group":group,"actor":actor,"target":id,"user":target["user"],"title":chat["title"],
            "initial":{"status":target["status"],"until":until,"permissions":active,"defaults":defaults,
                "sanction":self.store.get(&restriction_key(group,id),now)?},
            "draft":active}),
        )
    }

    pub async fn open_permissions(&self, actor: i64, card_token: &str, now: i64) -> Result<()> {
        ensure!(
            card_token.len() == 32 && card_token.bytes().all(|c| c.is_ascii_hexdigit()),
            "{EXPIRED}"
        );
        let source = self.store.get(&format!("member:{card_token}"), now)?;
        let group = num(&source["group"]);
        ensure!(
            source["permissions"] == true && (source["dest"] == group || source["dest"] == actor),
            "{EXPIRED}"
        );
        let mut state = self
            .permission_snapshot(group, actor, num(&source["target"]), now)
            .await?;
        let token = format!("{:032x}", rand::random::<u128>());
        let sent = self.api.send(actor, render(&token, &state)).await?;
        state["message"] = sent["message_id"].clone();
        state["expires"] = json!(now + 600);
        self.store.put(&format!("perm:{token}"), &state, now + 600)
    }

    pub async fn permission_callback(&self, q: &Value, now: i64) -> Result<String> {
        let (token, op) = text(&q["data"])
            .strip_prefix("perm:")
            .and_then(|d| d.split_once(':'))
            .unwrap_or_default();
        let key = format!("perm:{token}");
        let mut state = self.store.get(&key, now)?;
        let actor = num(&q["from"]["id"]);
        let group = num(&state["group"]);
        let id = num(&state["target"]);
        let m = &q["message"];
        ensure!(
            state["actor"] == actor
                && m["chat"]["id"] == actor
                && m["chat"]["type"] == "private"
                && m["message_id"] == state["message"],
            "{EXPIRED}"
        );
        if op == "cancel" {
            self.store.remove(&key)?;
            self.edit(
                m,
                json!({"text":"Изменения отменены.","reply_markup":{"inline_keyboard":[]}}),
            )
            .await?;
            return Ok(String::new());
        }
        let fresh = self.permission_snapshot(group, actor, id, now).await?;
        ensure!(
            fresh["initial"] == state["initial"],
            "Участник или его разрешения изменились. Откройте карточку заново."
        );
        if op == "save" {
            if state["draft"] != state["initial"]["permissions"] {
                self.api.call("restrictChatMember",json!({"chat_id":group,"user_id":id,
                    "use_independent_chat_permissions":true,"permissions":state["draft"],"until_date":state["initial"]["until"]})).await?;
                self.store.remove(&restriction_key(group, id))?;
                let chat = json!({"id":group,"title":fresh["title"]});
                let cfg = self.config(group)?;
                self.context(&chat, &q["from"], m, &cfg, "admin", now)
                    .event(
                        crate::audit::Event::Permissions,
                        &format!("Администратор {actor} изменил разрешения участника {id}"),
                    )
                    .await;
            }
            self.store.remove(&key)?;
            self.edit(m,json!({"text":format!("✅ Разрешения сохранены.\n\n👤 {}\n👥 {}",mention(&fresh["user"]),escape(text(&fresh["title"]))),
                "parse_mode":"HTML","reply_markup":{"inline_keyboard":[]}})).await?;
            return Ok(String::new());
        }
        let Some((field, _)) = op
            .parse::<usize>()
            .ok()
            .and_then(|i| FIELDS.get(i))
            .copied()
        else {
            bail!("{EXPIRED}")
        };
        if state["initial"]["defaults"][field] != true && state["draft"][field] != true {
            return Ok("Это действие запрещено в общих разрешениях группы.".into());
        }
        state["draft"][field] = json!(state["draft"][field] != true);
        let next = format!("{:032x}", rand::random::<u128>());
        self.edit(m, render(&next, &state)).await?;
        self.store
            .put(&format!("perm:{next}"), &state, num(&state["expires"]))?;
        self.store.remove(&key)?;
        Ok(String::new())
    }
}
