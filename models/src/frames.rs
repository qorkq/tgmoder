//! Only accept known image and video containers, never a path or playlist.
//! FFmpeg reads a seekable anonymous file in tmpfs, with networking disabled.
use anyhow::{Result, bail, ensure};
use std::io::{Seek, Write};
use std::process::{Command, Stdio};

pub(crate) const FRAME: usize = 224 * 224 * 3;
pub(crate) const MAX_BYTES: usize = 8 * 1024 * 1024;

fn format(bytes: &[u8]) -> Option<(&'static str, bool)> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(("mjpeg", false))
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("png_pipe", false))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(("webp_pipe", false))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("gif", true))
    } else if bytes.get(4..8) == Some(b"ftyp") {
        Some(("mov", true))
    } else if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some(("matroska", true))
    } else {
        None
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<u8>> {
    ensure!((8..=MAX_BYTES).contains(&bytes.len()), "invalid size");
    let Some((kind, moving)) = format(bytes) else {
        bail!("unsupported container")
    };
    let mut file = tempfile::tempfile_in("/dev/shm")?;
    file.write_all(bytes)?;
    file.rewind()?;
    let filter = if moving {
        r"select=isnan(prev_selected_t)+gte(t-prev_selected_t\,2),scale=224:224:flags=bilinear,format=rgb24"
    } else {
        "scale=224:224:flags=bilinear,format=rgb24"
    };
    let mut cmd = Command::new("/usr/bin/timeout");
    cmd.env_clear().env("LC_ALL", "C").args([
        "--kill-after=1",
        "5",
        "/usr/bin/ffmpeg",
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-max_alloc",
        "67108864",
        "-max_pixels",
        "16777216",
        "-protocol_whitelist",
        "file",
        "-probesize",
        "1048576",
        "-analyzeduration",
        "2000000",
        "-f",
        kind,
    ]);
    if kind == "mov" {
        cmd.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
    }
    let output = cmd
        .args([
            "-i",
            "/proc/self/fd/0",
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-vsync",
            "0",
            "-vf",
            filter,
            "-frames:v",
            if moving { "3" } else { "1" },
            "-threads",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "pipe:1",
        ])
        .stdin(Stdio::from(file))
        .stderr(Stdio::null())
        .output()?;
    ensure!(
        output.status.success()
            && (FRAME..=FRAME * 3).contains(&output.stdout.len())
            && output.stdout.len().is_multiple_of(FRAME),
        "decode failed"
    );
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playlists_unknown_containers_and_oversized_inputs_are_rejected() {
        for value in [
            b"#EXTM3U\nhttps://example.org/a".as_slice(),
            b"file:/etc/hosts",
            b"RIFF0123WAVE",
            b"ftyp",
        ] {
            assert_eq!(format(value), None);
        }
        assert_eq!(format(b"GIF89a12345"), Some(("gif", true)));
        assert_eq!(format(b"RIFF1234WEBP"), Some(("webp_pipe", false)));
        assert_eq!(format(b"0000ftypisom"), Some(("mov", true)));
        assert!(decode(&vec![0; MAX_BYTES + 1]).is_err());
    }
}
