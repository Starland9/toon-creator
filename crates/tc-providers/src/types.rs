//! Provider-independent requests and results (contracts/provider-adapter.md section 1).
//!
//! The engine builds a [`GenRequest`] without knowing which service will run it; an adapter turns
//! it into the provider's own call and gives back a [`Submission`] (done, or queued remotely).
//! Requests are serializable (camelCase JSON) because the job queue stores them without secrets
//! (`jobs.request_json`); results are not, except the [`RemoteHandle`] kept in `jobs.remote_json`.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tc_domain::{Capability, LanguageTag, UsdMicros, VoiceSettings, WordTiming};

use crate::error::ProviderError;

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

/// A local media file handed to an adapter (reference image, clip, voice track).
///
/// `blake3` is the hex digest of the content: it keys the upload cache and the generation
/// fingerprint (content, never path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFile {
    /// Where the file is.
    pub path: PathBuf,
    /// Lowercase hex BLAKE3 digest of the content.
    pub blake3: String,
    /// Media type (`image/png`, `audio/mpeg`...), from the magic bytes, else the extension.
    pub mime: String,
}

impl LocalFile {
    /// Reads `path` once to compute its BLAKE3 digest and sniff its media type.
    ///
    /// Blocking I/O: call it from `spawn_blocking` for large files in async code.
    ///
    /// # Errors
    /// The file cannot be opened or read.
    pub fn from_path(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let mut file = std::fs::File::open(path)?;
        let mut head = [0_u8; SNIFF_BYTES];
        let head_len = read_up_to(&mut file, &mut head)?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(&head[..head_len]);
        if head_len == head.len() {
            hasher.update_reader(&mut file)?;
        }
        let extension = path.extension().and_then(|e| e.to_str());
        Ok(Self {
            path: path.to_path_buf(),
            blake3: hasher.finalize().to_hex().to_string(),
            mime: sniff_mime(&head[..head_len], extension).to_owned(),
        })
    }
}

/// Bytes of a file looked at to guess its type.
const SNIFF_BYTES: usize = 16;

/// Fills `buf` as far as the file allows; returns how many bytes were read.
fn read_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Media type of a file from its first bytes, falling back to its extension, then to
/// `application/octet-stream`.
#[must_use]
pub fn sniff_mime(head: &[u8], extension: Option<&str>) -> &'static str {
    if let Some(mime) = mime_from_magic(head) {
        return mime;
    }
    let extension = extension.map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

fn mime_from_magic(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if head.len() >= 12 && head.starts_with(b"RIFF") {
        match &head[8..12] {
            b"WEBP" => return Some("image/webp"),
            b"WAVE" => return Some("audio/wav"),
            _ => {}
        }
    }
    if head.starts_with(b"ID3") {
        return Some("audio/mpeg");
    }
    // MPEG audio frame sync (11 bits) with the Layer III bits.
    if head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE6 == 0xE2 {
        return Some("audio/mpeg");
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return Some(match &head[8..12] {
            b"M4A " | b"M4B " => "audio/mp4",
            b"qt  " => "video/quicktime",
            _ => "video/mp4",
        });
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("video/webm");
    }
    if head.starts_with(b"OggS") {
        return Some("audio/ogg");
    }
    if head.starts_with(b"fLaC") {
        return Some("audio/flac");
    }
    None
}

/// A generation request, independent of the provider (constitution I).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum GenRequest {
    /// Script (strict JSON output).
    Text(TextRequest),
    /// Key image with references.
    Image(ImageRequest),
    /// Image to silent clip.
    Video(VideoRequest),
    /// Timestamped speech synthesis.
    Voice(VoiceRequest),
    /// Clip + voice to lip-synced clip.
    LipSync(LipSyncRequest),
    /// Background music.
    Music(MusicRequest),
    /// Sound effect.
    Sfx(SfxRequest),
}

impl GenRequest {
    /// The pipeline step this request belongs to (an adapter must support it).
    #[must_use]
    pub fn capability(&self) -> Capability {
        match self {
            Self::Text(_) => Capability::Text,
            Self::Image(_) => Capability::Image,
            Self::Video(_) => Capability::Video,
            Self::Voice(_) => Capability::Voice,
            Self::LipSync(_) => Capability::LipSync,
            Self::Music(_) => Capability::Music,
            Self::Sfx(_) => Capability::Sfx,
        }
    }
}

/// Script request: the model must answer with JSON matching `json_schema`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextRequest {
    /// System message.
    pub system: String,
    /// User message.
    pub user: String,
    /// Name of the schema (sent to the provider's structured-output option).
    pub schema_name: String,
    /// JSON Schema of the expected answer.
    pub json_schema: serde_json::Value,
    /// Output token budget.
    pub max_output_tokens: u32,
}

/// Key image request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageRequest {
    /// What to draw.
    pub prompt: String,
    /// Reference images (characters, set), in order.
    pub references: Vec<LocalFile>,
    /// Aspect ratio such as `"9:16"`.
    pub aspect_ratio: String,
    /// Seed, when the model supports one.
    pub seed: Option<u64>,
}

/// Image-to-video request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoRequest {
    /// The first frame.
    pub start_image: LocalFile,
    /// Motion description.
    pub prompt: String,
    /// Wanted duration in seconds (the adapter clamps it to the model's limits).
    pub duration_s: f32,
    /// Resolution tier (`"720p"`), `None` for the model's default.
    pub resolution: Option<String>,
}

/// Speech synthesis request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceRequest {
    /// Voice identifier at the provider.
    pub voice_id: String,
    /// Text to speak.
    pub text: String,
    /// Stability, speed...
    pub settings: VoiceSettings,
    /// Language of the text.
    pub language: LanguageTag,
}

/// Lip-sync request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LipSyncRequest {
    /// The silent clip.
    pub video: LocalFile,
    /// The voice track.
    pub audio: LocalFile,
}

/// Music request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicRequest {
    /// Style description.
    pub prompt: String,
    /// Wanted duration in seconds.
    pub duration_s: f32,
    /// No vocals.
    pub instrumental: bool,
}

/// Sound effect request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SfxRequest {
    /// What the sound is.
    pub prompt: String,
    /// Wanted duration in seconds.
    pub duration_s: f32,
}

// ---------------------------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------------------------

/// A generated medium: a URL to download (fal) or the bytes themselves (ElevenLabs).
#[derive(Clone, PartialEq, Eq)]
pub enum MediaPayload {
    /// Short-lived URL: download it right away, without any authentication header.
    Url(String),
    /// The medium itself.
    Bytes {
        /// Content.
        bytes: Vec<u8>,
        /// Media type (`audio/mpeg`).
        mime: String,
    },
}

impl std::fmt::Debug for MediaPayload {
    /// Never prints the bytes.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Url(url) => f.debug_tuple("Url").field(url).finish(),
            Self::Bytes { bytes, mime } => f
                .debug_struct("Bytes")
                .field("len", &bytes.len())
                .field("mime", mime)
                .finish(),
        }
    }
}

/// What a finished generation produced.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GenOutput {
    /// The structured answer (Text).
    pub json: Option<serde_json::Value>,
    /// The generated media (everything but Text).
    pub media: Vec<MediaPayload>,
    /// Word timings (Voice).
    pub word_timings: Option<Vec<WordTiming>>,
    /// The cost billed, when the provider reports it.
    pub reported_cost: Option<UsdMicros>,
    /// The provider's usage block, kept for the ledger.
    pub raw_usage: Option<serde_json::Value>,
    /// The clip carries a sound track that cannot be turned off at the model
    /// (`ModelSpec.strip_audio`): the editing step drops it.
    pub strip_audio: bool,
}

/// Outcome of a submission.
#[derive(Debug, Clone, PartialEq)]
pub enum Submission {
    /// Synchronous provider: the result is already there.
    Completed(GenOutput),
    /// Queued remotely: poll it.
    Queued(RemoteHandle),
}

/// Where a queued job lives at the provider. Stored in `jobs.remote_json` so that a restarted
/// app resumes polling instead of paying again. The URLs are the provider's own, never rebuilt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHandle {
    /// The provider's request identifier.
    pub request_id: String,
    /// Where to ask for the status.
    pub status_url: String,
    /// Where to read the result.
    pub response_url: String,
    /// Where to cancel, when the provider allows it.
    pub cancel_url: Option<String>,
}

/// One polling answer.
#[derive(Debug, Clone, PartialEq)]
pub enum PollOutcome {
    /// Still waiting or running.
    Pending {
        /// Position in the provider's queue, when known.
        queue_position: Option<u32>,
    },
    /// Done: the result has been read.
    Completed(GenOutput),
    /// The provider reports a failure for this job.
    Failed(ProviderError),
}

// ---------------------------------------------------------------------------------------------
// Voice library
// ---------------------------------------------------------------------------------------------

/// One page request of the voice listing (`VoiceLibrary::list_voices`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceQuery {
    /// Free-text search.
    pub search: Option<String>,
    /// Opaque cursor returned by the previous page.
    pub cursor: Option<String>,
}

/// A voice offered by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceInfo {
    /// Identifier to give to `VoiceRequest::voice_id`.
    pub voice_id: String,
    /// Display name.
    pub name: Option<String>,
    /// Provider labels (gender, accent, age...).
    pub labels: BTreeMap<String, String>,
    /// URL of a short audio sample.
    pub preview_url: Option<String>,
    /// Languages the voice is verified for (codes as the provider gives them).
    pub languages: Vec<String>,
}

/// One page of voices.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePage {
    /// The voices of this page.
    pub voices: Vec<VoiceInfo>,
    /// Cursor of the next page, `None` on the last one.
    pub next_cursor: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Voice design
// ---------------------------------------------------------------------------------------------

/// One voice proposed by a voice design call (`VoiceDesigner::design_previews`): a sample of
/// the voice speaking, and the identifier to give to `VoiceDesigner::save_designed` to keep it.
#[derive(Clone, PartialEq)]
pub struct DesignPreview {
    /// Identifier of the proposed voice at the provider (not a usable voice id until saved).
    pub generated_voice_id: String,
    /// The audio sample, decoded.
    pub audio: Vec<u8>,
    /// Media type of `audio` (`audio/mpeg`).
    pub mime: String,
    /// Length of the sample in seconds, when the provider says it.
    pub duration_s: Option<f32>,
}

impl std::fmt::Debug for DesignPreview {
    /// Never prints the audio bytes.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesignPreview")
            .field("generated_voice_id", &self.generated_voice_id)
            .field("audio_len", &self.audio.len())
            .field("mime", &self.mime)
            .field("duration_s", &self.duration_s)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn from_path_hashes_the_content_and_sniffs_the_magic_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[7_u8; 100_000]);
        // The extension lies: the content wins.
        let path = write(&dir, "image.jpg", &png);
        let file = LocalFile::from_path(&path).unwrap();
        assert_eq!(file.mime, "image/png");
        assert_eq!(file.blake3, blake3::hash(&png).to_hex().to_string());
        assert_eq!(file.path, path);
    }

    #[test]
    fn from_path_digest_is_the_content_not_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let a = LocalFile::from_path(write(&dir, "a.bin", b"same bytes")).unwrap();
        let b = LocalFile::from_path(write(&dir, "b.bin", b"same bytes")).unwrap();
        let c = LocalFile::from_path(write(&dir, "c.bin", b"other bytes")).unwrap();
        assert_eq!(a.blake3, b.blake3);
        assert_ne!(a.blake3, c.blake3);
        assert_eq!(a.blake3.len(), 64);
    }

    #[test]
    fn from_path_handles_short_and_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        let tiny = LocalFile::from_path(write(&dir, "tiny.mp3", b"ab")).unwrap();
        assert_eq!(tiny.blake3, blake3::hash(b"ab").to_hex().to_string());
        assert_eq!(tiny.mime, "audio/mpeg"); // extension fallback
        let empty = LocalFile::from_path(write(&dir, "empty", b"")).unwrap();
        assert_eq!(empty.blake3, blake3::hash(b"").to_hex().to_string());
        assert_eq!(empty.mime, "application/octet-stream");
        let missing = LocalFile::from_path(dir.path().join("nope.png"));
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn sniffing_covers_the_imported_media_types() {
        let cases: [(&[u8], &str); 12] = [
            (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "image/png"),
            (
                &[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10, b'J', b'F', b'I', b'F'],
                "image/jpeg",
            ),
            (b"RIFF\x24\0\0\0WEBPVP8 ", "image/webp"),
            (b"RIFF\x24\0\0\0WAVEfmt ", "audio/wav"),
            (b"ID3\x04\0\0\0\0\0\0", "audio/mpeg"),
            (&[0xFF, 0xFB, 0x90, 0x00], "audio/mpeg"),
            (b"\0\0\0\x20ftypM4A \0\0\0\0", "audio/mp4"),
            (b"\0\0\0\x20ftypisom\0\0\0\0", "video/mp4"),
            (b"\0\0\0\x14ftypqt  \0\0\0\0", "video/quicktime"),
            (&[0x1A, 0x45, 0xDF, 0xA3, 0x01], "video/webm"),
            (b"OggS\0\x02", "audio/ogg"),
            (b"GIF89a\x01\0", "image/gif"),
        ];
        for (head, expected) in cases {
            assert_eq!(sniff_mime(head, None), expected, "{head:?}");
        }
        // ADTS AAC (layer bits 00) is not MPEG Layer III.
        assert_eq!(
            sniff_mime(&[0xFF, 0xF1, 0x50], None),
            "application/octet-stream"
        );
        assert_eq!(sniff_mime(b"junk", Some("WAV")), "audio/wav");
        assert_eq!(sniff_mime(b"junk", Some("jpeg")), "image/jpeg");
        assert_eq!(sniff_mime(b"junk", Some("xyz")), "application/octet-stream");
    }

    #[test]
    fn requests_roundtrip_through_json_without_secrets() {
        let file = LocalFile {
            path: PathBuf::from("/ws/ep/ref.png"),
            blake3: "ab".repeat(32),
            mime: "image/png".into(),
        };
        let req = GenRequest::Video(VideoRequest {
            start_image: file,
            prompt: "He sighs".into(),
            duration_s: 4.5,
            resolution: Some("720p".into()),
        });
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["type"], "video");
        assert_eq!(json["startImage"]["mime"], "image/png");
        assert_eq!(json["durationS"], 4.5);
        let back: GenRequest = serde_json::from_value(json).unwrap();
        assert_eq!(back, req);
        assert_eq!(back.capability(), Capability::Video);

        let voice = GenRequest::Voice(VoiceRequest {
            voice_id: "v1".into(),
            text: "Bonjour".into(),
            settings: VoiceSettings::default(),
            language: LanguageTag::default(),
        });
        let back: GenRequest =
            serde_json::from_value(serde_json::to_value(&voice).unwrap()).unwrap();
        assert_eq!(back, voice);
        assert_eq!(voice.capability(), Capability::Voice);
    }

    #[test]
    fn every_request_reports_its_capability() {
        let file = || LocalFile {
            path: PathBuf::from("f"),
            blake3: String::new(),
            mime: String::new(),
        };
        let cases = [
            (
                GenRequest::Text(TextRequest {
                    system: String::new(),
                    user: String::new(),
                    schema_name: "s".into(),
                    json_schema: serde_json::json!({}),
                    max_output_tokens: 1,
                }),
                Capability::Text,
            ),
            (
                GenRequest::Image(ImageRequest {
                    prompt: String::new(),
                    references: vec![],
                    aspect_ratio: "9:16".into(),
                    seed: None,
                }),
                Capability::Image,
            ),
            (
                GenRequest::LipSync(LipSyncRequest {
                    video: file(),
                    audio: file(),
                }),
                Capability::LipSync,
            ),
            (
                GenRequest::Music(MusicRequest {
                    prompt: String::new(),
                    duration_s: 10.0,
                    instrumental: true,
                }),
                Capability::Music,
            ),
            (
                GenRequest::Sfx(SfxRequest {
                    prompt: String::new(),
                    duration_s: 1.0,
                }),
                Capability::Sfx,
            ),
        ];
        for (request, capability) in cases {
            assert_eq!(request.capability(), capability);
        }
    }

    #[test]
    fn media_payload_debug_hides_the_bytes() {
        let payload = MediaPayload::Bytes {
            bytes: vec![1, 2, 3, 4],
            mime: "audio/mpeg".into(),
        };
        let shown = format!("{payload:?}");
        assert!(shown.contains("len: 4"), "{shown}");
        assert!(!shown.contains("[1, 2"), "{shown}");
    }

    #[test]
    fn remote_handle_roundtrips_for_remote_json() {
        let handle = RemoteHandle {
            request_id: "r1".into(),
            status_url: "https://queue.fal.run/a/requests/r1/status".into(),
            response_url: "https://queue.fal.run/a/requests/r1".into(),
            cancel_url: None,
        };
        let json = serde_json::to_string(&handle).unwrap();
        assert!(json.contains("\"requestId\":\"r1\""), "{json}");
        assert_eq!(serde_json::from_str::<RemoteHandle>(&json).unwrap(), handle);
    }
}
