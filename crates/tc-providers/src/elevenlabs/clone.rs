//! Instant voice cloning: create a voice from audio samples (trait `VoiceCloner`).
//!
//! **Verified on 2026-11-26** from the official OpenAPI reference
//! (<https://elevenlabs.io/docs/openapi/api-reference-2.json>), the page
//! <https://elevenlabs.io/docs/api-reference/voices/ivc/create> and the guide
//! <https://elevenlabs.io/docs/eleven-creative/voices/voice-cloning/instant-voice-cloning>:
//!
//! - `POST /v1/voices/add`, `multipart/form-data`: `name` (required), `files` (required, one part
//!   per audio file, same field name repeated), `remove_background_noise` (boolean, default
//!   false), `description` (optional), `labels` (optional, not used). Answers
//!   `{voice_id, requires_verification, library_voice_match?}`; only 422 is documented.
//! - **No size, count or format limit is documented.** The guide advises 1-2 minutes of clean
//!   audio (more than 3 minutes does not help), MP3 at 128 kbps or more (WAV "usually does not
//!   improve" quality), and says each file must be at least 5 s and all of them at least 10 s
//!   in total. The adapter cannot measure durations (no decoding here), so it only enforces
//!   [`MAX_CLONE_SAMPLES_BYTES`], a local safety cap, and audio media types.
//! - **Not documented**: the plan needed and the error of an account without it, see
//!   [`super::error::map_voice_creation_error`] (community reports: free plans have no instant
//!   cloning; `GET /v1/user/subscription` carries `can_use_instant_voice_cloning`).
//!
//! The call is `CallKind::Paid`: a failure after the request left is `Ambiguous` and never
//! retried blindly, because the voice may exist already (it takes a voice slot).

use std::path::Path;

use reqwest::multipart::{Form, Part};
use secrecy::SecretString;
use serde::Deserialize;

use super::design::checked_voice_id;
use super::{ElevenLabsAdapter, authorize, map_voice_creation_error};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{CallKind, HttpClient, ensure_success_with, read_json, send_classified};
use crate::types::LocalFile;

/// Most audio, in bytes (all samples together), that one cloning call sends. ElevenLabs
/// documents no limit: this protects the memory of the application (the samples are read
/// whole) and the user's bandwidth. It is far above what is useful: three minutes of 16-bit
/// 44.1 kHz stereo WAV, the least compact input, is about 32 MB.
pub const MAX_CLONE_SAMPLES_BYTES: u64 = 50 * 1024 * 1024;

/// Code of the error of a voice the provider created but will not let anyone use yet.
const REQUIRES_VERIFICATION_CODE: &str = "voice_requires_verification";

fn invalid(message: String) -> ProviderError {
    ProviderError::new(ProviderErrorKind::InvalidRequest, message)
}

/// What the answer is read as.
#[derive(Debug, Deserialize)]
struct AddedVoice {
    voice_id: String,
    #[serde(default)]
    requires_verification: bool,
}

/// A sample as it goes in the form.
struct Sample {
    file_name: String,
    mime: String,
    bytes: Vec<u8>,
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.to_string_lossy(), |name| name.to_string_lossy())
        .into_owned()
}

fn megabytes(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

/// Refuses what cannot succeed without reading any audio: no sample, a file that is not audio,
/// missing, empty, or too much audio overall. Returns the size of each sample.
async fn check_samples(samples: &[LocalFile]) -> Result<Vec<u64>, ProviderError> {
    if samples.is_empty() {
        return Err(invalid(
            "at least one voice sample is needed to clone a voice".to_owned(),
        ));
    }
    let mut sizes = Vec::with_capacity(samples.len());
    let mut total: u64 = 0;
    for sample in samples {
        let name = display_name(&sample.path);
        let is_audio = sample
            .mime
            .strip_prefix("audio/")
            .is_some_and(|subtype| !subtype.is_empty());
        if !is_audio {
            return Err(invalid(format!(
                "the voice sample {name} is not an audio file ({})",
                sample.mime
            )));
        }
        let size = tokio::fs::metadata(&sample.path)
            .await
            .map_err(|err| invalid(format!("cannot read the voice sample {name}: {err}")))?
            .len();
        if size == 0 {
            return Err(invalid(format!("the voice sample {name} is empty")));
        }
        total = total.saturating_add(size);
        if total > MAX_CLONE_SAMPLES_BYTES {
            return Err(invalid(format!(
                "the voice samples weigh more than {} MB, the most that is sent to clone a voice",
                megabytes(MAX_CLONE_SAMPLES_BYTES)
            )));
        }
        sizes.push(size);
    }
    Ok(sizes)
}

/// Reads the samples. A file that grew since it was measured cannot get past the cap.
async fn read_samples(samples: &[LocalFile]) -> Result<Vec<Sample>, ProviderError> {
    let mut read = Vec::with_capacity(samples.len());
    let mut total: u64 = 0;
    for sample in samples {
        let name = display_name(&sample.path);
        let bytes = tokio::fs::read(&sample.path)
            .await
            .map_err(|err| invalid(format!("cannot read the voice sample {name}: {err}")))?;
        total = total.saturating_add(bytes.len() as u64);
        if bytes.is_empty() || total > MAX_CLONE_SAMPLES_BYTES {
            return Err(invalid(format!(
                "the voice sample {name} changed while it was being read"
            )));
        }
        read.push(Sample {
            file_name: name,
            mime: sample.mime.clone(),
            bytes,
        });
    }
    Ok(read)
}

fn form(
    name: &str,
    description: Option<&str>,
    remove_background_noise: bool,
    samples: Vec<Sample>,
) -> Result<Form, ProviderError> {
    let mut form = Form::new().text("name", name.to_owned()).text(
        "remove_background_noise",
        if remove_background_noise {
            "true"
        } else {
            "false"
        },
    );
    if let Some(description) = description {
        form = form.text("description", description.to_owned());
    }
    for sample in samples {
        let part = Part::bytes(sample.bytes)
            .file_name(sample.file_name)
            .mime_str(&sample.mime)
            .map_err(|_| invalid("a voice sample has an unusable media type".to_owned()))?;
        form = form.part("files", part);
    }
    Ok(form)
}

/// Creates a voice called `name` from `samples`.
pub(super) async fn clone_voice(
    adapter: &ElevenLabsAdapter,
    key: &SecretString,
    http: &HttpClient,
    name: &str,
    samples: &[LocalFile],
    description: Option<&str>,
    remove_background_noise: bool,
) -> Result<String, ProviderError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("the voice name is empty".to_owned()));
    }
    check_samples(samples).await?;
    let description = description.map(str::trim).filter(|text| !text.is_empty());
    let form = form(
        name,
        description,
        remove_background_noise,
        read_samples(samples).await?,
    )?;
    let url = format!("{}/v1/voices/add", adapter.config().base_url);

    let request = authorize(
        http.post(&url, adapter.config().request_timeout)
            .multipart(form),
        key,
    )?;
    let response = send_classified(request, CallKind::Paid).await?;
    let response = ensure_success_with(response, map_voice_creation_error).await?;
    let added: AddedVoice = read_json(response, "ElevenLabs", CallKind::Paid).await?;

    let voice_id = checked_voice_id(&added.voice_id)?;
    if added.requires_verification {
        // Created, but not usable before the owner verifies it (typically because the samples
        // match a protected voice). Handing the id over would only postpone a failure.
        return Err(invalid(format!(
            "ElevenLabs created the voice {voice_id} but it requires verification before it can \
             be used: verify it on elevenlabs.io, or use other samples"
        ))
        .with_provider_code(REQUIRES_VERIFICATION_CODE));
    }
    Ok(voice_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &tempfile::TempDir, name: &str, bytes: &[u8], mime: &str) -> LocalFile {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        LocalFile {
            path,
            blake3: "0".repeat(64),
            mime: mime.to_owned(),
        }
    }

    #[tokio::test]
    async fn samples_are_checked_without_reading_them() {
        let dir = tempfile::tempdir().unwrap();
        let a = file(&dir, "a.mp3", b"abc", "audio/mpeg");
        let b = file(&dir, "b.wav", b"defgh", "audio/wav");
        assert_eq!(check_samples(&[a.clone(), b]).await.unwrap(), [3, 5]);

        for (samples, fragment) in [
            (vec![], "at least one"),
            (
                vec![file(&dir, "p.png", b"x", "image/png")],
                "not an audio file (image/png)",
            ),
            (
                vec![file(&dir, "n.mp3", b"x", "audio/")],
                "not an audio file",
            ),
            (vec![file(&dir, "e.mp3", b"", "audio/mpeg")], "empty"),
            (
                vec![LocalFile {
                    path: dir.path().join("gone.mp3"),
                    ..a
                }],
                "gone.mp3",
            ),
        ] {
            let err = check_samples(&samples).await.unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
            assert!(
                err.message.contains(fragment),
                "{fragment}: {}",
                err.message
            );
        }
    }

    #[tokio::test]
    async fn the_cap_is_on_the_total_and_names_the_limit_in_megabytes() {
        let dir = tempfile::tempdir().unwrap();
        let sparse = |name: &str, len: u64| {
            let path = dir.path().join(name);
            std::fs::File::create(&path).unwrap().set_len(len).unwrap();
            LocalFile {
                path,
                blake3: "0".repeat(64),
                mime: "audio/mpeg".to_owned(),
            }
        };
        let at_cap = sparse("cap.mp3", MAX_CLONE_SAMPLES_BYTES);
        assert!(check_samples(std::slice::from_ref(&at_cap)).await.is_ok());
        let one = sparse("one.mp3", 1);
        let err = check_samples(&[at_cap, one]).await.unwrap_err();
        assert!(err.message.contains("50 MB"), "{}", err.message);
    }

    #[tokio::test]
    async fn samples_are_read_with_their_file_name_and_type() {
        let dir = tempfile::tempdir().unwrap();
        let a = file(&dir, "voix papa.mp3", b"abc", "audio/mpeg");
        let read = read_samples(&[a]).await.unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].file_name, "voix papa.mp3");
        assert_eq!(read[0].mime, "audio/mpeg");
        assert_eq!(read[0].bytes, b"abc");
    }
}
