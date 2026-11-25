//! fal `Image` capability: key images from a prompt and reference images
//! (research.md R4: references are uploaded, `aspect_ratio` follows the catalog's `paramMap`).

use tc_catalog::ModelSpec;

use super::{FalAdapter, queue, upload};
use crate::adapter::CallCtx;
use crate::error::ProviderError;
use crate::params::GenericParams;
use crate::types::{ImageRequest, Submission};

/// Uploads the references, then queues the image generation.
pub(super) async fn submit(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &ImageRequest,
) -> Result<Submission, ProviderError> {
    let reference_urls = upload::upload_all(adapter, ctx, &req.references).await?;
    let params = GenericParams::for_image(req, &reference_urls);
    queue::submit(adapter, ctx, model, &params).await
}
