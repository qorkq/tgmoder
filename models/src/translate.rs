//! Both directions use the SentencePiece tokenizer packaged with that model.
use anyhow::{Result, ensure};
use pyo3::{prelude::*, types::PyDict};

pub(crate) struct Translator {
    model: Py<PyAny>,
    tokenizer: Py<PyAny>,
}

fn segments(mut body: &str) -> Vec<&str> {
    let mut result = Vec::new();
    while !body.is_empty() {
        let max = body.char_indices().nth(280).map_or(body.len(), |(n, _)| n);
        let cut = if max == body.len() {
            max
        } else {
            let window = &body[..max];
            window
                .rfind(['.', '?', '!', '\n'])
                .filter(|i| *i >= max / 3)
                .map(|i| i + 1)
                .or_else(|| window.rfind(char::is_whitespace).filter(|i| *i > 0))
                .unwrap_or(max)
        };
        let (head, tail) = body.split_at(cut);
        if !head.trim().is_empty() {
            result.push(head.trim());
        }
        body = tail.trim_start();
    }
    result
}

impl Translator {
    pub(crate) fn new(py: Python<'_>, to_ru: bool) -> Result<Self> {
        let base = if to_ru { "en_ru" } else { "ru_en" };
        let t = py
            .import("sentencepiece")?
            .getattr("SentencePieceProcessor")?
            .call0()?;
        let ok = t
            .call_method1("load", (format!("{base}/sentencepiece.model"),))?
            .is_truthy()?;
        ensure!(ok, "tokenizer unavailable");
        let kw = PyDict::new(py);
        kw.set_item("device", "cpu")?;
        kw.set_item("compute_type", "int8")?;
        kw.set_item("intra_threads", 1)?;
        kw.set_item("inter_threads", 1)?;
        let model = py
            .import("ctranslate2")?
            .getattr("Translator")?
            .call((format!("{base}/model"),), Some(&kw))?
            .unbind();
        Ok(Self {
            model,
            tokenizer: t.unbind(),
        })
    }
    pub(crate) fn translate(&self, py: Python<'_>, body: &str) -> Result<String> {
        let tokenizer = self.tokenizer.bind(py);
        let mut sentences = Vec::new();
        let mut max = 0;
        for segment in segments(body) {
            let tokens = tokenizer
                .call_method1("encode_as_pieces", (segment,))?
                .extract::<Vec<String>>()?;
            max = max.max(tokens.len());
            sentences.push(tokens);
        }
        ensure!(
            !sentences.is_empty() && max <= 384 && sentences.len() <= 24,
            "input too long"
        );
        let options = PyDict::new(py);
        options.set_item("beam_size", 2)?;
        options.set_item("max_batch_size", 4)?;
        options.set_item("max_input_length", 384)?;
        options.set_item("max_decoding_length", (max * 2 + 24).min(448))?;
        let batch =
            self.model
                .bind(py)
                .call_method("translate_batch", (sentences,), Some(&options))?;
        let mut output = Vec::new();
        for translation in batch.try_iter()? {
            let pieces = translation?.getattr("hypotheses")?.get_item(0)?;
            let decoded = tokenizer
                .call_method1("decode", (pieces,))?
                .extract::<String>()?;
            ensure!(!decoded.trim().is_empty(), "empty translation");
            output.push(decoded);
        }
        Ok(output.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_split_handles_combining_marks_long_words_and_line_breaks() {
        let a = format!(
            "{}!\n  {} {}",
            "Ж".repeat(210),
            "a".repeat(361),
            "🛡".repeat(502)
        );
        let tokens = segments(&a);
        assert!(tokens.iter().all(|s| s.chars().count() <= 280));
        assert_eq!(tokens.concat(), a.split_whitespace().collect::<String>());
        assert_eq!(segments("   ").len(), 0);
    }
}
