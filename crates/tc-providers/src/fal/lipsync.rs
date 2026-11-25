//! fal `LipSync` capability: a silent clip and a voice track in, the same clip with moving lips
//! out. Both files are uploaded (`video_url`, `audio_url` in the catalog's `paramMap`).

use tc_catalog::ModelSpec;

use super::{FalAdapter, queue, upload};
use crate::adapter::CallCtx;
use crate::error::ProviderError;
use crate::params::GenericParams;
use crate::types::{LipSyncRequest, Submission};

/// Uploads the clip, then the voice track, then queues the lip-sync.
pub(super) async fn submit(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &LipSyncRequest,
) -> Result<Submission, ProviderError> {
    let video_url = upload::upload(adapter, ctx, &req.video).await?;
    let audio_url = upload::upload(adapter, ctx, &req.audio).await?;
    let params = GenericParams::for_lipsync(&video_url, &audio_url);
    queue::submit(adapter, ctx, model, &params).await
}
