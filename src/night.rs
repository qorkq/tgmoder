//! Local night windows. Weekdays refer to the start of a window, so an
//! interval from Friday evening to Saturday morning belongs to Friday.
use serde_json::Value;

pub const ALL: i64 = 0b111_1111;
const DAY: i64 = 86_400;

pub fn days(cfg: &Value) -> i64 {
    cfg["nightDays"]
        .as_i64()
        .filter(|d| (1..=ALL).contains(d))
        .unwrap_or(ALL)
}

fn time(value: &Value, fallback: i64) -> i64 {
    let parse = || {
        let (h, m) = value.as_str()?.split_once(':')?;
        let (h, m) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?);
        (h < 24 && m < 60).then_some((i64::from(h) * 60 + i64::from(m)) * 60)
    };
    parse().unwrap_or(fallback)
}

#[derive(Debug, Clone, Copy)]
pub struct Window {
    pub start: i64,
    pub end: i64,
    pub zone: i64,
    pub days: i64,
}

impl Window {
    pub fn new(cfg: &Value) -> Self {
        Self {
            start: time(&cfg["nightStart"], 23 * 3600),
            end: time(&cfg["nightEnd"], 7 * 3600),
            zone: cfg["timezone"].as_i64().unwrap_or(3).clamp(-12, 14) * 3600,
            days: days(cfg),
        }
    }

    fn selected(self, local_day: i64) -> bool {
        // 1970-01-01 was Thursday. Monday is bit zero.
        self.days & (1 << (local_day + 3).rem_euclid(7)) != 0
    }

    pub fn active(self, now: i64) -> bool {
        let local = now.saturating_add(self.zone);
        let day = local.div_euclid(DAY);
        let t = local.rem_euclid(DAY);
        if self.start <= self.end {
            self.start <= t && t < self.end && self.selected(day)
        } else if t >= self.start {
            self.selected(day)
        } else {
            t < self.end && self.selected(day - 1)
        }
    }

    /// The next transition strictly after `now`, in UTC. The flag is true
    /// for an opening boundary and false for an ending boundary.
    pub fn next_change(self, now: i64) -> Option<(i64, bool)> {
        if self.start == self.end {
            return None;
        }
        let local = now.checked_add(self.zone)?;
        let day = local.div_euclid(DAY);
        for date in day - 1..=day + 7 {
            if !self.selected(date) {
                continue;
            }
            let midnight = date.checked_mul(DAY)?.checked_sub(self.zone)?;
            let start = midnight.checked_add(self.start)?;
            let end =
                midnight.checked_add(self.end + if self.start > self.end { DAY } else { 0 })?;
            if start > now {
                return Some((start, true));
            }
            if end > now {
                return Some((end, false));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_overnight_window_uses_the_previous_local_day_after_midnight() {
        let friday = DAY;
        let night = Window::new(&json!({"nightDays":16,"timezone":3}));
        let start = friday + 20 * 3600;
        let end = friday + DAY + 4 * 3600;
        assert!(!night.active(start - 1));
        assert_eq!(night.next_change(start - 1), Some((start, true)));
        assert!(night.active(start));
        assert_eq!(night.next_change(start), Some((end, false)));
        assert!(night.active(end - 1));
        assert!(!night.active(end));
        assert_eq!(night.next_change(end), Some((start + 7 * DAY, true)));
        assert!(!night.active(start + DAY));
        assert!(!night.active(start - DAY));
    }

    #[test]
    fn schedule_and_filter_agree_across_zones_and_calendar_boundaries() {
        for (start, end) in [
            ("23:59", "00:01"),
            ("00:00", "10:00"),
            ("21:15", "00:00"),
            ("09:00", "23:55"),
        ] {
            for zone in [-12, -3, 0, 3, 14] {
                for mask in [1, 64, 31, 96, 85, ALL] {
                    let n = Window::new(
                        &json!({"nightStart":start,"nightEnd":end,"timezone":zone,"nightDays":mask}),
                    );
                    let mut now = -3 * DAY;
                    for _ in 0..18 {
                        let (at, turn_on) = n.next_change(now).unwrap();
                        assert!(at > now && at <= now + 7 * DAY);
                        assert_eq!(n.active(now), !turn_on);
                        assert_eq!(n.active(at - 1), !turn_on);
                        assert_eq!(n.active(at), turn_on);
                        now = at;
                    }
                }
            }
        }
        let old = Window::new(&json!({"nightStart":"12:30","nightEnd":"12:30","nightDays":0}));
        assert!(!old.active(3600));
        assert_eq!(old.next_change(3600), None);
        assert_eq!(old.days, ALL);
    }
}
