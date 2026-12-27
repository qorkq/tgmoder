//! Join/leave controls extend the original switches. Existing groups retain
//! kick-on-entry, a permanent leave ban and the original one-minute window.
use crate::{app::text, permissions::FIELDS};
use serde_json::{Value, json};
use tgmoderator::commands;

const MODE: &str = "joinBlock";
const ACCESS: &str = "joinAccess";
const JOIN: &str = "joinBlockTime";
const LEAVE: &str = "leaveBlockTime";
const QUICK: &str = "quickBlockTime";
const WINDOW: &str = "quickWindow";

pub(crate) fn join(cfg: &Value) -> &'static str {
    match text(&cfg[MODE]) {
        "kick" => "kick",
        "ban" => "ban",
        "mute" => "mute",
        "off" => "off",
        _ if cfg["lockJoin"] == true => "kick",
        _ => "off",
    }
}

pub(crate) fn seconds(cfg: &Value, field: &str) -> i64 {
    let v = cfg[field].as_i64();
    if field == WINDOW {
        return v.filter(|s| (30..=604800).contains(s)).unwrap_or(60);
    }
    v.filter(|s| *s == 0 || (30..=31536000).contains(s))
        .unwrap_or(if field == JOIN { 86400 } else { 0 })
}

pub(crate) fn window(cfg: &Value) -> i64 {
    seconds(cfg, WINDOW)
}
pub(crate) fn join_time(cfg: &Value) -> i64 {
    seconds(cfg, JOIN)
}
pub(crate) fn departure(cfg: &Value, quick: bool) -> Option<(i64, &'static str)> {
    let leave = (cfg["lockLeave"] == true).then(|| seconds(cfg, LEAVE));
    let fast = (quick && cfg["lockRejoin"] == true).then(|| seconds(cfg, QUICK));
    match (leave, fast) {
        (Some(t), Some(q)) if t != 0 && (q == 0 || q > t) => {
            Some((q, "Быстрый выход после вступления"))
        }
        (Some(t), _) => Some((t, "Блокировка после выхода")),
        (None, Some(t)) => Some((t, "Быстрый выход после вступления")),
        _ => None,
    }
}

pub(crate) fn denied(cfg: &Value) -> Vec<&'static str> {
    let keys = cfg[ACCESS].as_array();
    FIELDS
        .iter()
        .filter_map(|(k, _)| keys.is_none_or(|a| a.iter().any(|v| v == k)).then_some(*k))
        .collect()
}

pub(crate) use tgmoderator::settings::human_duration as duration;

fn title(cfg: &Value, part: &str) -> String {
    let en = cfg["lang"] == "en";
    let tr = |ru, eng| if en { eng } else { ru };
    let label = match part {
        MODE => tr("📥 Вход в группу", "📥 Joining"),
        "leaveBlock" => tr("📤 Выход из группы", "📤 Leaving"),
        _ => tr("🔄 Быстрый выход", "🔄 Joining and leaving"),
    };
    let flag = match part {
        MODE => match join(cfg) {
            "mute" => "🔇",
            "kick" => "👞",
            "ban" => "🚷",
            _ => "❌",
        },
        "leaveBlock" if cfg["lockLeave"] == true => "🚷",
        "quickBlock" if cfg["lockRejoin"] == true => "🚷",
        "quickBlock" if cfg["quickClean"] == true => "🧹",
        _ => "❌",
    };
    format!("{label} · {flag}")
}

pub(crate) fn decorate(rows: &mut [Value], group: i64, cfg: &Value) {
    for row in rows {
        for (old, new) in [
            ("lockJoin", MODE),
            ("lockLeave", "leaveBlock"),
            ("lockRejoin", "quickBlock"),
        ] {
            if row[0]["callback_data"] == format!("t:{group}:{old}") {
                *row = json!([{"text":title(cfg,new),"callback_data":format!("s:{group}:{new}")}]);
            }
        }
    }
}

pub(crate) fn render(group: i64, cfg: &Value, page: &str) -> Option<Value> {
    let en = cfg["lang"] == "en";
    let tr = |ru, eng| if en { eng } else { ru };
    let btn = |op: &str, key: &str, label: &str| json!({"text":label,"callback_data":format!("{op}:{group}:{key}")});
    let go = |key: &str, label: &str| btn("s", key, label);
    let set = |key: &str, label: &str, active: bool| {
        btn(
            "t",
            key,
            &format!("{}{label}", if active { "✓ " } else { "" }),
        )
    };
    let mut rows: Vec<Vec<Value>> = vec![];
    let mut back = "block";
    let time = |key: &str, name: &str| {
        go(
            key,
            &format!("⏱ {name} · {}", duration(seconds(cfg, key), en)),
        )
    };
    let body = match page {
        MODE => {
            let active = join(cfg);
            rows.push(vec![
                set(
                    "joinBlock.off",
                    tr("❌ Выключить", "❌ Off"),
                    active == "off",
                ),
                set(
                    "joinBlock.kick",
                    tr("👞 Исключить", "👞 Kick"),
                    active == "kick",
                ),
            ]);
            rows.push(vec![
                set("joinBlock.ban", tr("🚷 Бан", "🚷 Ban"), active == "ban"),
                set("joinBlock.mute", tr("🔇 Мут", "🔇 Mute"), active == "mute"),
            ]);
            if matches!(active, "ban" | "mute") {
                rows.push(vec![time(JOIN, tr("Срок", "Duration"))]);
            }
            if active == "mute" {
                rows.push(vec![go(ACCESS, tr("🕹 Разрешения", "🕹 Permissions"))]);
            }
            format!(
                "<b>{}</b>\n\n{}",
                title(cfg, page),
                tr(
                    "Исключение и бан закрывают вход по заявкам. При прямом вступлении бот исключит или заблокирует участника.\n\nМут оставляет вход открытым. Укажите срок и выберите, что запретить новичкам после проверки. Например, на сутки можно отключить только отправку фото и видео.",
                    "Kick and ban decline requests and remove new arrivals.\n\nMute keeps the group open. Choose the duration and what to restrict after verification, such as photos and videos for the first day."
                )
            )
        }
        "leaveBlock" | "quickBlock" => {
            let quick = page == "quickBlock";
            let active = cfg[if quick { "lockRejoin" } else { "lockLeave" }] == true;
            rows.push(vec![
                set(
                    &format!("{page}.off"),
                    if quick {
                        tr("Без бана", "No ban")
                    } else {
                        tr("❌ Выключить", "❌ Off")
                    },
                    !active,
                ),
                set(&format!("{page}.on"), tr("🚷 Бан", "🚷 Ban"), active),
            ]);
            if quick {
                let clean = cfg["quickClean"] == true;
                rows.push(vec![set(
                    if clean {
                        "quickClean.off"
                    } else {
                        "quickClean.on"
                    },
                    tr(
                        "Убрать приветствие и события входа и выхода",
                        "Remove welcome and join/leave messages",
                    ),
                    clean,
                )]);
                rows.push(vec![time(WINDOW, tr("После входа", "After joining"))]);
            }
            rows.push(vec![time(
                if quick { QUICK } else { LEAVE },
                tr("Срок бана", "Ban duration"),
            )]);
            let about = if quick {
                tr(
                    "Если новичок сам выйдет вскоре после вступления, я могу убрать его приветствие и служебные сообщения. В таком случае публичного прощания не будет. Сохраняю общие объявления о входе нескольких людей.\n\nБан включается отдельно. При двух правилах выхода действует более долгий срок.",
                    "When someone leaves soon after joining, I can remove their welcome and service messages and skip the public goodbye. A join message covering multiple people stays in the chat.\n\nBans are optional. If both leave rules apply, the longer ban wins.",
                )
            } else {
                tr(
                    "Запретить повторный вход тому, кто сам покинул группу. Исключения администратором и действующие баны не меняются.",
                    "Prevent voluntary leavers from returning. Kicks and existing bans are unaffected.",
                )
            };
            format!("<b>{}</b>\n\n{about}", title(cfg, page))
        }
        ACCESS => {
            back = MODE;
            let fields = denied(cfg);
            rows.push(vec![
                set(
                    "joinAccess.all",
                    tr("🔇 Запретить всё", "🔇 Block all"),
                    fields.len() == FIELDS.len(),
                ),
                set(
                    "joinAccess.visual",
                    tr("📷 Без фото и видео", "📷 No photos or videos"),
                    fields == ["can_send_photos", "can_send_videos"],
                ),
            ]);
            let labels = [
                "Text",
                "Photos",
                "Videos",
                "Stickers and GIFs",
                "Audio",
                "Voice messages",
                "Files",
                "Video messages",
                "Polls",
                "Reactions",
                "Link previews",
                "Edit own tag",
            ];
            for (i, (field, name)) in FIELDS.iter().enumerate() {
                let blocked = fields.contains(field);
                let label = if en { labels[i] } else { name };
                rows.push(vec![btn(
                    "t",
                    &format!("joinAccess.{i}.{}", if blocked { "allow" } else { "deny" }),
                    &format!("{} {label}", if blocked { "❌" } else { "✅" }),
                )]);
            }
            tr("<b>🕹 Разрешения новичков</b>\n\n❌ Запрещено на время мута.\n✅ Доступно, если разрешено в группе.\n\nОграничения применяются к следующим вступившим. Индивидуальные запреты администраторов сохраняются.",
               "<b>🕹 New member permissions</b>\n\n❌ Disabled during the mute.\n✅ Allowed if the group permits it.\n\nChanges apply to future arrivals. Individual restrictions by admins remain in place.").to_owned()
        }
        JOIN | LEAVE | QUICK | WINDOW => {
            back = parent(page)?;
            let current = seconds(cfg, page);
            let options: &[i64] = if page == WINDOW {
                &[30, 60, 120, 300, 600, 1800, 3600, 86400]
            } else {
                &[300, 900, 3600, 21600, 43200, 86400, 604800, 2592000]
            };
            for pair in options.chunks(2) {
                rows.push(
                    pair.iter()
                        .map(|t| set(&format!("{page}.{t}"), &duration(*t, en), *t == current))
                        .collect(),
                );
            }
            if page != WINDOW {
                rows.push(vec![set(
                    &format!("{page}.0"),
                    &duration(0, en),
                    current == 0,
                )]);
            }
            rows.push(vec![btn(
                "e",
                page,
                tr("✏️ Указать время", "✏️ Set duration"),
            )]);
            let header = if page == WINDOW {
                tr("Период после входа", "Time after joining")
            } else {
                tr("Срок ограничения", "Restriction duration")
            };
            format!("<b>⏱ {header}</b>\n\n{}", duration(current, en))
        }
        _ => return None,
    };
    rows.push(vec![go(back, tr("🔙 Назад", "🔙 Back"))]);
    Some(json!({"text":body,"parse_mode":"HTML","reply_markup":{"inline_keyboard":rows}}))
}

fn parent(key: &str) -> Option<&'static str> {
    match key {
        JOIN => Some(MODE),
        LEAVE => Some("leaveBlock"),
        QUICK | WINDOW => Some("quickBlock"),
        _ => None,
    }
}

pub(crate) fn prompt(key: &str) -> Option<String> {
    parent(key)?;
    Some(if key==WINDOW{"Укажите период после входа от 30 секунд до 7 дней, например 5м. Для отмены — /cancel."}else{
        "Укажите срок от 30 секунд до 365 дней, например 1д 6ч. Для бессрочного ограничения отправьте 0. Для отмены — /cancel."
    }.into())
}

pub(crate) fn handles(key: &str) -> bool {
    let part = key.split('.').next().unwrap_or_default();
    matches!(
        part,
        MODE | ACCESS | "leaveBlock" | "quickBlock" | "quickClean" | JOIN | LEAVE | QUICK | WINDOW
    )
}

pub(crate) fn change(
    cfg: &Value,
    key: &str,
    input: Option<&str>,
) -> Result<(Value, String), String> {
    let (part, op) = key.split_once('.').unwrap_or((key, ""));
    let mut next = cfg.clone();
    let wrong = "Кнопка устарела. Снова откройте «Блокировки».";
    if let Some(back) = parent(part) {
        let v = match (input, op) {
            (Some(s), "") => commands::duration_seconds(s),
            (None, x) => x
                .parse::<i64>()
                .ok()
                .filter(|v| *v == 0 || (30..=31536000).contains(v)),
            _ => None,
        }
        .ok_or("Укажите срок от 30 секунд до 365 дней или 0 для бессрочного ограничения.")?;
        if part == WINDOW && !(30..=604800).contains(&v) {
            return Err("Период быстрого выхода должен составлять от 30 секунд до 7 дней.".into());
        }
        next[part] = json!(v);
        return Ok((next, back.to_owned()));
    }
    if input.is_some() {
        return Err(wrong.into());
    }
    match part {
        MODE if matches!(op, "off" | "kick" | "ban" | "mute") => {
            next[MODE] = json!(op);
            next["lockJoin"] = json!(matches!(op, "kick" | "ban"));
        }
        "quickClean" if matches!(op, "on" | "off") => {
            next[part] = json!(op == "on");
            return Ok((next, "quickBlock".into()));
        }
        "leaveBlock" | "quickBlock" if matches!(op, "on" | "off") => {
            next[if part == "leaveBlock" {
                "lockLeave"
            } else {
                "lockRejoin"
            }] = json!(op == "on");
        }
        ACCESS if join(cfg) == "mute" => {
            let mut fields = denied(cfg);
            match op {
                "all" => fields = FIELDS.iter().map(|(k, _)| *k).collect(),
                "visual" => fields = vec!["can_send_photos", "can_send_videos"],
                _ => {
                    let (i, action) = op.split_once('.').ok_or(wrong)?;
                    let (name, _) = FIELDS
                        .get(i.parse::<usize>().map_err(|_| wrong)?)
                        .ok_or(wrong)?;
                    match action {
                        "allow" => fields.retain(|v| v != name),
                        "deny" if !fields.contains(name) => fields.push(name),
                        "deny" => {}
                        _ => return Err(wrong.into()),
                    }
                }
            }
            if fields.is_empty() {
                return Err(
                    "Выберите хотя бы одно ограничение или выключите мут при входе.".into(),
                );
            }
            next[ACCESS] = json!(fields);
        }
        _ => return Err(wrong.into()),
    }
    Ok((next, part.to_owned()))
}
