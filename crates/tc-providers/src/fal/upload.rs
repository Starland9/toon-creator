//! Upload of local reference files (images, clips, voice tracks) to fal's storage, so that a
//! generation request can name them by URL (contracts/provider-adapter.md section 5).
//!
//! Three steps, as in fal's official SDK: `POST {storage}/storage/upload/initiate?storage_type=fal-cdn-v3`
//! (authorised) with `{content_type, file_name}` answers `{file_url, upload_url}`; `PUT upload_url`
//! carries the raw bytes with their `Content-Type` and **no `Authorization` header** (the target is
//! a signed storage URL, the key must never go there); `file_url` is what the request uses. The
//! URL is remembered in the [`UploadCache`](crate::UploadCache) by BLAKE3 digest for
//! [`UPLOAD_VALIDITY_DAYS`](crate::UPLOAD_VALIDITY_DAYS), so a file is never uploaded twice.

use std::time::Duration;

use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use serde_json::json;

use super::{FalAdapter, authorize, map_error};
use crate::adapter::{CallCtx, upload_expires_at};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{
    CallKind, ErrorResponse, FREE_CALL_TIMEOUT, ensure_success_with, read_json, send_classified,
    url_with_query,
};
use crate::types::LocalFile;

/// Total time allowed to the transfer of one file.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(300);
/// Characters of the content digest used in the name announced to the storage.
const FILE_NAME_DIGEST_CHARS: usize = 16;

/// `{file_url, upload_url}` answered by the initiation.
#[derive(Deserialize)]
struct Initiated {
    file_url: String,
    upload_url: String,
}

/// The URLs of `files`, in order, uploading those that are not in the cache.
pub(super) async fn upload_all(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    files: &[LocalFile],
) -> Result<Vec<String>, ProviderError> {
    let mut urls = Vec::with_capacity(files.len());
    for file in files {
        urls.push(upload(adapter, ctx, file).await?);
    }
    Ok(urls)
}

/// The URL of `file` at fal's storage: the cached one, or the one of a fresh upload.
pub(super) async fn upload(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    file: &LocalFile,
) -> Result<String, ProviderError> {
    if let Some(url) = ctx.uploads.get(&file.blake3) {
        return Ok(url);
    }
    let bytes = tokio::fs::read(&file.path).await.map_err(|err| {
        ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            format!("cannot read the file to upload: {}", err.kind()),
        )
    })?;

    let initiated = initiate(adapter, ctx, file).await?;
    transfer(ctx, file, &initiated.upload_url, bytes).await?;

    ctx.uploads.put(
        &file.blake3,
        &initiated.file_url,
        upload_expires_at(tc_domain::now()),
    );
    Ok(initiated.file_url)
}

/// Step 1: asks the storage for a target.
async fn initiate(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    file: &LocalFile,
) -> Result<Initiated, ProviderError> {
    let url = url_with_query(
        &format!("{}/storage/upload/initiate", adapter.config().storage_url),
        &[("storage_type", "fal-cdn-v3")],
    )?;
    let request = authorize(
        ctx.http.request(Method::POST, &url, FREE_CALL_TIMEOUT),
        ctx.key,
    )?
    .json(&json!({
        "content_type": file.mime,
        "file_name": storage_file_name(file),
    }));
    let response = send_classified(request, CallKind::Free).await?;
    let response = ensure_success_with(response, map_error).await?;
    let initiated: Initiated = read_json(response, "fal", CallKind::Free).await?;
    if initiated.file_url.is_empty() || initiated.upload_url.is_empty() {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from fal: the upload target is empty",
        ));
    }
    Ok(initiated)
}

/// Step 2: sends the bytes to the target, without any credential.
async fn transfer(
    ctx: &CallCtx<'_>,
    file: &LocalFile,
    upload_url: &str,
    bytes: Vec<u8>,
) -> Result<(), ProviderError> {
    let request = ctx
        .http
        .request(Method::PUT, upload_url, TRANSFER_TIMEOUT)
        .header(CONTENT_TYPE, file.mime.as_str())
        .body(bytes);
    let response = send_classified(request, CallKind::Free).await?;
    ensure_success_with(response, transfer_error).await?;
    Ok(())
}

/// A refusal of the storage target. No key is sent there, so it is never a key problem; the
/// body (a storage XML or text) is not echoed.
fn transfer_error(failure: &ErrorResponse) -> ProviderError {
    let kind = match failure.status {
        408 | 500..=599 => ProviderErrorKind::Transient,
        429 => ProviderErrorKind::RateLimited {
            retry_after_s: failure.retry_after_s,
        },
        413 => ProviderErrorKind::InvalidRequest,
        _ => ProviderErrorKind::Unknown,
    };
    ProviderError::new(
        kind,
        format!(
            "the upload to fal's storage was refused (HTTP {})",
            failure.status
        ),
    )
    .with_status(failure.status)
}

/// A neutral name for the storage: the start of the content digest and an extension that
/// matches the media type (the project's own file names are not sent).
fn storage_file_name(file: &LocalFile) -> String {
    let digest: String = file
        .blake3
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(FILE_NAME_DIGEST_CHARS)
        .collect();
    let stem = if digest.is_empty() { "upload" } else { &digest };
    format!("{stem}.{}", extension_of(&file.mime))
}

fn extension_of(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "audio/mpeg" => "mp3",
        "audio/wav" => "wav",
        "audio/mp4" => "m4a",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        _ => "bin",
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn file(blake3: &str, mime: &str) -> LocalFile {
        LocalFile {
            path: PathBuf::from("/project/ep1/reference with spaces.png"),
            blake3: blake3.to_owned(),
            mime: mime.to_owned(),
        }
    }

    #[test]
    fn the_storage_name_is_the_digest_and_the_extension_of_the_type() {
        let digest = "0123456789abcdef".repeat(4);
        assert_eq!(
            storage_file_name(&file(&digest, "image/png")),
            "0123456789abcdef.png"
        );
        assert_eq!(
            storage_file_name(&file(&digest, "video/mp4")),
            "0123456789abcdef.mp4"
        );
        assert_eq!(
            storage_file_name(&file(&digest, "audio/mpeg")),
            "0123456789abcdef.mp3"
        );
        assert_eq!(
            storage_file_name(&file(&digest, "application/octet-stream")),
            "0123456789abcdef.bin"
        );
    }

    #[test]
    fn the_storage_name_never_contains_path_characters() {
        assert_eq!(
            storage_file_name(&file("../../etc/passwd", "image/jpeg")),
            "etcpasswd.jpg"
        );
        assert_eq!(storage_file_name(&file("", "image/webp")), "upload.webp");
    }

    #[test]
    fn storage_refusals_are_classified_without_blaming_the_key() {
        let kind = |status| transfer_error(&ErrorResponse::new(status, "<Error/>")).kind;
        assert_eq!(kind(500), ProviderErrorKind::Transient);
        assert_eq!(kind(503), ProviderErrorKind::Transient);
        assert_eq!(kind(408), ProviderErrorKind::Transient);
        assert_eq!(kind(413), ProviderErrorKind::InvalidRequest);
        assert_eq!(kind(403), ProviderErrorKind::Unknown);
        assert_eq!(kind(401), ProviderErrorKind::Unknown);
        assert_eq!(
            transfer_error(&ErrorResponse::new(429, "").with_retry_after(3)).kind,
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(3)
            }
        );
        let error = transfer_error(&ErrorResponse::new(403, "<Error>secret-ish</Error>"));
        assert_eq!(
            error.message,
            "the upload to fal's storage was refused (HTTP 403)"
        );
        assert_eq!(error.http_status, Some(403));
    }
}
