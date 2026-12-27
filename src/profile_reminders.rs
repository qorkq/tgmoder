//! Soft profile checks explain how to comply without changing membership,
//! consuming warnings or exposing profile details to the rest of the group.
use crate::{
    app::{Context, num, text},
    moderation::escape,
    subscriptions,
};
use anyhow::Result;
use serde_json::{Value, json};

impl Context<'_> {
    pub(crate) async fn profile_reminder(&self, hit: &Value) -> Result<()> {
        if hit["silent"] == true || self.actor() <= 0 || self.group() >= 0 {
            return Ok(());
        }
        let rule = text(&hit["rule"]);
        let key = format!("reminder:{}:{}:{rule}", self.group(), self.actor());
        if self.store.get(&key, self.now)? == true {
            return Ok(());
        }
        let tr = |ru, en| if self.config["lang"] == "en" { en } else { ru };
        let mut rows = vec![];
        let instruction=match rule {
            "checks"=>tr("Откройте настройки Telegram и задайте публичное имя пользователя (@имя).","Set a public @username in Telegram settings.").to_owned(),
            "surname"=>tr("В профиле Telegram заполните поле «Фамилия».","Fill in the Last name field in your Telegram profile.").to_owned(),
            "avatar"=>tr("Добавьте фото профиля. Если оно уже есть, проверьте, кому оно видно в настройках приватности.","Add a profile photo. If you already have one, check who can see it in your privacy settings.").to_owned(),
            "spamName"=>tr("Проверьте имя и фамилию в профиле. Уберите из них слова, запрещённые в этой группе.","Check your profile name and remove any words the group disallows.").to_owned(),
            "nameFilter"=>tr("Измените написание имени или фамилии в профиле. В группе есть требования к используемым буквам.","Please edit your profile name. The group has rules for the characters used in names.").to_owned(),
            "subscription"=>{
                let mut s=if self.config["subscriptionAny"]==true {
                    tr("Подпишитесь хотя бы на один из обязательных каналов или чатов.","Join at least one of the required channels or groups.")
                }else{tr("Подпишитесь на обязательные каналы и группы.","Join the required channels and groups.")}.to_owned();
                rows=self.public_subscriptions().await;
                if rows.len()<subscriptions::ids(self.config).len(){
                    s.push_str(tr(" Ссылки на закрытые чаты есть у администраторов."," Ask an administrator for links to private chats."));
                }
                s
            }
            "entryInvites"=>{
                let Some(progress)=self.invite_instruction()? else {return Ok(());};
                progress
            }
            "checkInvite"=>{
                let count=num(&self.store.member(self.group(),self.actor())?["invited"]);
                let need=num(&self.config["inviteCount"]).max(1);
                if count>=need {return Ok(());}
                format!("{} · {count}/{need}\n{}",tr("Приглашено","Invited"),tr("Добавьте участников в эту группу через меню Telegram.","Add members to this group using Telegram's menu."))
            }
            _=>return Ok(()),
        };
        let title = tr(
            "💡 Как выполнить правило группы",
            "💡 How to follow the group rule",
        );
        let mut body = format!("<b>{title}</b>\n\n{instruction}");
        // Custom reasons may contain moderator-authored context. Never include
        // the actual text or word lists that triggered the check.
        let reason = text(&hit["reason"]);
        if !reason.is_empty()
            && self.config["penalties"].as_object().is_some_and(|p| {
                p.iter().any(|(k, v)| {
                    (k == rule || k.split_once(':').is_some_and(|(key, _)| key == rule))
                        && v["reason"] == reason
                })
            })
        {
            body.push_str(&format!("\n\n{}", escape(reason)));
        }
        let mut extra = json!({"parse_mode":"HTML","ephemeral_message_parameters":{"receiver_user_id":self.actor()},
            "link_preview_options":{"is_disabled":true}});
        if !rows.is_empty() {
            extra["reply_markup"] = json!({"inline_keyboard":rows});
        }
        // Never retry as a public group message. A failed reminder must not
        // suppress a captcha, a welcome or a pending moderation action.
        let delay = match self.send(&body, extra).await {
            Ok(_) => 300,
            Err(error) => crate::api::retry_after(&error).unwrap_or(30),
        };
        self.store.put(&key, &json!(true), self.now + delay)?;
        Ok(())
    }
}
