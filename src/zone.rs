//! Group-local time. Only an IANA zone identifier or a fixed UTC offset is
//! stored. Telegram coordinates and search terms never enter the database.
use crate::city_key::normalized;
use flate2::read::GzDecoder;
use jiff::{
    Timestamp,
    tz::{AmbiguousOffset, TimeZone},
};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::LazyLock;
use tzf_rs::EmbeddedFinder;

static CITIES: LazyLock<String> = LazyLock::new(|| {
    let mut index = String::new();
    GzDecoder::new(&include_bytes!("../data/cities.tsv.gz")[..])
        .read_to_string(&mut index)
        .expect("bundled GeoNames index");
    index
});
static NAMES: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    CITIES
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect()
});
static FINDER: LazyLock<EmbeddedFinder> = LazyLock::new(EmbeddedFinder::new);

#[derive(Clone, Debug)]
pub struct Zone(Kind);
#[derive(Clone, Debug)]
enum Kind {
    Fixed(i64),
    Region(TimeZone),
}

#[derive(Clone, Copy)]
pub enum Edge {
    Start,
    End,
}

impl From<i64> for Zone {
    fn from(hours: i64) -> Self {
        Self(Kind::Fixed(hours.clamp(-12, 14) * 3600))
    }
}

impl From<&Value> for Zone {
    fn from(cfg: &Value) -> Self {
        if let Some(zone) = cfg["timezoneName"].as_str().and_then(Self::named) {
            return zone;
        }
        if let Some(minutes) = cfg["timezoneMinutes"]
            .as_i64()
            .filter(|v| (-720..=840).contains(v))
        {
            return Self(Kind::Fixed(minutes * 60));
        }
        cfg["timezone"].as_i64().unwrap_or(3).into()
    }
}

impl Zone {
    pub fn named(name: &str) -> Option<Self> {
        if !name.contains('/')
            || name.len() > 64
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'_' | b'+' | b'-'))
        {
            return None;
        }
        let zone = TimeZone::get(name).ok()?;
        zone.iana_name()?;
        Some(Self(Kind::Region(zone)))
    }

    pub fn id(&self) -> Option<&str> {
        match &self.0 {
            Kind::Region(zone) => zone.iana_name(),
            _ => None,
        }
    }

    pub fn signature(&self) -> Value {
        match &self.0 {
            Kind::Fixed(seconds) => json!(seconds),
            Kind::Region(zone) => json!(zone.iana_name()),
        }
    }

    pub fn offset(&self, at: i64) -> i64 {
        match &self.0 {
            Kind::Fixed(seconds) => *seconds,
            Kind::Region(zone) => Timestamp::from_second(at)
                .map(|t| i64::from(zone.to_offset(t).seconds()))
                .unwrap_or(0),
        }
    }

    pub fn local(&self, at: i64) -> i64 {
        at.saturating_add(self.offset(at))
    }

    pub fn format(&self, at: i64, pattern: &str) -> String {
        chrono::DateTime::from_timestamp(self.local(at), 0)
            .map(|t| t.format(pattern).to_string())
            .unwrap_or_default()
    }

    pub fn label(&self, at: i64) -> String {
        let seconds = self.offset(at);
        let sign = if seconds < 0 { "−" } else { "+" };
        let hh = seconds.abs() / 3600;
        let mm = seconds.abs() / 60 % 60;
        let mut utc = format!("UTC{sign}{hh}");
        if mm != 0 {
            utc.push_str(&format!(":{mm:02}"));
        }
        self.id()
            .map(|name| format!("{name} · {utc}"))
            .unwrap_or(utc)
    }

    /// Collapse skipped wall times onto the first valid instant. On a
    /// repeated hour use the first occurrence to start and the last to end,
    /// so the same window cannot close and then reopen during the fold.
    pub fn resolve(&self, wall: i64, edge: Edge) -> Option<i64> {
        let zone = match &self.0 {
            Kind::Fixed(seconds) => return wall.checked_sub(*seconds),
            Kind::Region(z) => z,
        };
        let dt = TimeZone::UTC.to_datetime(Timestamp::from_second(wall).ok()?);
        let t = zone.to_ambiguous_timestamp(dt);
        let answer = match t.offset() {
            AmbiguousOffset::Gap { .. } => zone.following(t.earlier().ok()?).next()?.timestamp(),
            AmbiguousOffset::Fold { .. } if matches!(edge, Edge::End) => t.later().ok()?,
            _ => t.earlier().ok()?,
        };
        Some(answer.as_second())
    }

    pub fn apply(&self, cfg: &Value) -> Value {
        let mut next = cfg.clone();
        let fields = next.as_object_mut().expect("group config is an object");
        fields.remove("timezoneName");
        fields.remove("timezoneMinutes");
        match &self.0 {
            Kind::Region(z) => {
                fields.insert("timezoneName".into(), json!(z.iana_name()));
                // Provide a useful fallback for older versions.
                fields.insert(
                    "timezone".into(),
                    json!(self.offset(chrono::Utc::now().timestamp()) / 3600),
                );
            }
            Kind::Fixed(seconds) => {
                fields.insert("timezone".into(), json!(seconds / 3600));
                if seconds % 3600 != 0 {
                    fields.insert("timezoneMinutes".into(), json!(seconds / 60));
                }
            }
        }
        next
    }

    pub fn at_point(location: &Value) -> Option<Self> {
        let lat = location["latitude"].as_f64()?;
        let lon = location["longitude"].as_f64()?;
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return None;
        }
        Self::named(FINDER.get_tz_name(lon, lat))
    }
}

fn fixed(raw: &str) -> Option<Zone> {
    let v = raw.to_ascii_uppercase().replace('−', "-");
    if matches!(v.as_str(), "UTC" | "GMT" | "Z") {
        return Some(0.into());
    }
    let s = v
        .strip_prefix("UTC")
        .or_else(|| v.strip_prefix("GMT"))
        .unwrap_or(&v)
        .trim();
    let sign = if s.starts_with('-') { -1 } else { 1 };
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (h, m) = digits.split_once(':').unwrap_or((digits, "00"));
    if !(1..=2).contains(&h.len())
        || m.len() != 2
        || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let minutes = m.parse::<i64>().ok()?;
    if minutes >= 60 {
        return None;
    }
    let total = sign * (h.parse::<i64>().ok()? * 60 + minutes);
    (-720..=840)
        .contains(&total)
        .then_some(Zone(Kind::Fixed(total * 60)))
}

/// Resolve local, ASCII and Cyrillic names without sending location data to a
/// geocoder. Keep alternatives for cities that span several time zones.
pub fn lookup(raw: &str) -> Vec<Zone> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 200 {
        return vec![];
    }
    if let Some(zone) = fixed(raw).or_else(|| Zone::named(raw)) {
        return vec![zone];
    }
    if raw.contains(['/', ':']) || !raw.chars().any(char::is_alphabetic) {
        return vec![];
    }
    let name = normalized(raw);
    let alias = match name.as_str() {
        "мск" | "спб" | "питер" | "msk" | "spb" => Some("Europe/Moscow"),
        "нск" => Some("Asia/Novosibirsk"),
        "екб" => Some("Asia/Yekaterinburg"),
        "ньюйорк" | "nyc" | "newyork" => Some("America/New_York"),
        "киев" | "київ" | "kiev" => Some("Europe/Kyiv"),
        "лосанджелес" => Some("America/Los_Angeles"),
        _ => None,
    };
    if let Some(zone) = alias.and_then(Zone::named) {
        return vec![zone];
    }
    let Ok(index) = NAMES.binary_search_by_key(&name.as_str(), |row| row.0) else {
        return Vec::new();
    };
    NAMES[index].1.split(' ').filter_map(Zone::named).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn unix(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_second()
    }

    #[test]
    fn resolves_real_locations_and_unambiguous_names_offline() {
        assert!(NAMES.len() > 30000);
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0));
        for (city, name) in [
            ("Екатеринбург", "Asia/Yekaterinburg"),
            ("KATHMANDU", "Asia/Kathmandu"),
            ("Санкт-Петербург", "Europe/Moscow"),
            ("Ташкент", "Asia/Tashkent"),
            ("Минск", "Europe/Minsk"),
            ("Europe/rome", "Europe/Rome"),
        ] {
            let places = lookup(city);
            assert_eq!(places.len(), 1, "{city}");
            assert_eq!(places[0].id(), Some(name));
        }
        assert!(
            lookup("Москва")
                .iter()
                .any(|z| z.id() == Some("Europe/Moscow"))
        );
        assert!(lookup("Springfield").len() > 1);
        let zone = Zone::at_point(&json!({"latitude":55.75,"longitude":37.62})).unwrap();
        assert_eq!(zone.id(), Some("Europe/Moscow"));
        assert!(Zone::at_point(&json!({"latitude":155.0,"longitude":31})).is_none());
        for v in [
            "",
            "UTC+14:30",
            "UTC−12:01",
            "+1:60",
            "--3",
            "/etc/passwd",
            "Europe/../London",
            "Etc/Unknown",
            "<x>",
            "999",
            "13:1",
        ] {
            assert!(lookup(v).is_empty(), "{v}");
        }
    }

    #[test]
    fn changing_zone_preserves_other_settings_and_clears_old_ids() {
        let cfg = json!({"name":"Example","timezone":2});
        let cfg = lookup("UTC−03:30")[0].apply(&cfg);
        assert_eq!(Zone::from(&cfg).local(0), -12600);
        let cfg = lookup("Asia/Kathmandu")[0].apply(&cfg);
        assert_eq!(
            Zone::from(&cfg).label(1750000000),
            "Asia/Kathmandu · UTC+5:45"
        );
        assert!(cfg["timezoneMinutes"].is_null());
        let cfg = lookup("+3")[0].apply(&cfg);
        assert_eq!(cfg, json!({"name":"Example","timezone":3}));
        assert_eq!(Zone::from(&cfg).format(0, "%H:%M"), "03:00");
    }

    #[test]
    fn skipped_and_repeated_local_times_have_explicit_boundaries() {
        let berlin = Zone::named("Europe/Berlin").unwrap();
        let gap = unix("2026-03-29T02:25:00Z");
        let fold = unix("2026-10-25T02:25:00Z");
        for edge in [Edge::Start, Edge::End] {
            assert_eq!(
                berlin.resolve(gap, edge),
                Some(unix("2026-03-29T01:00:00Z"))
            );
        }
        assert_eq!(
            berlin.resolve(fold, Edge::Start),
            Some(unix("2026-10-25T00:25:00Z"))
        );
        assert_eq!(
            berlin.resolve(fold, Edge::End),
            Some(unix("2026-10-25T01:25:00Z"))
        );
    }
}
