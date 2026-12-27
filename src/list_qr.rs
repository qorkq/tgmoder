//! Only decode an explicitly requested image. Never visit a QR destination.
use crate::app::text;
use anyhow::{Result, ensure};
use image::{ImageFormat, ImageReader, Limits, Luma};
use qrcode::{EcLevel, QrCode};
use serde_json::Value;
use std::io::Cursor;

pub(super) const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_SIDE: u32 = 1600;

pub(super) fn url(bot: &Value, code: &str) -> String {
    format!("https://t.me/{}?start=bl_{code}", text(&bot["username"]))
}

pub(super) fn parse(bot: &Value, raw: &str) -> Option<String> {
    let source = raw.trim();
    let code = source.strip_prefix(&url(bot, "")).unwrap_or(source);
    (code.len() == 32 && code.bytes().all(|c| c.is_ascii_hexdigit())).then(|| code.to_string())
}

pub(super) fn encode(link: &str) -> Result<Vec<u8>> {
    let matrix = QrCode::with_error_correction_level(link.as_bytes(), EcLevel::Q)?;
    let image = matrix
        .render::<Luma<u8>>()
        .quiet_zone(true)
        .module_dimensions(10, 10)
        .build();
    let mut buffer = Cursor::new(Vec::new());
    image.write_to(&mut buffer, ImageFormat::Png)?;
    Ok(buffer.into_inner())
}

pub(super) fn decode(bytes: &[u8]) -> Result<String> {
    const BAD: &str = "Пришлите одно изображение QR-кода в формате PNG или JPEG.";
    ensure!(!bytes.is_empty() && bytes.len() <= MAX_BYTES, "{BAD}");
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)),
        "{BAD}"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let gray = reader.decode()?.into_luma8();
    ensure!(gray.width() >= 21 && gray.height() >= 21, "{BAD}");
    let mut prepared = rqrr::PreparedImage::prepare(gray);
    let grids = prepared.detect_grids();
    ensure!(grids.len() == 1, "{BAD}");
    Ok(grids[0].decode()?.1)
}

pub(super) fn image_file(m: &Value) -> Option<&str> {
    let photo = m["photo"].as_array().into_iter().flatten().rev().find(|p| {
        ["width", "height"].iter().all(|k| {
            p[k].as_u64()
                .is_some_and(|n| (21..=u64::from(MAX_SIDE)).contains(&n))
        }) && p["file_size"]
            .as_u64()
            .is_none_or(|n| n <= MAX_BYTES as u64)
    });
    let file = photo.unwrap_or(&m["document"]);
    if photo.is_none() && !matches!(text(&file["mime_type"]), "image/png" | "image/jpeg") {
        return None;
    }
    file["file_id"].as_str().filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn png_and_recompressed_photos_roundtrip_without_contacting_the_url() -> Result<()> {
        let bot = json!({"username":"ExampleBot"});
        let code = "21a082029e5123456789abcdef000000";
        let link = url(&bot, code);
        let png = encode(&link)?;
        assert_eq!(parse(&bot, &decode(&png)?).as_deref(), Some(code));
        let photo =
            image::load_from_memory(&png)?.resize(470, 470, image::imageops::FilterType::Triangle);
        let mut jpg = Cursor::new(Vec::new());
        photo.write_to(&mut jpg, ImageFormat::Jpeg)?;
        assert_eq!(decode(&jpg.into_inner())?, link);
        assert!(parse(&json!({"username":"OtherBot"}), &link).is_none());
        assert!(parse(&bot, &format!("{link}&x=1")).is_none());
        assert!(parse(&bot, &format!("https://example.org/#{link}")).is_none());
        assert!(decode(b"not an image").is_err());
        let img = image::GrayImage::new(2000, 22);
        let mut buffer = Cursor::new(Vec::new());
        img.write_to(&mut buffer, ImageFormat::Png)?;
        assert!(decode(&buffer.into_inner()).is_err());
        let msg = json!({"photo":[{"file_id":"ok","width":400,"height":400},
            {"file_id":"large","width":2000,"height":2000}]});
        assert_eq!(image_file(&msg), Some("ok"));
        Ok(())
    }
}
