//! Local night windows. Weekdays refer to the start of a window, so an
//! interval from Friday evening to Saturday morning belongs to Friday.
use crate::zone::{Edge, Zone};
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

#[derive(Debug, Clone)]
pub struct Window {
    pub start: i64,
    pub end: i64,
    pub zone: Zone,
    pub days: i64,
}

impl Window {
    pub fn new(cfg: &Value) -> Self {
        Self {
            start: time(&cfg["nightStart"], 23 * 3600),
            end: time(&cfg["nightEnd"], 7 * 3600),
            zone: Zone::from(cfg),
            days: days(cfg),
        }
    }

    fn selected(&self, local_day: i64) -> bool {
        // Unix day 0 was Thursday. Monday is bit zero.
        self.days & (1 << (local_day + 3).rem_euclid(7)) != 0
    }

    /// UTC bounds for a selected local day, counted from 1970-01-01.
    /// The end of an overnight interval belongs to the following day.
    pub fn interval(&self, date: i64) -> Option<(i64, i64)> {
        if self.start == self.end || !self.selected(date) {
            return None;
        }
        let midnight = date.checked_mul(DAY)?;
        let a = midnight.checked_add(self.start)?;
        let b = midnight.checked_add(self.end + if self.start > self.end { DAY } else { 0 })?;
        let start = self.zone.resolve(a, Edge::Start)?;
        let end = self.zone.resolve(b, Edge::End)?;
        // A daily interval lying fully inside a spring gap does not exist.
        (start < end).then_some((start, end))
    }

    pub fn active(&self, now: i64) -> bool {
        let day = self.zone.local(now).div_euclid(DAY);
        (day - 1..=day)
            .filter_map(|d| self.interval(d))
            .any(|(a, b)| a <= now && now < b)
    }

    /// The extra week covers a once-a-week window skipped by a clock jump.
    fn upcoming(&self, now: i64) -> impl Iterator<Item = (i64, i64)> + '_ {
        let day = self.zone.local(now).div_euclid(DAY);
        (day - 1..=day + 14)
            .filter_map(|d| self.interval(d))
            .filter(move |&(_, b)| b > now)
    }

    pub fn opening(&self, now: i64) -> Option<i64> {
        self.upcoming(now).next().map(|(start, _)| start.max(now))
    }

    /// The next real transition after now. Merge adjacent or overlapping
    /// periods so the repeated autumn hour cannot trigger phantom notices.
    pub fn next_change(&self, now: i64) -> Option<(i64, bool)> {
        let mut spans = self.upcoming(now);
        let (start, mut end) = spans.next()?;
        if start > now {
            return Some((start, true));
        }
        for (next, finish) in spans {
            if next > end {
                break;
            }
            end = end.max(finish);
        }
        Some((end, false))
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
