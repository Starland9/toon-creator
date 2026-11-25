//! fal `Music` and `Sfx` capabilities: text-to-audio models queued like any other job; the audio
//! file is at `audio.url` of the result (`ModelSpec.outputPath`). Nothing to upload.

use tc_catalog::ModelSpec;

use super::{FalAdapter, queue};
use crate::adapter::CallCtx;
use crate::error::ProviderError;
use crate::params::GenericParams;
use crate::types::{MusicRequest, SfxRequest, Submission};

/// Queues a background music generation.
pub(super) async fn submit_music(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &MusicRequest,
) -> Result<Submission, ProviderError> {
    queue::submit(adapter, ctx, model, &GenericParams::for_music(req)).await
}

/// Queues a sound-effect generation.
pub(super) async fn submit_sfx(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &SfxRequest,
) -> Result<Submission, ProviderError> {
    queue::submit(adapter, ctx, model, &GenericParams::for_sfx(req)).await
}
