//! Background music: `POST /v1/music?output_format=mp3_44100_128`
//! (contracts/provider-adapter.md section 4, research.md §R3). The answer is the audio itself.
//!
//! Body: `{prompt, music_length_ms, force_instrumental, model_id}` on top of the catalog
//! `defaults` (which may add a field; they never replace the request's own). The length is in
//! whole milliseconds, 3 s to 10 min.

use serde_json::{Value, json};
use tc_catalog::ModelSpec;

use super::ElevenLabsAdapter;
use super::audio::{check_prompt, default_body, duration_s, post_for_audio};
use crate::adapter::CallCtx;
use crate::error::ProviderError;
use crate::types::{MusicRequest, Submission};

const PATH: &str = "/v1/music";
/// What the provider accepts for `music_length_ms`, in seconds.
const DURATION_BOUNDS_S: (f64, f64) = (3.0, 600.0);

/// Generates the music `req` describes with `model`.
pub(super) async fn submit(
    adapter: &ElevenLabsAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &MusicRequest,
) -> Result<Submission, ProviderError> {
    let body = request_body(model, req)?;
    post_for_audio(adapter, ctx, PATH, &body).await
}

/// Whole milliseconds of a duration already rounded to the millisecond.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn millis(seconds: f64) -> u64 {
    (seconds * 1000.0).round() as u64
}

fn request_body(
    model: &ModelSpec,
    req: &MusicRequest,
) -> Result<serde_json::Map<String, Value>, ProviderError> {
    check_prompt(&req.prompt, "music")?;
    let duration = duration_s(model, req.duration_s, DURATION_BOUNDS_S)?;
    let mut body = default_body(model)?;
    body.insert("prompt".to_owned(), Value::String(req.prompt.clone()));
    body.insert("music_length_ms".to_owned(), json!(millis(duration)));
    body.insert("force_instrumental".to_owned(), json!(req.instrumental));
    body.insert("model_id".to_owned(), Value::String(model.model_id.clone()));
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_become_whole_milliseconds() {
        assert_eq!(millis(3.0), 3000);
        assert_eq!(millis(75.0), 75_000);
        assert_eq!(millis(30.001), 30_001);
        assert_eq!(millis(600.0), 600_000);
    }
}
