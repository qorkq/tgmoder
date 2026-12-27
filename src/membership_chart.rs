//! Render a chart locally. Never interpolate a head count across missed samples.
use crate::app::num;
use ab_glyph::{Font, FontArc, ScaleFont, point};
use anyhow::{Context, Result, ensure};
use chrono::DateTime;
use serde_json::Value;
use std::path::Path;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

const WIDTH: usize = 1200;
const HEIGHT: usize = 850;
const LEFT: f32 = 151.;
const RIGHT: f32 = 1110.;
const INK: u32 = 0xf0f6ff;
const MUTED: u32 = 0xa2b4cb;
const GREEN: u32 = 0x54dcaf;
const RED: u32 = 0xff8a82;
const BLUE: u32 = 0x62bbff;
const GRID: u32 = 0x293d54;

struct Day {
    label: String,
    joins: i64,
    leaves: i64,
    total: Option<i64>,
    balance: i64,
}

pub(crate) struct Series {
    days: Vec<Day>,
    use_totals: bool,
}

impl Series {
    pub fn new(events: &[Value], samples: &[(i64, i64)], now: i64, length: usize) -> Self {
        let mut days = Vec::with_capacity(length);
        let mut balance = 0;
        for offset in (0..length).rev() {
            let day = now.div_euclid(86400) - offset as i64;
            let Some(date) = DateTime::from_timestamp(day * 86400, 0) else {
                continue;
            };
            let key = date.format("%Y-%m-%d").to_string();
            let event = events
                .iter()
                .find(|e| e["day"] == key)
                .unwrap_or(&Value::Null);
            let joins = num(&event["joins"]).max(0);
            let leaves = num(&event["leaves"]).max(0);
            balance += joins - leaves;
            days.push(Day {
                label: date.format("%d.%m").to_string(),
                joins,
                leaves,
                balance,
                total: samples.iter().find(|s| s.0 == day).map(|s| s.1),
            });
        }
        let use_totals = days.iter().filter(|d| d.total.is_some()).count() >= 2;
        Self { days, use_totals }
    }

    fn value(&self, day: &Day) -> Option<i64> {
        if self.use_totals {
            day.total
        } else {
            Some(day.balance)
        }
    }

    fn range(&self) -> (i64, i64) {
        let mut values = self.days.iter().filter_map(|d| self.value(d));
        let first = values.next().unwrap_or(0);
        let (mut low, mut high) = values.fold((first, first), |(a, b), v| (a.min(v), b.max(v)));
        if !self.use_totals {
            low = low.min(0);
            high = high.max(0);
        }
        if low == high {
            low -= 1;
            high += 1;
        }
        if (high - low) % 2 == 1 {
            high += 1;
        }
        (low, high)
    }
}

fn fonts() -> Result<[FontArc; 2]> {
    let linux = "/usr/share/fonts/truetype/dejavu";
    let mac = "/System/Library/Fonts/Supplemental";
    for (directory, names) in [
        (linux, ["DejaVuSans.ttf", "DejaVuSans-Bold.ttf"]),
        (mac, ["Arial.ttf", "Arial Bold.ttf"]),
    ] {
        let directory = Path::new(directory);
        if names.iter().all(|n| directory.join(n).is_file()) {
            let load = |name: &str| -> Result<FontArc> {
                Ok(FontArc::try_from_vec(std::fs::read(directory.join(name))?)?)
            };
            return Ok([load(names[0])?, load(names[1])?]);
        }
    }
    anyhow::bail!("Не найден шрифт DejaVu Sans или Arial.")
}

fn paint(rgb: u32) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255);
    paint
}

struct Canvas {
    image: Pixmap,
    fonts: [FontArc; 2],
}

impl Canvas {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        if let Some(rect) = Rect::from_xywh(x, y, w, h) {
            self.image
                .fill_rect(rect, &paint(color), Transform::identity(), None);
        }
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, color: u32) {
        let circle = PathBuilder::from_circle(x, y, r).unwrap();
        self.image.fill_path(
            &circle,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32)) {
        let mut line = PathBuilder::new();
        line.move_to(a.0, a.1);
        line.line_to(b.0, b.1);
        self.image.stroke_path(
            &line.finish().unwrap(),
            &paint(BLUE),
            &Stroke {
                width: 5.,
                line_join: LineJoin::Round,
                line_cap: LineCap::Round,
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }

    // Negative size selects the heavier face. Align 0, 0.5 or 1 to an anchor.
    fn label(&mut self, s: &str, x: f32, y: f32, size: f32, align: f32, color: u32) {
        let font = &self.fonts[usize::from(size < 0.)];
        let size = size.abs();
        let scaled = font.as_scaled(size);
        let width: f32 = s.chars().map(|c| scaled.h_advance(font.glyph_id(c))).sum();
        let mut pen = x - width * align;
        let rgb = color.to_be_bytes();
        let pixels = self.image.data_mut();
        for ch in s.chars() {
            let id = font.glyph_id(ch);
            let glyph = id.with_scale_and_position(size, point(pen, y));
            pen += scaled.h_advance(id);
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|i, j, coverage| {
                    let col = (bounds.min.x as i32 + i as i32) as usize;
                    let row = (bounds.min.y as i32 + j as i32) as usize;
                    if col >= WIDTH || row >= HEIGHT {
                        return;
                    }
                    let start = (row * WIDTH + col) * 4;
                    for (dst, src) in pixels[start..start + 3].iter_mut().zip(&rgb[1..]) {
                        *dst = (*dst as f32 + (*src as f32 - *dst as f32) * coverage).round() as u8;
                    }
                });
            }
        }
    }
}

pub(crate) fn draw(series: &Series) -> Result<Vec<u8>> {
    render(series, fonts()?)
}

fn render(series: &Series, fonts: [FontArc; 2]) -> Result<Vec<u8>> {
    let days = &series.days;
    let n = days.len();
    ensure!((2..=30).contains(&n), "Некорректный диапазон");
    let last = &days[n - 1];
    let mut c = Canvas {
        image: Pixmap::new(WIDTH as u32, HEIGHT as u32)
            .context("Недостаточно памяти для графика.")?,
        fonts,
    };
    c.image.fill(Color::from_rgba8(16, 29, 46, 255));
    c.label("Динамика группы", 48., 74., -52., 0., INK);
    c.label(
        &format!("{} – {}   ·   UTC", days[0].label, last.label),
        1152.,
        72.,
        34.,
        1.,
        MUTED,
    );
    let joined: i64 = days.iter().map(|d| d.joins).sum();
    let left: i64 = days.iter().map(|d| d.leaves).sum();
    let total = last
        .total
        .map(|v| v.to_string())
        .unwrap_or_else(|| "—".into());
    for (x, name, value, color) in [
        (48., "Участников", total, INK),
        (353., "Вошли", joined.to_string(), GREEN),
        (626., "Вышли", left.to_string(), RED),
        (902., "Прирост", format!("{:+}", last.balance), INK),
    ] {
        c.label(name, x, 140., 33., 0., MUTED);
        c.label(&value, x, 200., -55., 0., color);
    }
    c.rect(48., 233., 1104., 2., GRID);
    let title = if series.use_totals {
        "Численность по дням"
    } else {
        "Прирост с начала периода"
    };
    c.label(title, 48., 290., -36., 0., INK);
    let (low, high) = series.range();
    let x = |i: usize| LEFT + (RIGHT - LEFT) * i as f32 / (n - 1) as f32;
    let y = |v: i64| 485. - (v - low) as f32 / (high - low) as f32 * 149.;
    for value in [low, low + (high - low) / 2, high] {
        let label = value.to_string();
        c.label(
            &label,
            120.,
            y(value) + 9.,
            if label.len() > 6 { 23. } else { 29. },
            1.,
            MUTED,
        );
        c.rect(143., y(value) - 1., 1004., 2., GRID);
    }
    let mut previous = None;
    for (i, d) in days.iter().enumerate() {
        let point = series.value(d).map(|v| (x(i), y(v)));
        if let Some((a, b)) = point {
            if let Some(p) = previous {
                c.line(p, (a, b));
            }
            c.dot(a, b, if i == n - 1 { 9. } else { 6. }, BLUE);
        }
        previous = point;
    }
    c.label("По дням", 48., 570., -36., 0., INK);
    for (anchor, title, color) in [(711., "Вошли", GREEN), (939., "Вышли", RED)] {
        c.dot(anchor, 560., 9., color);
        c.label(title, anchor + 23., 570., 32., 0., MUTED);
    }
    let peak = days
        .iter()
        .map(|d| d.joins.max(d.leaves))
        .max()
        .unwrap_or(0)
        .max(1);
    let width = ((RIGHT - LEFT) / (n - 1) as f32 * 0.36).min(30.);
    for (v, y) in [(peak, 619.), (0, 751.)] {
        c.label(&v.to_string(), 120., y + 9., 29., 1., MUTED);
        c.rect(143., y - 1., 1004., 2., GRID);
    }
    for (i, d) in days.iter().enumerate() {
        for (start, v, color) in [
            (x(i) - width - 2., d.joins, GREEN),
            (x(i) + 2., d.leaves, RED),
        ] {
            if v > 0 {
                let height = (132. * v as f32 / peak as f32).max(3.);
                c.rect(start, 751. - height, width, height, color);
            }
        }
    }
    for tick in 0..=6 {
        let i = (tick * (n - 1) + 3) / 6;
        c.label(&days[i].label, x(i), 808., 30., 0.5, MUTED);
    }
    Ok(c.image.encode_png()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn totals_have_real_gaps_and_balance_can_go_negative() {
        let now = 6 * 86400 + 60;
        let events = vec![
            json!({"day":"1970-01-02","leaves":4}),
            json!({"day":"1970-01-07","joins":3}),
        ];
        let sparse = Series::new(&events, &[(6, 120)], now, 7);
        assert!(!sparse.use_totals);
        assert_eq!(sparse.value(&sparse.days[2]), Some(-4));
        assert_eq!(sparse.value(&sparse.days[6]), Some(-1));
        assert_eq!(sparse.range(), (-4, 0));
        let sampled = Series::new(&events, &[(0, 42), (6, 42)], now, 7);
        assert_eq!(sampled.value(&sampled.days[2]), None);
        assert_eq!(sampled.value(&sampled.days[6]), Some(42));
        assert_eq!(sampled.range(), (41, 43));
    }

    #[test]
    fn graph_is_a_decodable_png() -> Result<()> {
        let Ok(faces) = fonts() else { return Ok(()) };
        let now = DateTime::parse_from_rfc3339("2026-12-27T23:59:59Z")?.timestamp();
        let mut events = vec![];
        let mut samples = vec![];
        let mut count = 1172;
        for (i, j) in [5, 11, 7, 9, 10, 9, 3, 7, 9, 2, 16, 13, 9, 12]
            .into_iter()
            .enumerate()
        {
            let leaves = (i as i64 * 5 + 4) % 11;
            count += j - leaves;
            samples.push((now / 86400 - 13 + i as i64, count));
            events.push(json!({"day":format!("2026-12-{}",14+i),"joins":j,"leaves":leaves}));
        }
        let series = Series::new(&events, &samples, now, 14);
        let png = render(&series, faces)?;
        let decoded = Pixmap::decode_png(&png)?;
        assert_eq!(decoded.width(), WIDTH as u32);
        assert_eq!(decoded.height(), HEIGHT as u32);
        Ok(())
    }
}
