//! Late edits use Telegram timestamps. Typo reminders are ephemeral and
//! require evidence of a recent text from this same author in this topic.
use super::{button, range_cleanup, screen, tr};
use crate::app::{Context, num, text};
use serde_json::{Value, json};
use tgmoderator::settings::{self, human_duration};

pub(super) fn panel(chat: i64, cfg: &Value) -> Value {
    let en = cfg["lang"] == "en";
    let all = cfg["deleteEdited"] == true;
    let late = cfg["deleteLateEdits"] == true;
    let hints = cfg["editHints"] == true;
    let seconds = cfg["editDelay"].as_i64().unwrap_or(60);
    let active = |key: &str, label: &str, on: bool| {
        let mut b = button(label, format!("t:{chat}:{key}"));
        if on {
            b["style"] = json!("success");
            b["text"] = json!(format!("✓ {label}"));
        }
        b
    };
    let mut body = tr(
        en,
        "✏️ <b>Правки сообщений</b>\n\nМожно дать участникам время на исправление опечаток. Когда оно пройдёт, я удалю отредактированное сообщение, если в нём есть вложение или ссылка. Обычный текст можно будет менять и дальше.",
        "✏️ <b>Edited messages</b>\n\nGive members time to fix typos. Once it runs out, I can remove edited posts that contain media or links. Plain text can still be edited.",
    ).to_owned();
    body.push_str(tr(en,
        "\n\nВ режиме «Любая правка» удаляется и текст сразу после изменения. Другие фильтры группы продолжают действовать.",
        "\n\n“Any edit” also removes plain text as soon as it changes. Other group filters remain active."));
    let mut rows = vec![
        vec![active(
            "editMode.off",
            tr(en, "Оставлять правки", "Keep edits"),
            !all && !late,
        )],
        vec![active(
            "editMode.late",
            tr(
                en,
                "Поздние правки со ссылками или медиа",
                "Late edits with links or media",
            ),
            late && !all,
        )],
        vec![active(
            "editMode.all",
            tr(en, "Любая правка", "Any edit"),
            all,
        )],
    ];
    if late && !all {
        rows.push(
            [60, 300, 900, 3600]
                .map(|n| {
                    active(
                        &format!("editDelay.{n}"),
                        &human_duration(n, en),
                        n == seconds,
                    )
                })
                .to_vec(),
        );
        rows.push(vec![button(
            &format!(
                "{} · {}",
                tr(en, "Изменить срок", "Change delay"),
                human_duration(seconds, en)
            ),
            format!("e:{chat}:editDelay"),
        )]);
    }
    if all {
        body.push_str(tr(
            en,
            "\n\nПодсказки о редактировании приостановлены, пока я удаляю все правки.",
            "\n\nEditing tips are paused while every edit is removed.",
        ));
    } else {
        body.push_str(tr(en,
        "\n\n<b>Подсказка автору</b>\nЕсли следом за сообщением участник напишет исправление со звёздочкой, например «*завтра», только он увидит совет изменить исходный текст. Подсказка ничего не удаляет.",
        "\n\n<b>Editing tip</b>\nIf a member follows a message with an asterisk correction such as “*tomorrow”, only they will see a tip about editing. Tips never remove messages."));
        rows.push(vec![active(
            if hints {
                "editHints.off"
            } else {
                "editHints.on"
            },
            if hints {
                tr(en, "Подсказки включены", "Tips on")
            } else {
                tr(en, "Подсказки выключены", "Tips off")
            },
            hints,
        )]);
    }
    rows.push(vec![button(
        tr(en, "‹ Назад", "‹ Back"),
        format!("s:{chat}:delete"),
    )]);
    screen(&body, rows)
}

fn correction(raw: &str) -> bool {
    let body = raw.trim();
    let Some(value) = body.strip_prefix('*').or_else(|| body.strip_suffix('*')) else {
        return false;
    };
    !value.is_empty()
        && value == value.trim()
        && value.chars().count() <= 48
        && value.split_whitespace().count() <= 4
        && value.chars().any(char::is_alphabetic)
        && value
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '-' | ' ' | '\'' | '’'))
}

impl Context<'_> {
    pub(crate) async fn editing_tip(&self) -> anyhow::Result<()> {
        let m = self.message;
        let chat = self.group();
        let uid = self.actor();
        let date = num(&m["date"]);
        let mid = num(&m["message_id"]);
        let reply = &m["reply_to_message"];
        if self.config["editHints"] != true
            || self.config["deleteEdited"] == true
            || self.role != "user"
            || chat >= 0
            || uid <= 0
            || m["sender_chat"].is_object()
            || m["via_bot"].is_object()
            || m["guest_bot_caller_user"].is_object()
            || m["rich_message"].is_object()
            || settings::is_forwarded(m)
            || mid <= 0
            || date <= 0
            || self.now.abs_diff(date) > 120
            || !correction(text(&m["text"]))
            || (reply.is_object() && reply["from"]["id"] != uid)
        {
            return Ok(());
        }
        let key = format!("edit-tip:{chat}:{uid}");
        if self.store.get(&key, self.now)? == true
            || !self.store.recent_text(
                chat,
                uid,
                mid,
                date,
                range_cleanup::topic(m),
                reply["message_id"].as_i64(),
            )?
        {
            return Ok(());
        }
        let live = self
            .api
            .call("getChatMember", json!({"chat_id":chat,"user_id":uid}))
            .await?;
        if live["user"]["id"] != uid || !matches!(text(&live["status"]), "member" | "restricted") {
            return Ok(());
        }
        let note = tr(
            self.config["lang"] == "en",
            "Опечатку можно исправить прямо в сообщении. Откройте его меню и выберите «Изменить».",
            "You can fix a typo in the original message. Open its menu and choose Edit.",
        );
        let result=self.send(note,json!({"ephemeral_message_parameters":{"receiver_user_id":uid},"disable_notification":true})).await;
        let delay = match result {
            Ok(_) => 1800,
            Err(e) => crate::api::retry_after(&e).unwrap_or(60),
        };
        self.store.put(&key, &json!(true), self.now + delay)
    }
}
