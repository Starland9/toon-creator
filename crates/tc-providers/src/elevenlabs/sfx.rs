//! Sound effects: `POST /v1/sound-generation?output_format=mp3_44100_128`
//! (contracts/provider-adapter.md section 4, research.md §R3). The answer is the audio itself.
//!
//! Body: `{text, duration_seconds, prompt_influence, model_id}` on top of the catalog `defaults`
//! (which may tune `prompt_influence` or add a field; they never replace the request's own).

use serde_json::{Value, json};
use tc_catalog::ModelSpec;

use super::ElevenLabsAdapter;
use super::audio::{check_prompt, default_body, duration_s, post_for_audio};
use crate::adapter::CallCtx;
use crate::error::ProviderError;
use crate::types::{SfxRequest, Submission};

const PATH: &str = "/v1/sound-generation";
/// What the provider accepts for `duration_seconds`.
const DURATION_BOUNDS_S: (f64, f64) = (0.5, 30.0);
/// How closely the effect follows the prompt (0 to 1); a good default for short effects.
const PROMPT_INFLUENCE: f64 = 0.3;

/// Generates the effect `req` describes with `model`.
pub(super) async fn submit(
    adapter: &ElevenLabsAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &SfxRequest,
) -> Result<Submission, ProviderError> {
    let body = request_body(model, req)?;
    post_for_audio(adapter, ctx, PATH, &body).await
}

fn request_body(
    model: &ModelSpec,
    req: &SfxRequest,
) -> Result<serde_json::Map<String, Value>, ProviderError> {
    check_prompt(&req.prompt, "sound effect")?;
    let duration = duration_s(model, req.duration_s, DURATION_BOUNDS_S)?;
    let mut body = default_body(model)?;
    body.entry("prompt_influence")
        .or_insert_with(|| json!(PROMPT_INFLUENCE));
    body.insert("text".to_owned(), Value::String(req.prompt.clone()));
    body.insert("duration_seconds".to_owned(), json!(duration));
    body.insert("model_id".to_owned(), Value::String(model.model_id.clone()));
    Ok(body)
}
