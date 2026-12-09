//! Running the model: ONNX Runtime (loaded on first use) and the tokenizer.

use super::{DIM, dir};
use std::sync::Mutex;

/// Longest text the model reads, in tokens. File names are far shorter;
/// text excerpts get cut here.
const MAX_TOKENS: usize = 128;

/// ONNX Runtime's environment, once it loaded. Its library stays loaded for
/// the life of the process; a failed load isn't remembered, so a fixed
/// download works without restarting Rusty.
static RUNTIME: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);

fn runtime() -> Result<ort::environment::Environment, String> {
    let mut rt = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(env) = rt.as_ref() {
        return Ok(env.clone());
    }
    let env = ort::init_from(dir().join("libonnxruntime.so"))
        .map_err(|e| format!("Couldn't load ONNX Runtime: {e}"))?
        .with_name("rusty")
        .build()
        .map_err(|e| format!("Couldn't start ONNX Runtime: {e}"))?;
    *rt = Some(env.clone());
    Ok(env)
}

/// A loaded model. Uses a few hundred MB of memory, so it's dropped after each
/// search.
pub struct Embedder {
    session: ort::session::Session,
    tokenizer: tokenizers::Tokenizer,
}

impl Embedder {
    pub fn load() -> Result<Self, String> {
        if !super::installed() {
            return Err("The built-in search isn't downloaded yet. Download it in AI Settings.".into());
        }
        let env = runtime()?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).div_ceil(2).clamp(1, 4);
        let fail = |e: &dyn std::fmt::Display| format!("Couldn't load the search model: {e}");
        let session = ort::session::Session::builder(&env)
            .map_err(|e| fail(&e))?
            .with_intra_threads(threads)
            .map_err(|e| fail(&e))?
            .commit_from_file(dir().join("model.onnx"))
            .map_err(|e| fail(&e))?;
        let mut tokenizer = tokenizers::Tokenizer::from_file(dir().join("tokenizer.json")).map_err(|e| fail(&e))?;
        tokenizer.with_truncation(Some(tokenizers::TruncationParams { max_length: MAX_TOKENS, ..Default::default() })).map_err(|e| fail(&e))?;
        tokenizer.with_padding(None);
        Ok(Self { session, tokenizer })
    }

    /// The unit-length vector of one text. One text per run on purpose: the
    /// int8 model scales its activations over the whole batch, so batching
    /// would make each vector depend on the texts beside it.
    pub fn embed(&mut self, text: &str) -> Result<Vec<f32>, String> {
        let enc = self.tokenizer.encode(text, true).map_err(|e| e.to_string())?;
        let ids: Vec<i64> = enc.get_ids().iter().map(|&i| i64::from(i)).collect();
        let len = ids.len();
        let input = ort::value::Tensor::from_array(([1, len], ids)).map_err(|e| e.to_string())?;
        let mask = ort::value::Tensor::from_array(([1, len], vec![1i64; len])).map_err(|e| e.to_string())?;
        let outputs = self
            .session
            .run(ort::inputs!["input_ids" => input, "attention_mask" => mask])
            .map_err(|e| format!("The search model failed: {e}"))?;
        let (shape, data) = outputs["last_hidden_state"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        if shape.len() != 3 || shape[0] != 1 || shape[2] as usize != DIM || data.len() < DIM {
            return Err("The search model gave an unexpected answer".into());
        }
        // The first (CLS) token stands for the whole text.
        Ok(normalized(&data[..DIM]))
    }
}

pub fn normalized(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.iter().map(|x| x / norm).collect()
}
