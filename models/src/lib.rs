//! A separate, single-threaded model worker with a local Unix socket.
//! Only one model is resident at a time. No Telegram API credentials or
//! message metadata are required. Neither input nor output is logged.
mod classifier;
mod frames;
mod translate;

use anyhow::{Result, ensure};
use classifier::Classifier;
use pyo3::prelude::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::mpsc,
    time::Duration,
};
use translate::Translator;

const SOCKET: &str = "inference.sock";

enum Engine {
    Media(Classifier),
    Text { direction: u8, model: Translator },
}

fn read_request(input: &mut impl Read) -> Result<(u8, Vec<u8>)> {
    let mut header = [0; 9];
    input.read_exact(&mut header)?;
    let kind = header[4];
    let size = u32::from_be_bytes(header[5..].try_into()?) as usize;
    ensure!(
        &header[..4] == b"TGM1"
            && match kind {
                0 => size == 0,
                1 => (8..=frames::MAX_BYTES).contains(&size),
                2 | 3 => (1..=16_384).contains(&size),
                _ => false,
            },
        "invalid header"
    );
    let mut body = vec![0; size];
    input.read_exact(&mut body)?;
    Ok((kind, body))
}

fn handle(engine: &mut Option<Engine>, kind: u8, body: &[u8]) -> Result<Value> {
    if kind == 0 {
        return Ok(json!({"ready":true}));
    }
    if kind == 1 {
        let frames = frames::decode(body)?;
        return Python::attach(|py| -> Result<_> {
            if !matches!(engine, Some(Engine::Media(_))) {
                *engine = None;
                *engine = Some(Engine::Media(Classifier::new(py)?));
            }
            let Some(Engine::Media(model)) = engine else {
                unreachable!()
            };
            Ok(json!({"score":model.score(py,&frames)?,"frames":frames.len()/frames::FRAME}))
        });
    }
    let text = std::str::from_utf8(body)?.trim();
    ensure!(
        !text.is_empty() && text.encode_utf16().count() <= 4096,
        "invalid text"
    );
    Python::attach(|py| -> Result<_> {
        if !matches!(engine,Some(Engine::Text{direction,..}) if *direction==kind) {
            *engine = None;
            *engine = Some(Engine::Text {
                direction: kind,
                model: Translator::new(py, kind == 2)?,
            });
        }
        let Some(Engine::Text { model, .. }) = engine else {
            unreachable!()
        };
        let text = model.translate(py, text)?;
        ensure!(text.encode_utf16().count() <= 16_000, "invalid result");
        Ok(json!({"translatedText":text}))
    })
}

fn serve_one(mut stream: UnixStream, engine: &mut Option<Engine>) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let (kind, bytes) = read_request(&mut stream)?;
    let response = match handle(engine, kind, &bytes) {
        Ok(response) => response,
        Err(_) => {
            // Decoder and tokenizer exceptions may echo user-controlled material.
            eprintln!("Не удалось обработать запрос к модели, тип {kind}.");
            json!({"error":"unavailable"})
        }
    };
    let encoded = serde_json::to_vec(&response)?;
    stream.write_all(&(encoded.len() as u32).to_be_bytes())?;
    stream.write_all(&encoded)?;
    Ok(())
}

fn run() -> Result<()> {
    if let Ok(previous) = fs::symlink_metadata(SOCKET) {
        ensure!(
            previous.file_type().is_socket() && UnixStream::connect(SOCKET).is_err(),
            "socket in use"
        );
        fs::remove_file(SOCKET)?;
    }
    let server = UnixListener::bind(Path::new(SOCKET))?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o600))?;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let Ok(client) = stream else { break };
            if let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(client) {
                break;
            }
        }
    });
    let mut engine = None;
    loop {
        match rx.recv_timeout(Duration::from_secs(45)) {
            Ok(client) => {
                let _ = serve_one(client, &mut engine);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Python::attach(|_| {
                engine = None;
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("listener stopped"),
        }
    }
}

#[pymodule]
fn tgmoder_models(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(serve, m)?)?;
    Ok(())
}

#[pyfunction]
fn serve(py: Python<'_>) -> Result<()> {
    for dependency in ["ctranslate2", "onnxruntime", "sentencepiece", "numpy"] {
        py.import(dependency)?;
    }
    for path in [
        "classifier.onnx",
        "ru_en/model/model.bin",
        "en_ru/model/model.bin",
        "ru_en/sentencepiece.model",
        "en_ru/sentencepiece.model",
        "/usr/bin/ffmpeg",
        "/usr/bin/timeout",
    ] {
        ensure!(Path::new(path).is_file(), "missing file: {path}");
    }
    py.detach(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unknown_operations_wrong_versions_and_oversize_payloads() {
        for bytes in [
            b"TGM2\x00\0\0\0\0",
            b"TGM1\x01\x7f\xff\xff\xff",
            b"TGM1\x02\0\0\x40\x01",
            b"TGM1\x09\0\0\0\0",
        ] {
            assert!(read_request(&mut bytes.as_slice()).is_err());
        }
        let mut input = b"TGM1\x03\0\0\0\x03abc".as_slice();
        assert_eq!(read_request(&mut input).unwrap(), (3, b"abc".to_vec()));
    }
}
