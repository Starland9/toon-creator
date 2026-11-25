//! fal `Video` capability: a silent clip from a first frame (image-to-video).
//!
//! The duration is typed and bounded by the catalog entry (`paramMap.durationS` `:int` /
//! `:string`, `limits`), see [`crate::params`]. The resolution is the request's, or the model's
//! default from `defaults`. A model that always produces sound (`ModelSpec.strip_audio`) has it
//! reported in `GenOutput.strip_audio` when the job completes, so the editing step drops the track.

use tc_catalog::ModelSpec;

use super::{FalAdapter, queue, upload};
use crate::adapter::CallCtx;
use crate::error::{ProviderError, ProviderErrorKind};
use crate::params::GenericParams;
use crate::types::{Submission, VideoRequest};

/// Uploads the first frame, then queues the clip generation.
pub(super) async fn submit(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &VideoRequest,
) -> Result<Submission, ProviderError> {
    check_resolution(model, req.resolution.as_deref())?;
    let start_image_url = upload::upload(adapter, ctx, &req.start_image).await?;
    let params = GenericParams::for_video(req, &start_image_url);
    queue::submit(adapter, ctx, model, &params).await
}

/// Refuses a resolution the model does not offer, before anything is uploaded or billed.
fn check_resolution(model: &ModelSpec, resolution: Option<&str>) -> Result<(), ProviderError> {
    let Some(resolution) = resolution else {
        return Ok(());
    };
    let offered = &model.limits.resolutions;
    if offered.is_empty() || offered.iter().any(|known| known == resolution) {
        return Ok(());
    }
    Err(ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!(
            "model {}: resolution {resolution} is not offered (available: {})",
            model.key(),
            offered.join(", ")
        ),
    ))
}
