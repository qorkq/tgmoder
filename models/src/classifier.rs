use crate::frames::FRAME;
use anyhow::{Result, ensure};
use pyo3::{
    prelude::*,
    types::{PyBytes, PyDict},
};

pub(crate) struct Classifier {
    session: Py<PyAny>,
}

fn probability(logits: &[f32]) -> Result<f32> {
    ensure!(
        logits.len() == 2 && logits.iter().all(|n| n.is_finite()),
        "invalid scores"
    );
    Ok(1.0 / (1.0 + (logits[0] - logits[1]).exp()))
}

impl Classifier {
    pub(crate) fn new(py: Python<'_>) -> Result<Self> {
        let ort = py.import("onnxruntime")?;
        let options = ort.getattr("SessionOptions")?.call0()?;
        options.setattr("intra_op_num_threads", 1)?;
        options.setattr("inter_op_num_threads", 1)?;
        options.setattr("enable_cpu_mem_arena", false)?;
        options.setattr("enable_mem_pattern", false)?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("providers", ["CPUExecutionProvider"])?;
        let session = ort
            .getattr("InferenceSession")?
            .call(("classifier.onnx", options), Some(&kwargs))?
            .unbind();
        Ok(Self { session })
    }
    pub(crate) fn score(&self, py: Python<'_>, frames: &[u8]) -> Result<f32> {
        ensure!(
            !frames.is_empty() && frames.len().is_multiple_of(FRAME),
            "invalid frame"
        );
        let numpy = py.import("numpy")?;
        let mut score = 0.0f32;
        for rgb in frames.as_chunks::<FRAME>().0 {
            // The pinned ViT model expects RGB in NCHW layout, scaled to [-1,1].
            let array = numpy
                .call_method1("frombuffer", (PyBytes::new(py, rgb), "uint8"))?
                .call_method1("reshape", (224, 224, 3))?
                .call_method1("transpose", (2, 0, 1))?
                .call_method1("astype", ("float32",))?
                .call_method1("__truediv__", (127.5,))?
                .call_method1("__sub__", (1.0,))?
                .call_method1("reshape", (1, 3, 224, 224))?;
            let inputs = PyDict::new(py);
            inputs.set_item("pixel_values", array)?;
            let logits = self
                .session
                .bind(py)
                .call_method1("run", (py.None(), inputs))?
                .get_item(0)?
                .get_item(0)?
                .call_method0("tolist")?
                .extract::<Vec<f32>>()?;
            score = score.max(probability(&logits)?);
        }
        Ok(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn softmax_uses_the_second_label_and_rejects_non_finite_scores() {
        assert_eq!(probability(&[2., 2.]).unwrap(), 0.5);
        assert!(probability(&[100., -100.]).unwrap() < 0.01);
        assert!(probability(&[-100., 100.]).unwrap() > 0.99);
        assert!(probability(&[0., f32::NAN]).is_err());
        assert!(probability(&[1.]).is_err());
    }
}
