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
        let width = self.image.width() as usize;
        let height = self.image.height() as usize;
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
                    if col >= width || row >= height {
                        return;
                    }
                    let start = (row * width + col) * 4;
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

// Strip controls and unsupported glyphs in the raster only. A
// clickable Telegram name remains in the accessible caption.
fn fit_label(font: &FontArc, raw: &str, size: f32, max: f32) -> String {
    let scaled = font.as_scaled(size);
    let value = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut label = String::new();
    let mut width = 0.;
    let reserve = scaled.h_advance(font.glyph_id('…'));
    for ch in value.chars().take(128) {
        let glyph = font.glyph_id(ch);
        if glyph.0 == 0
            || ch.is_control()
            || matches!(ch,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{fe00}'..='\u{fe0f}')
        {
            continue;
        }
        let advance = scaled.h_advance(glyph);
        if width + advance > max {
            while width + reserve > max {
                let Some(last) = label.pop() else { break };
                width -= scaled.h_advance(font.glyph_id(last));
            }
            label.push('…');
            break;
        }
        width += advance;
        label.push(ch);
    }
    label.trim().to_owned()
}

fn grouped(value: i64) -> String {
    let digits = value.max(0).to_string();
    let mut result = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(' ');
        }
        result.push(c)
    }
    result
}

pub(crate) fn draw_ranking(entries: &[Value], period: i64, now: i64, en: bool) -> Result<Vec<u8>> {
    ranking(entries, period, now, en, fonts()?)
}

fn ranking(
    entries: &[Value],
    period: i64,
    now: i64,
    en: bool,
    fonts: [FontArc; 2],
) -> Result<Vec<u8>> {
    use crate::{app::text, moderation::name};
    ensure!((1..=10).contains(&entries.len()), "Нет данных о сообщениях");
    let peak = entries
        .iter()
        .map(|row| num(&row["count"]))
        .max()
        .unwrap_or_default();
    ensure!(peak > 0, "Нет данных о сообщениях");
    let n = entries.len();
    let step = if n <= 4 { 82. } else { 63. };
    let height = (201. + step * n as f32) as u32;
    let mut c = Canvas {
        image: Pixmap::new(WIDTH as u32, height).context("Недостаточно памяти для графика.")?,
        fonts,
    };
    c.image.fill(Color::from_rgba8(16, 29, 46, 255));
    let tr = |ru, eng| if en { eng } else { ru };
    let format_day = |t| {
        DateTime::from_timestamp(t, 0)
            .map(|d| d.format("%d.%m.%Y").to_string())
            .unwrap_or_default()
    };
    let range = match period {
        1 => format!("{}   ·   UTC", format_day(now)),
        7 | 30 => format!(
            "{} – {}   ·   UTC",
            format_day(now - (period - 1) * 86400),
            format_day(now)
        ),
        _ => tr("За всё время", "All time").to_owned(),
    };
    c.label(
        tr("Активность участников", "Most active members"),
        48.,
        73.,
        -50.,
        0.,
        INK,
    );
    c.label(&range, 1152., 70., 32., 1., MUTED);
    c.rect(48., 108., 1104., 2., GRID);
    c.label("№", 48., 153., 29., 0., MUTED);
    c.label(tr("Участник", "Member"), 131., 153., 29., 0., MUTED);
    c.label(tr("Сообщения", "Messages"), 1152., 153., 29., 1., MUTED);
    let color = |index| match index {
        0 => GREEN,
        1 | 2 => BLUE,
        _ => 0x558ac4,
    };
    let size = if n <= 4 { 35. } else { 32. };
    let largest = grouped(peak);
    let number_width: f32 = largest
        .chars()
        .map(|ch| {
            c.fonts[1]
                .as_scaled(size)
                .h_advance(c.fonts[1].glyph_id(ch))
        })
        .sum();
    let start = 495.;
    let available = 1152. - number_width.max(94.) - start - 33.;
    for (i, row) in entries.iter().enumerate() {
        let y = 176. + step * (i as f32 + 0.5);
        let mut label = fit_label(&c.fonts[0], &name(row), size, 334.);
        if label.is_empty() || !label.chars().any(|ch| ch.is_alphanumeric()) {
            label = if !text(&row["username"]).is_empty() {
                fit_label(
                    &c.fonts[0],
                    &format!("@{}", text(&row["username"])),
                    size,
                    334.,
                )
            } else {
                format!("{} {}", tr("Участник", "Member"), i + 1)
            };
        }
        c.label(
            &(i + 1).to_string(),
            49.,
            y + 10.,
            -size,
            0.,
            if i < 3 { color(i) } else { MUTED },
        );
        c.label(&label, 131., y + 10., size, 0., INK);
        let count = num(&row["count"]).max(0);
        let width = (available * count as f32 / peak as f32).max(4.);
        c.rect(start, y - 9., available, 18., GRID);
        c.rect(start, y - 9., width, 18., color(i));
        c.label(&grouped(count), 1152., y + 10., -size, 1., INK);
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

#[cfg(test)]
mod ranking_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn ranking_fits_long_names_unsupported_glyphs_and_large_counts() -> Result<()> {
        let Ok(faces) = fonts() else { return Ok(()) };
        assert_eq!(grouped(1_234_567), "1 234 567");
        let labels = [
            "Елизавета Воронцова",
            "Марк",
            "София",
            "Леонид Петрович Андреев-Казанский",
            "Разработка · Анна",
            "Maksim",
            "🌐🪁",
            "Līga",
            "Василий <тест>",
            "Алексей",
        ];
        let counts = [11002, 9820, 9150, 8230, 7445, 5534, 3724, 2230, 1473, 158];
        let entries: Vec<_> = labels
            .into_iter()
            .zip(counts)
            .map(|(name, n)| json!({"name":name,"count":n}))
            .collect();
        let long = fit_label(&faces[0], &"Щ".repeat(120), 32., 334.);
        assert!(long.ends_with('…'));
        assert!(
            long.chars()
                .map(|c| faces[0].as_scaled(32.).h_advance(faces[0].glyph_id(c)))
                .sum::<f32>()
                <= 334.
        );
        let at = DateTime::parse_from_rfc3339("2026-12-27T18:00:00Z")?.timestamp();
        assert!(ranking(&[], 0, at, false, faces.clone()).is_err());
        for len in [1, 4, 10] {
            let png = ranking(&entries[..len], 7, at, false, faces.clone())?;
            let decoded = Pixmap::decode_png(&png)?;
            assert_eq!(decoded.width(), 1200);
            assert!(decoded.height() <= 850);
        }
        Ok(())
    }
}
