//! Only public configuration is ever returned to Telegram. Provider secrets
//! stay in the service environment and are used for server-side verification.
use reqwest::Url;

pub fn web_url() -> Option<Url> {
    let mut url = Url::parse(std::env::var("TG_WEB_URL").ok()?.trim()).ok()?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Some(url)
}

pub fn missing(mode: &str) -> Option<String> {
    let (vendor, prefix) = match mode {
        "recaptcha" => ("Google reCAPTCHA", "RECAPTCHA"),
        "turnstile" => ("Cloudflare Turnstile", "TURNSTILE"),
        "hcaptcha" => ("hCaptcha", "HCAPTCHA"),
        _ => return None,
    };
    if web_url().is_none()
        || ["SITE_KEY", "SECRET"].iter().any(|part| {
            std::env::var(format!("{prefix}_{part}")).map_or(true, |v| v.trim().is_empty())
        })
    {
        Some(format!(
            "Для {vendor} нужны HTTPS и ключи провайдера на сервере. Пока доступна проверка по вопросу или примеру."
        ))
    } else {
        None
    }
}
