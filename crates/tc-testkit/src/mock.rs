//! Fake provider servers: no test ever calls a paid API (constitution IV).
//!
//! [`MockProviders::start`] starts three `wiremock` servers, one per provider, that speak the
//! shapes documented in `contracts/provider-adapter.md` and `research.md` (R2-R4): the real
//! path prefixes, the real authentication schemes and the real response bodies. Point the
//! adapters at them with [`MockProviders::adapters`] / [`MockProviders::registry`], or the whole
//! application with [`MockProviders::env_vars`] (`TOON_*_BASE_URL`).
//!
//! The `mount_*` helpers install the answer of one endpoint. A request that does not match
//! gets wiremock's `404`, so a missing or wrong `Authorization` header fails loudly instead of
//! being silently accepted:
//!
//! * OpenRouter: `Authorization: Bearer ...`;
//! * fal: `Authorization: Key ...` on the queue, storage initiation and pricing;
//! * ElevenLabs: an `xi-api-key` header;
//! * downloads of generated media and the `PUT` of an upload target must carry **no**
//!   credentials (a key must never reach a CDN): they answer `403` when one is sent.
//!
//! Mounting only affects the server it targets; use [`received_count`] to assert how many
//! requests reached an endpoint (for instance "the job was never submitted twice").

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tc_providers::ProviderRegistry;
use tc_providers::elevenlabs::{self, ElevenLabsAdapter, ElevenLabsConfig};
use tc_providers::fal::{self, DEFAULT_VERIFY_ENDPOINT_ID, FalAdapter, FalConfig};
use tc_providers::openrouter::{self, OpenRouterAdapter, OpenRouterConfig};
use wiremock::matchers::{
    header_exists, header_regex, method, path, path_regex, query_param, query_param_is_missing,
};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

use crate::fixtures::load_fixture;

/// `usage.cost` (USD) of every mocked chat completion.
pub const CHAT_COST_USD: f64 = 0.0123;
/// `id` of every mocked chat completion.
pub const CHAT_GENERATION_ID: &str = "gen-mock-0001";

/// Milliseconds the mocked voice spends on each character of the text.
const MS_PER_CHARACTER: u64 = 60;

const BEARER_AUTH: &str = r"^Bearer \S+";
const KEY_AUTH: &str = r"^Key \S+";

/// The three mocked providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MockProvider {
    /// Text (script) provider.
    OpenRouter,
    /// Voice, music and sound-effect provider.
    ElevenLabs,
    /// Image, video and lip-sync provider.
    Fal,
}

impl MockProvider {
    /// The three providers, in registration order.
    pub const ALL: [Self; 3] = [Self::OpenRouter, Self::ElevenLabs, Self::Fal];

    /// The provider id used in the catalog and the registry.
    pub const fn id(self) -> &'static str {
        match self {
            Self::OpenRouter => openrouter::PROVIDER_ID,
            Self::ElevenLabs => elevenlabs::PROVIDER_ID,
            Self::Fal => fal::PROVIDER_ID,
        }
    }

    /// The environment variable that points the adapter at another base URL.
    pub const fn base_url_env(self) -> &'static str {
        match self {
            Self::OpenRouter => openrouter::BASE_URL_ENV,
            Self::ElevenLabs => elevenlabs::BASE_URL_ENV,
            Self::Fal => fal::BASE_URL_ENV,
        }
    }

    /// The path prefix of the real API that the base URL includes (OpenRouter's `/api/v1`).
    const fn base_path(self) -> &'static str {
        match self {
            Self::OpenRouter => "/api/v1",
            Self::ElevenLabs | Self::Fal => "",
        }
    }
}

/// The three real adapters, configured against the mock servers.
#[derive(Debug, Clone)]
pub struct MockAdapters {
    /// OpenRouter adapter.
    pub openrouter: OpenRouterAdapter,
    /// ElevenLabs adapter (also a voice library).
    pub elevenlabs: ElevenLabsAdapter,
    /// fal adapter (verifies keys with the pricing of the default endpoint).
    pub fal: FalAdapter,
}

/// One wiremock server per provider, plus the state of the fake fal queue.
pub struct MockProviders {
    openrouter: MockServer,
    elevenlabs: MockServer,
    fal: MockServer,
    queue: Arc<FalQueue>,
}

impl MockProviders {
    /// Starts the three servers on free local ports.
    pub async fn start() -> Self {
        let (openrouter, elevenlabs, fal) = tokio::join!(
            MockServer::start(),
            MockServer::start(),
            MockServer::start()
        );
        Self {
            openrouter,
            elevenlabs,
            fal,
            queue: Arc::new(FalQueue::default()),
        }
    }

    /// The wiremock server of `provider`, for custom mounts and request inspection.
    pub fn server(&self, provider: MockProvider) -> &MockServer {
        match provider {
            MockProvider::OpenRouter => &self.openrouter,
            MockProvider::ElevenLabs => &self.elevenlabs,
            MockProvider::Fal => &self.fal,
        }
    }

    /// The base URL an adapter must be given, exactly as `TOON_<PROVIDER>_BASE_URL` would carry
    /// it: no trailing slash, and OpenRouter's `/api/v1` prefix included.
    pub fn base_url(&self, provider: MockProvider) -> String {
        format!("{}{}", self.server(provider).uri(), provider.base_path())
    }

    /// The three `TOON_*_BASE_URL` variables (OpenRouter, ElevenLabs, fal).
    pub fn env_vars(&self) -> Vec<(String, String)> {
        MockProvider::ALL
            .into_iter()
            .map(|provider| (provider.base_url_env().to_owned(), self.base_url(provider)))
            .collect()
    }

    /// The real adapters, pointed at the mock servers.
    pub fn adapters(&self) -> MockAdapters {
        MockAdapters {
            openrouter: OpenRouterAdapter::new(OpenRouterConfig::with_base_url(
                self.base_url(MockProvider::OpenRouter),
            )),
            elevenlabs: ElevenLabsAdapter::new(ElevenLabsConfig::with_base_url(
                self.base_url(MockProvider::ElevenLabs),
            )),
            fal: FalAdapter::new(
                FalConfig::with_base_url(self.base_url(MockProvider::Fal)),
                DEFAULT_VERIFY_ENDPOINT_ID,
            ),
        }
    }

    /// A registry of the three adapters (ElevenLabs also registered as the voice library).
    pub fn registry(&self) -> ProviderRegistry {
        let adapters = self.adapters();
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(adapters.openrouter));
        registry.register(Arc::new(adapters.fal));
        registry.register_with_voices(Arc::new(adapters.elevenlabs));
        registry
    }

    /// How many requests with this method and a path matching the regex reached `provider`'s
    /// server (see [`received_count`]).
    pub async fn received_count(
        &self,
        provider: MockProvider,
        http_method: &str,
        path_regex: &str,
    ) -> usize {
        received_count(self.server(provider), http_method, path_regex).await
    }

    // --- OpenRouter ----------------------------------------------------------------------------

    /// `GET /api/v1/key` answers with the `key_ok.json` fixture.
    pub async fn mount_openrouter_key_ok(&self) {
        Mock::given(method("GET"))
            .and(path("/api/v1/key"))
            .and(header_regex("authorization", BEARER_AUTH))
            .respond_with(json_response(
                200,
                &load_fixture("openrouter", "key_ok.json"),
            ))
            .mount(&self.openrouter)
            .await;
    }

    /// `POST /api/v1/chat/completions` answers with a completed chat whose message content is
    /// `content` serialized as a JSON string, `finish_reason: "stop"` and
    /// `usage.cost = `[`CHAT_COST_USD`].
    pub async fn mount_openrouter_chat_json(&self, content: Value) {
        Mock::given(method("POST"))
            .and(path("/api/v1/chat/completions"))
            .and(header_regex("authorization", BEARER_AUTH))
            .respond_with(json_response(200, &chat_completion_body(&content)))
            .mount(&self.openrouter)
            .await;
    }

    // --- ElevenLabs ----------------------------------------------------------------------------

    /// `GET /v1/user/subscription` answers with the `subscription_ok.json` fixture.
    pub async fn mount_elevenlabs_subscription_ok(&self) {
        Mock::given(method("GET"))
            .and(path("/v1/user/subscription"))
            .and(header_exists("xi-api-key"))
            .respond_with(json_response(
                200,
                &load_fixture("elevenlabs", "subscription_ok.json"),
            ))
            .mount(&self.elevenlabs)
            .await;
    }

    /// `GET /v2/voices` serves `pages` in order: the first when there is no `next_page_token`
    /// parameter, then each page when the token given by the previous page is sent back.
    ///
    /// # Panics
    /// When a page that is followed by another has no `next_page_token` string.
    pub async fn mount_elevenlabs_voices(&self, pages: &[Value]) {
        for (index, page) in pages.iter().enumerate() {
            let mock = Mock::given(method("GET"))
                .and(path("/v2/voices"))
                .and(header_exists("xi-api-key"));
            let mock = if index == 0 {
                mock.and(query_param_is_missing("next_page_token"))
            } else {
                let token = pages[index - 1]["next_page_token"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!(
                            "mount_elevenlabs_voices: page {} has no `next_page_token`, \
                         so page {index} cannot be reached",
                            index - 1
                        )
                    });
                mock.and(query_param("next_page_token", token))
            };
            mock.respond_with(json_response(200, page))
                .mount(&self.elevenlabs)
                .await;
        }
    }

    /// [`mount_elevenlabs_voices`](Self::mount_elevenlabs_voices) with the two recorded pages
    /// `voices_page1.json` and `voices_page2.json` (four voices).
    pub async fn mount_elevenlabs_voice_fixtures(&self) {
        let pages = [
            load_fixture("elevenlabs", "voices_page1.json"),
            load_fixture("elevenlabs", "voices_page2.json"),
        ];
        self.mount_elevenlabs_voices(&pages).await;
    }

    /// `POST /v1/text-to-speech/{voice_id}/with-timestamps` answers with `audio` (base64) and a
    /// character alignment of `text` (see [`alignment_for_text`]). Other voice ids are not
    /// served.
    pub async fn mount_elevenlabs_tts_ok(&self, voice_id: &str, audio: &[u8], text: &str) {
        Mock::given(method("POST"))
            .and(path(format!(
                "/v1/text-to-speech/{voice_id}/with-timestamps"
            )))
            .and(header_exists("xi-api-key"))
            .respond_with(json_response(200, &tts_with_timestamps_body(audio, text)))
            .mount(&self.elevenlabs)
            .await;
    }

    /// `POST /v1/sound-generation` answers with the binary `audio`.
    pub async fn mount_elevenlabs_sfx_ok(&self, audio: &[u8]) {
        self.mount_elevenlabs_binary("/v1/sound-generation", audio)
            .await;
    }

    /// `POST /v1/music` answers with the binary `audio`.
    pub async fn mount_elevenlabs_music_ok(&self, audio: &[u8]) {
        self.mount_elevenlabs_binary("/v1/music", audio).await;
    }

    async fn mount_elevenlabs_binary(&self, url_path: &str, audio: &[u8]) {
        Mock::given(method("POST"))
            .and(path(url_path))
            .and(header_exists("xi-api-key"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(audio.to_vec(), "audio/mpeg"))
            .mount(&self.elevenlabs)
            .await;
    }

    // --- fal -----------------------------------------------------------------------------------

    /// `GET /v1/models/pricing` answers with the `pricing_ok.json` fixture (whatever endpoint is
    /// asked): the free call that verifies a key.
    pub async fn mount_fal_pricing_ok(&self) {
        Mock::given(method("GET"))
            .and(path("/v1/models/pricing"))
            .and(header_regex("authorization", KEY_AUTH))
            .respond_with(json_response(200, &load_fixture("fal", "pricing_ok.json")))
            .mount(&self.fal)
            .await;
    }

    /// The two-step upload: `POST /storage/upload/initiate?storage_type=fal-cdn-v3` returns
    /// `{file_url, upload_url}` (both on this server, distinct for every upload, `file_url`
    /// ending with the requested `file_name`), and `PUT {upload_url}` accepts the bytes. The
    /// `PUT` answers `403` when it carries an `Authorization` header.
    pub async fn mount_fal_upload_ok(&self) {
        let base = self.fal.uri();
        let uploads = AtomicU64::new(0);
        let initiate = move |request: &Request| {
            let number = uploads.fetch_add(1, Ordering::SeqCst) + 1;
            let file_name = request
                .body_json::<Value>()
                .ok()
                .and_then(|body| body["file_name"].as_str().map(safe_file_name))
                .unwrap_or_else(|| "upload.bin".to_owned());
            ResponseTemplate::new(200).set_body_json(json!({
                "file_url": format!("{base}/files/uploaded/{number}/{file_name}"),
                "upload_url": format!("{base}/storage/upload-target/{number}"),
            }))
        };
        Mock::given(method("POST"))
            .and(path("/storage/upload/initiate"))
            .and(query_param("storage_type", "fal-cdn-v3"))
            .and(header_regex("authorization", KEY_AUTH))
            .respond_with(initiate)
            .mount(&self.fal)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(r"^/storage/upload-target/\d+$"))
            .respond_with(|request: &Request| {
                reject_credentials_or(request, ResponseTemplate::new(200))
            })
            .mount(&self.fal)
            .await;
    }

    /// A job queue for `endpoint_id` that always succeeds.
    ///
    /// * `POST /{endpoint_id}` returns `{request_id, status_url, response_url, cancel_url,
    ///   queue_position}` with a fresh id per submission. As on the real queue, the three URLs
    ///   keep only the first two segments of the endpoint id (`fal-ai/kling-video/requests/{id}`
    ///   for `fal-ai/kling-video/lipsync/audio-to-video`), so an adapter that rebuilds them
    ///   instead of reusing them is caught.
    /// * the first `GET status_url` of a job answers `202 {"status": "IN_QUEUE"}`, the following
    ///   ones `200 {"status": "COMPLETED"}` (no `error`);
    /// * `GET response_url` answers `result_json`; `PUT cancel_url` answers `202`.
    ///
    /// Several endpoints can be mounted; jobs only answer on the endpoint they were submitted to.
    pub async fn mount_fal_queue_success(&self, endpoint_id: &str, result_json: Value) {
        let requests_base = format!(
            "{}/{}/requests",
            self.fal.uri(),
            endpoint_id.split('/').take(2).collect::<Vec<_>>().join("/")
        );

        let submit = {
            let queue = Arc::clone(&self.queue);
            let endpoint = endpoint_id.to_owned();
            let requests_base = requests_base.clone();
            move |_: &Request| {
                let id = queue.submit(&endpoint);
                ResponseTemplate::new(200).set_body_json(json!({
                    "status": "IN_QUEUE",
                    "request_id": id,
                    "response_url": format!("{requests_base}/{id}"),
                    "status_url": format!("{requests_base}/{id}/status"),
                    "cancel_url": format!("{requests_base}/{id}/cancel"),
                    "queue_position": 0,
                }))
            }
        };
        Mock::given(method("POST"))
            .and(path(format!("/{endpoint_id}")))
            .and(header_regex("authorization", KEY_AUTH))
            .respond_with(submit)
            .mount(&self.fal)
            .await;

        let queue_request = |http_method, suffix| QueueRequest {
            queue: Arc::clone(&self.queue),
            endpoint: endpoint_id.to_owned(),
            http_method,
            suffix,
        };

        let status = {
            let queue = Arc::clone(&self.queue);
            move |request: &Request| {
                let id = job_id_of(request.url.path()).unwrap_or_default().to_owned();
                let response_url = format!("{requests_base}/{id}");
                if queue.is_first_poll(&id) {
                    ResponseTemplate::new(202).set_body_json(json!({
                        "status": "IN_QUEUE",
                        "queue_position": 0,
                        "response_url": response_url,
                    }))
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "status": "COMPLETED",
                        "request_id": id,
                        "response_url": response_url,
                        "logs": null,
                        "metrics": {"inference_time": 1.5},
                    }))
                }
            }
        };
        Mock::given(queue_request("GET", Some("status")))
            .and(header_regex("authorization", KEY_AUTH))
            .respond_with(status)
            .mount(&self.fal)
            .await;
        Mock::given(queue_request("GET", None))
            .and(header_regex("authorization", KEY_AUTH))
            .respond_with(json_response(200, &result_json))
            .mount(&self.fal)
            .await;
        Mock::given(queue_request("PUT", Some("cancel")))
            .and(header_regex("authorization", KEY_AUTH))
            .respond_with(json_response(
                202,
                &json!({"status": "CANCELLATION_REQUESTED"}),
            ))
            .mount(&self.fal)
            .await;
    }

    /// `GET {url_path}` on the fal server returns `bytes` with a content type guessed from the
    /// extension, the way a CDN serves a generated file (see [`media_url`](Self::media_url)).
    /// Answers `403` when the request carries an `Authorization` header: downloads must not send
    /// the key.
    pub async fn mount_media_file(&self, url_path: &str, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        let mime = mime_for(url_path);
        Mock::given(method("GET"))
            .and(path(url_path))
            .respond_with(move |request: &Request| {
                reject_credentials_or(
                    request,
                    ResponseTemplate::new(200).set_body_raw(bytes.clone(), mime),
                )
            })
            .mount(&self.fal)
            .await;
    }

    /// The absolute URL of a path served by [`mount_media_file`](Self::mount_media_file).
    pub fn media_url(&self, url_path: &str) -> String {
        format!("{}{url_path}", self.fal.uri())
    }
}

/// How many requests with `http_method` and a path matching `path_regex` (unanchored: write
/// `^...$` to anchor) a wiremock server has received, whatever it answered.
///
/// # Panics
/// On an invalid method or regex.
pub async fn received_count(
    server: &MockServer,
    http_method: &str,
    path_regex_pattern: &str,
) -> usize {
    let by_method = method(http_method);
    let by_path = path_regex(path_regex_pattern);
    server
        .received_requests()
        .await
        .expect("request recording is enabled on MockServer::start")
        .iter()
        .filter(|request| by_method.matches(request) && by_path.matches(request))
        .count()
}

// -------------------------------------------------------------------------------------------------
// Bodies
// -------------------------------------------------------------------------------------------------

/// A completed OpenRouter chat whose assistant message is `content` as a JSON string.
pub fn chat_completion_body(content: &Value) -> Value {
    json!({
        "id": CHAT_GENERATION_ID,
        "object": "chat.completion",
        "created": 1_796_000_000_u64,
        "model": "mock/script-model",
        "provider": "Mock",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "native_finish_reason": "stop",
            "message": {"role": "assistant", "content": content.to_string()},
        }],
        "usage": {
            "prompt_tokens": 1200,
            "completion_tokens": 800,
            "total_tokens": 2000,
            "cost": CHAT_COST_USD,
        },
    })
}

/// The `with-timestamps` TTS answer: base64 audio plus the alignment of `text`, repeated as
/// `normalized_alignment`.
pub fn tts_with_timestamps_body(audio: &[u8], text: &str) -> Value {
    let alignment = alignment_for_text(text);
    json!({
        "audio_base64": base64_encode(audio),
        "alignment": alignment,
        "normalized_alignment": alignment,
    })
}

/// A per-character alignment of `text` (spaces included, 60 ms per character, no gap between
/// characters), in ElevenLabs' shape.
pub fn alignment_for_text(text: &str) -> Value {
    let characters: Vec<String> = text.chars().map(String::from).collect();
    let seconds = |ms: u64| -> f64 {
        // Lengths of test strings are tiny: the conversion to f64 is exact.
        f64::from(u32::try_from(ms).unwrap_or(u32::MAX)) / 1000.0
    };
    let starts: Vec<f64> = (0..characters.len() as u64)
        .map(|i| seconds(i * MS_PER_CHARACTER))
        .collect();
    let ends: Vec<f64> = (1..=characters.len() as u64)
        .map(|i| seconds(i * MS_PER_CHARACTER))
        .collect();
    json!({
        "characters": characters,
        "character_start_times_seconds": starts,
        "character_end_times_seconds": ends,
    })
}

/// Standard base64 (RFC 4648, with padding): the TTS answer carries its audio this way and the
/// workspace has no base64 dependency to borrow.
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let group = (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]);
        let sextet = |shift: u32| char::from(ALPHABET[(group >> shift) as usize & 0x3F]);
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if chunk.len() > 1 { sextet(6) } else { '=' });
        out.push(if chunk.len() > 2 { sextet(0) } else { '=' });
    }
    out
}

// -------------------------------------------------------------------------------------------------
// Internals
// -------------------------------------------------------------------------------------------------

fn json_response(status: u16, body: &Value) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(body)
}

/// `403` when the request carries credentials, `ok` otherwise.
fn reject_credentials_or(request: &Request, ok: ResponseTemplate) -> ResponseTemplate {
    if request.headers.contains_key("authorization") {
        ResponseTemplate::new(403).set_body_json(
            json!({"detail": "credentials must not be sent to a media or upload URL"}),
        )
    } else {
        ok
    }
}

fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "upload.bin".to_owned()
    } else {
        cleaned
    }
}

fn mime_for(url_path: &str) -> &'static str {
    match url_path
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// Jobs submitted to the fake fal queue: which endpoint each belongs to, and whether it has
/// already been polled once.
#[derive(Default)]
struct FalQueue {
    next_id: AtomicU64,
    jobs: Mutex<HashMap<String, QueuedJob>>,
}

struct QueuedJob {
    endpoint: String,
    polled: bool,
}

impl FalQueue {
    fn jobs(&self) -> std::sync::MutexGuard<'_, HashMap<String, QueuedJob>> {
        self.jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn submit(&self, endpoint: &str) -> String {
        let id = format!(
            "mock-req-{:04}",
            self.next_id.fetch_add(1, Ordering::SeqCst) + 1
        );
        self.jobs().insert(
            id.clone(),
            QueuedJob {
                endpoint: endpoint.to_owned(),
                polled: false,
            },
        );
        id
    }

    fn endpoint_of(&self, id: &str) -> Option<String> {
        self.jobs().get(id).map(|job| job.endpoint.clone())
    }

    /// `true` for the first poll of a job (which it records), `false` afterwards.
    fn is_first_poll(&self, id: &str) -> bool {
        self.jobs()
            .get_mut(id)
            .is_some_and(|job| !std::mem::replace(&mut job.polled, true))
    }
}

/// `(job id, suffix)` of a `.../requests/{id}[/{suffix}]` path.
fn parse_request_path(url_path: &str) -> Option<(&str, Option<&str>)> {
    let segments: Vec<&str> = url_path.trim_start_matches('/').split('/').collect();
    let at = segments.iter().position(|segment| *segment == "requests")?;
    if segments.len() > at + 3 {
        return None;
    }
    Some((segments.get(at + 1)?, segments.get(at + 2).copied()))
}

fn job_id_of(url_path: &str) -> Option<&str> {
    parse_request_path(url_path).map(|(id, _)| id)
}

/// Matches a request about a job of one endpoint: `{method} .../requests/{id}[/{suffix}]` where
/// the id was handed out for that endpoint.
struct QueueRequest {
    queue: Arc<FalQueue>,
    endpoint: String,
    http_method: &'static str,
    suffix: Option<&'static str>,
}

impl Match for QueueRequest {
    fn matches(&self, request: &Request) -> bool {
        request.method.as_str() == self.http_method
            && parse_request_path(request.url.path()).is_some_and(|(id, suffix)| {
                suffix == self.suffix
                    && self.queue.endpoint_of(id).as_deref() == Some(self.endpoint.as_str())
            })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use secrecy::SecretString;
    use serde_json::{Value, json};
    use tc_domain::ProviderId;
    use tc_providers::openrouter::OpenRouterConfig;
    use tc_providers::{HttpClient, ProviderAdapter, VoiceLibrary, VoiceQuery};

    use super::*;
    use crate::audit::test_keys;

    fn client() -> reqwest::Client {
        reqwest::Client::new()
    }

    fn secret(key: &str) -> SecretString {
        SecretString::from(key)
    }

    async fn json_of(response: reqwest::Response) -> Value {
        response.json().await.expect("a JSON body")
    }

    // --- the three servers and how the adapters reach them -----------------------------------

    #[tokio::test]
    async fn the_servers_have_distinct_addresses_and_the_real_path_prefixes() {
        let mocks = MockProviders::start().await;
        let urls: Vec<String> = MockProvider::ALL
            .into_iter()
            .map(|p| mocks.base_url(p))
            .collect();
        assert!(
            urls.iter().all(|u| u.starts_with("http://127.0.0.1:")),
            "{urls:?}"
        );
        assert_eq!(
            urls.iter().collect::<std::collections::BTreeSet<_>>().len(),
            3,
            "{urls:?}"
        );
        assert!(
            mocks
                .base_url(MockProvider::OpenRouter)
                .ends_with("/api/v1")
        );
        assert!(!mocks.base_url(MockProvider::ElevenLabs).ends_with('/'));
        assert!(!mocks.base_url(MockProvider::Fal).ends_with('/'));
        assert_eq!(MockProvider::OpenRouter.id(), "openrouter");
        assert_eq!(MockProvider::ElevenLabs.id(), "elevenlabs");
        assert_eq!(MockProvider::Fal.id(), "fal");
    }

    #[tokio::test]
    async fn env_vars_are_the_three_base_url_variables_the_adapters_read() {
        let mocks = MockProviders::start().await;
        let vars = mocks.env_vars();
        let names: Vec<&str> = vars.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "TOON_OPENROUTER_BASE_URL",
                "TOON_ELEVENLABS_BASE_URL",
                "TOON_FAL_BASE_URL"
            ]
        );
        let lookup = |name: &str| {
            vars.iter()
                .find(|(var, _)| var == name)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            OpenRouterConfig::from_lookup(lookup).base_url,
            mocks.base_url(MockProvider::OpenRouter)
        );
        assert_eq!(
            tc_providers::elevenlabs::ElevenLabsConfig::from_lookup(lookup).base_url,
            mocks.base_url(MockProvider::ElevenLabs)
        );
        assert_eq!(
            tc_providers::fal::FalConfig::from_lookup(lookup),
            tc_providers::fal::FalConfig::with_base_url(mocks.base_url(MockProvider::Fal))
        );
    }

    #[tokio::test]
    async fn the_registry_holds_the_three_adapters_and_the_voice_library() {
        let mocks = MockProviders::start().await;
        let registry = mocks.registry();
        let ids: Vec<String> = registry.ids().iter().map(ToString::to_string).collect();
        assert_eq!(ids, ["elevenlabs", "fal", "openrouter"]);
        let eleven = ProviderId::new("elevenlabs").unwrap();
        assert!(registry.voice_library(&eleven).is_some());
        assert!(
            registry
                .voice_library(&ProviderId::new("fal").unwrap())
                .is_none()
        );
    }

    // --- OpenRouter ----------------------------------------------------------------------------

    #[tokio::test]
    async fn the_openrouter_adapter_verifies_its_key_against_the_mock() {
        let mocks = MockProviders::start().await;
        mocks.mount_openrouter_key_ok().await;
        let http = HttpClient::new().unwrap();

        let status = mocks
            .adapters()
            .openrouter
            .verify_key(&secret(test_keys().openrouter), &http)
            .await
            .unwrap();

        assert_eq!(status.label.as_deref(), Some("Toon Creator"));
        assert_eq!(
            mocks
                .received_count(MockProvider::OpenRouter, "GET", "^/api/v1/key$")
                .await,
            1
        );
    }

    #[tokio::test]
    async fn the_chat_mock_answers_with_the_json_as_message_content_and_a_cost() {
        let mocks = MockProviders::start().await;
        let script = json!({"title": "Le téléphone rose", "shots": [{"n": 1}]});
        mocks.mount_openrouter_chat_json(script.clone()).await;
        let url = format!(
            "{}/chat/completions",
            mocks.base_url(MockProvider::OpenRouter)
        );

        let response = client()
            .post(&url)
            .header(
                "authorization",
                format!("Bearer {}", test_keys().openrouter),
            )
            .json(&json!({"model": "any", "messages": []}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let body = json_of(response).await;

        let content = body["choices"][0]["message"]["content"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(content).unwrap(), script);
        assert_eq!(body["choices"][0]["finish_reason"], "stop");
        assert!(body["usage"]["cost"].as_f64().unwrap() > 0.0);
        assert!(body["id"].is_string());

        let anonymous = client().post(&url).json(&json!({})).send().await.unwrap();
        assert_eq!(
            anonymous.status().as_u16(),
            404,
            "a request without a key is not served"
        );
    }

    // --- ElevenLabs ----------------------------------------------------------------------------

    #[tokio::test]
    async fn the_elevenlabs_adapter_verifies_its_key_against_the_mock() {
        let mocks = MockProviders::start().await;
        mocks.mount_elevenlabs_subscription_ok().await;
        let http = HttpClient::new().unwrap();

        let status = mocks
            .adapters()
            .elevenlabs
            .verify_key(&secret(test_keys().elevenlabs), &http)
            .await
            .unwrap();

        assert!(status.detail.unwrap().contains("starter"));
    }

    #[tokio::test]
    async fn the_voice_listing_returns_two_pages_chained_by_their_cursor() {
        let mocks = MockProviders::start().await;
        mocks.mount_elevenlabs_voice_fixtures().await;
        let http = HttpClient::new().unwrap();
        let eleven = mocks.adapters().elevenlabs;
        let key = secret(test_keys().elevenlabs);

        let first = eleven
            .list_voices(&key, &http, VoiceQuery::default())
            .await
            .unwrap();
        assert_eq!(first.voices.len(), 2);
        assert_eq!(first.voices[0].name.as_deref(), Some("Rachel"));
        let cursor = first.next_cursor.expect("a second page");

        let second = eleven
            .list_voices(
                &key,
                &http,
                VoiceQuery {
                    cursor: Some(cursor),
                    search: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(second.voices.len(), 2);
        assert_eq!(second.voices[0].voice_id, "bare-voice-id-001");
        assert_eq!(second.next_cursor, None);
    }

    #[tokio::test]
    async fn custom_voice_pages_are_chained_in_order() {
        let mocks = MockProviders::start().await;
        let page = |ids: &[&str], token: Option<&str>| {
            json!({
                "voices": ids.iter().map(|id| json!({"voice_id": id})).collect::<Vec<_>>(),
                "has_more": token.is_some(),
                "next_page_token": token,
            })
        };
        mocks
            .mount_elevenlabs_voices(&[
                page(&["a1", "a2"], Some("tok-1")),
                page(&["b1"], Some("tok-2")),
                page(&["c1", "c2", "c3"], None),
            ])
            .await;
        let http = HttpClient::new().unwrap();
        let eleven = mocks.adapters().elevenlabs;
        let key = secret(test_keys().elevenlabs);

        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let page = eleven
                .list_voices(
                    &key,
                    &http,
                    VoiceQuery {
                        cursor: cursor.clone(),
                        search: None,
                    },
                )
                .await
                .unwrap();
            seen.extend(page.voices.into_iter().map(|v| v.voice_id));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(seen, ["a1", "a2", "b1", "c1", "c2", "c3"]);
    }

    #[tokio::test]
    #[should_panic(expected = "next_page_token")]
    async fn a_page_without_a_token_cannot_be_followed_by_another_page() {
        let mocks = MockProviders::start().await;
        mocks
            .mount_elevenlabs_voices(&[json!({"voices": []}), json!({"voices": []})])
            .await;
    }

    #[tokio::test]
    async fn the_tts_mock_returns_base64_audio_and_a_character_alignment() {
        let mocks = MockProviders::start().await;
        let audio = b"ID3-fake-mp3-bytes".to_vec();
        let text = "Bonjour tout le monde";
        mocks.mount_elevenlabs_tts_ok("voice-x", &audio, text).await;
        let base = mocks.base_url(MockProvider::ElevenLabs);
        let url =
            format!("{base}/v1/text-to-speech/voice-x/with-timestamps?output_format=mp3_44100_128");

        let response = client()
            .post(&url)
            .header("xi-api-key", test_keys().elevenlabs)
            .json(&json!({"text": text, "model_id": "m"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let body = json_of(response).await;

        assert_eq!(body["audio_base64"], base64_encode(&audio));
        let alignment = &body["alignment"];
        let chars = alignment["characters"].as_array().unwrap();
        assert_eq!(chars.len(), text.chars().count());
        assert_eq!(chars[0], "B");
        let starts = alignment["character_start_times_seconds"]
            .as_array()
            .unwrap();
        let ends = alignment["character_end_times_seconds"].as_array().unwrap();
        assert_eq!(starts.len(), chars.len());
        assert_eq!(ends.len(), chars.len());
        for i in 0..chars.len() {
            let (s, e) = (starts[i].as_f64().unwrap(), ends[i].as_f64().unwrap());
            assert!(e > s, "character {i}");
            if i > 0 {
                assert!(s >= ends[i - 1].as_f64().unwrap() - 1e-9, "character {i}");
            }
        }
        assert_eq!(body["normalized_alignment"], body["alignment"]);

        let other_voice = client()
            .post(format!("{base}/v1/text-to-speech/other/with-timestamps"))
            .header("xi-api-key", test_keys().elevenlabs)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(other_voice.status().as_u16(), 404);
    }

    #[tokio::test]
    async fn the_sfx_and_music_mocks_return_binary_audio() {
        let mocks = MockProviders::start().await;
        mocks.mount_elevenlabs_sfx_ok(b"sfx-bytes").await;
        mocks.mount_elevenlabs_music_ok(b"music-bytes").await;
        let base = mocks.base_url(MockProvider::ElevenLabs);

        for (path, expected) in [
            (
                "/v1/sound-generation?output_format=mp3_44100_128",
                &b"sfx-bytes"[..],
            ),
            ("/v1/music", &b"music-bytes"[..]),
        ] {
            let response = client()
                .post(format!("{base}{path}"))
                .header("xi-api-key", test_keys().elevenlabs)
                .json(&json!({"prompt": "x"}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status().as_u16(), 200, "{path}");
            assert_eq!(response.headers()["content-type"], "audio/mpeg");
            assert_eq!(response.bytes().await.unwrap().as_ref(), expected);
        }
    }

    #[test]
    fn base64_matches_the_rfc_4648_vectors() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(plain.as_bytes()), encoded);
        }
        assert_eq!(base64_encode(&[0xFB, 0xFF, 0xBF]), "+/+/");
    }

    // --- fal -----------------------------------------------------------------------------------

    #[tokio::test]
    async fn the_fal_adapter_verifies_its_key_against_the_pricing_mock() {
        let mocks = MockProviders::start().await;
        mocks.mount_fal_pricing_ok().await;
        let http = HttpClient::new().unwrap();

        let status = mocks
            .adapters()
            .fal
            .verify_key(&secret(test_keys().fal), &http)
            .await;

        assert!(status.is_ok(), "{status:?}");
        assert_eq!(
            mocks
                .received_count(MockProvider::Fal, "GET", "^/v1/models/pricing$")
                .await,
            1
        );
    }

    #[tokio::test]
    async fn an_upload_is_initiated_then_put_without_credentials() {
        let mocks = MockProviders::start().await;
        mocks.mount_fal_upload_ok().await;
        let base = mocks.base_url(MockProvider::Fal);
        let c = client();

        let initiate = c
            .post(format!(
                "{base}/storage/upload/initiate?storage_type=fal-cdn-v3"
            ))
            .header("authorization", format!("Key {}", test_keys().fal))
            .json(&json!({"content_type": "image/png", "file_name": "ref-01.png"}))
            .send()
            .await
            .unwrap();
        assert_eq!(initiate.status().as_u16(), 200);
        let body = json_of(initiate).await;
        let file_url = body["file_url"].as_str().unwrap();
        let upload_url = body["upload_url"].as_str().unwrap();
        assert!(
            file_url.starts_with(&base) && file_url.ends_with("ref-01.png"),
            "{file_url}"
        );
        assert!(upload_url.starts_with(&base), "{upload_url}");

        let again = json_of(
            c.post(format!(
                "{base}/storage/upload/initiate?storage_type=fal-cdn-v3"
            ))
            .header("authorization", format!("Key {}", test_keys().fal))
            .json(&json!({"content_type": "image/png", "file_name": "ref-01.png"}))
            .send()
            .await
            .unwrap(),
        )
        .await;
        assert_ne!(
            again["upload_url"], body["upload_url"],
            "each upload has its own target"
        );
        assert_ne!(again["file_url"], body["file_url"]);

        let put = c
            .put(upload_url)
            .header("content-type", "image/png")
            .body(vec![1_u8, 2, 3])
            .send()
            .await
            .unwrap();
        assert_eq!(put.status().as_u16(), 200);

        let with_credentials = c
            .put(upload_url)
            .header("authorization", format!("Key {}", test_keys().fal))
            .body(vec![1_u8])
            .send()
            .await
            .unwrap();
        assert_eq!(
            with_credentials.status().as_u16(),
            403,
            "the key must not reach the CDN"
        );

        assert_eq!(
            mocks
                .received_count(MockProvider::Fal, "PUT", "^/storage/upload-target/")
                .await,
            2
        );
        assert_eq!(
            mocks
                .received_count(MockProvider::Fal, "POST", "^/storage/upload/initiate$")
                .await,
            2
        );
    }

    #[tokio::test]
    async fn the_upload_initiation_needs_the_fal_key_scheme() {
        let mocks = MockProviders::start().await;
        mocks.mount_fal_upload_ok().await;
        let base = mocks.base_url(MockProvider::Fal);
        let response = client()
            .post(format!(
                "{base}/storage/upload/initiate?storage_type=fal-cdn-v3"
            ))
            .header("authorization", "Bearer nope")
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 404);
    }

    #[tokio::test]
    async fn a_queued_job_goes_in_queue_then_completed_then_serves_its_result() {
        let mocks = MockProviders::start().await;
        let endpoint = "fal-ai/kling-video/lipsync/audio-to-video";
        let result = json!({"video": {"url": mocks.media_url("/files/out.mp4"), "content_type": "video/mp4"}});
        mocks
            .mount_fal_queue_success(endpoint, result.clone())
            .await;
        let base = mocks.base_url(MockProvider::Fal);
        let c = client();
        let auth = format!("Key {}", test_keys().fal);

        let submit = c
            .post(format!("{base}/{endpoint}"))
            .header("authorization", &auth)
            .json(&json!({"prompt": "x"}))
            .send()
            .await
            .unwrap();
        assert_eq!(submit.status().as_u16(), 200);
        let handle = json_of(submit).await;
        let id = handle["request_id"].as_str().unwrap().to_owned();
        let status_url = handle["status_url"].as_str().unwrap().to_owned();
        let response_url = handle["response_url"].as_str().unwrap().to_owned();
        let cancel_url = handle["cancel_url"].as_str().unwrap().to_owned();
        for url in [&status_url, &response_url, &cancel_url] {
            assert!(url.starts_with(&base), "{url}");
        }
        // Like the real queue, the URLs of a three-segment endpoint drop its last segment, so an
        // adapter that rebuilds them instead of reusing them fails here.
        assert_eq!(
            status_url,
            format!("{base}/fal-ai/kling-video/requests/{id}/status")
        );

        let first = c
            .get(format!("{status_url}?logs=0"))
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(first.status().as_u16(), 202);
        assert_eq!(json_of(first).await["status"], "IN_QUEUE");

        let second = c
            .get(&status_url)
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(second.status().as_u16(), 200);
        let completed = json_of(second).await;
        assert_eq!(completed["status"], "COMPLETED");
        assert!(completed.get("error").is_none());

        let body = c
            .get(&response_url)
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(body.status().as_u16(), 200);
        assert_eq!(json_of(body).await, result);

        let cancel = c
            .put(&cancel_url)
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert!(cancel.status().is_success(), "{}", cancel.status());
    }

    #[tokio::test]
    async fn every_submission_gets_its_own_id_and_its_own_status_flow() {
        let mocks = MockProviders::start().await;
        mocks
            .mount_fal_queue_success("fal-ai/nano-banana-pro/edit", json!({"images": []}))
            .await;
        mocks
            .mount_fal_queue_success("fal-ai/other-model", json!({"audio": {}}))
            .await;
        let base = mocks.base_url(MockProvider::Fal);
        let c = client();
        let auth = format!("Key {}", test_keys().fal);

        let mut handles = Vec::new();
        for endpoint in [
            "fal-ai/nano-banana-pro/edit",
            "fal-ai/other-model",
            "fal-ai/other-model",
        ] {
            let handle = json_of(
                c.post(format!("{base}/{endpoint}"))
                    .header("authorization", &auth)
                    .json(&json!({}))
                    .send()
                    .await
                    .unwrap(),
            )
            .await;
            handles.push(handle);
        }
        let ids: std::collections::BTreeSet<&str> = handles
            .iter()
            .map(|h| h["request_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids.len(), 3);

        // Polling one job does not advance the others.
        let url = |i: usize| handles[i]["status_url"].as_str().unwrap().to_owned();
        for i in 0..3 {
            let first = c
                .get(url(i))
                .header("authorization", &auth)
                .send()
                .await
                .unwrap();
            assert_eq!(first.status().as_u16(), 202, "job {i}");
        }
        let done = c
            .get(url(1))
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(done.status().as_u16(), 200);
        // The result of each endpoint is its own.
        let result_of = |i: usize| handles[i]["response_url"].as_str().unwrap().to_owned();
        assert_eq!(
            json_of(
                c.get(result_of(0))
                    .header("authorization", &auth)
                    .send()
                    .await
                    .unwrap()
            )
            .await,
            json!({"images": []})
        );
        assert_eq!(
            json_of(
                c.get(result_of(2))
                    .header("authorization", &auth)
                    .send()
                    .await
                    .unwrap()
            )
            .await,
            json!({"audio": {}})
        );

        let unknown = c
            .get(format!(
                "{base}/fal-ai/other-model/requests/not-a-request/status"
            ))
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(unknown.status().as_u16(), 404);
    }

    #[tokio::test]
    async fn a_submission_without_the_fal_key_scheme_is_not_served() {
        let mocks = MockProviders::start().await;
        mocks.mount_fal_queue_success("fal-ai/x", json!({})).await;
        let response = client()
            .post(format!("{}/fal-ai/x", mocks.base_url(MockProvider::Fal)))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 404);
    }

    #[tokio::test]
    async fn a_media_file_is_downloadable_without_credentials_only() {
        let mocks = MockProviders::start().await;
        mocks
            .mount_media_file("/files/clip.mp4", b"mp4-bytes".to_vec())
            .await;
        mocks
            .mount_media_file("/files/voice.mp3", b"mp3".to_vec())
            .await;
        let url = mocks.media_url("/files/clip.mp4");
        assert!(url.starts_with(&mocks.base_url(MockProvider::Fal)));
        let c = client();

        let ok = c.get(&url).send().await.unwrap();
        assert_eq!(ok.status().as_u16(), 200);
        assert_eq!(ok.headers()["content-type"], "video/mp4");
        assert_eq!(ok.bytes().await.unwrap().as_ref(), b"mp4-bytes");
        let audio = c
            .get(mocks.media_url("/files/voice.mp3"))
            .send()
            .await
            .unwrap();
        assert_eq!(audio.headers()["content-type"], "audio/mpeg");

        let leaking = c
            .get(&url)
            .header("authorization", format!("Key {}", test_keys().fal))
            .send()
            .await
            .unwrap();
        assert_eq!(
            leaking.status().as_u16(),
            403,
            "a key must never be sent to a media URL"
        );

        let missing = c
            .get(mocks.media_url("/files/none.mp4"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status().as_u16(), 404);
    }

    // --- counting ------------------------------------------------------------------------------

    #[tokio::test]
    async fn received_count_filters_on_method_and_path_regex() {
        let mocks = MockProviders::start().await;
        mocks.mount_media_file("/files/a.mp4", b"a".to_vec()).await;
        mocks.mount_media_file("/files/b.mp4", b"b".to_vec()).await;
        let c = client();
        for path in [
            "/files/a.mp4",
            "/files/a.mp4",
            "/files/b.mp4",
            "/files/missing.png",
        ] {
            let _ = c.get(mocks.media_url(path)).send().await.unwrap();
        }
        let _ = c
            .post(mocks.media_url("/files/a.mp4"))
            .send()
            .await
            .unwrap();

        let count = |method: &'static str, re: &'static str| {
            let mocks = &mocks;
            async move { mocks.received_count(MockProvider::Fal, method, re).await }
        };
        assert_eq!(count("GET", r"^/files/.*\.mp4$").await, 3);
        assert_eq!(count("GET", r"^/files/a\.mp4$").await, 2);
        assert_eq!(count("POST", r"^/files/a\.mp4$").await, 1);
        assert_eq!(
            count("GET", "mp4").await,
            3,
            "unanchored patterns match anywhere"
        );
        assert_eq!(count("DELETE", ".*").await, 0);
        // Other servers are not mixed in.
        assert_eq!(
            mocks
                .received_count(MockProvider::ElevenLabs, "GET", ".*")
                .await,
            0
        );
        // The free function works on any wiremock server.
        assert_eq!(
            received_count(mocks.server(MockProvider::Fal), "GET", r"\.png$").await,
            1
        );
    }

    #[tokio::test]
    async fn requests_can_be_made_through_the_provider_http_client_too() {
        // The same client the engine uses reaches the mock (no proxy surprises on localhost).
        let mocks = MockProviders::start().await;
        mocks.mount_media_file("/files/x.png", vec![0x89]).await;
        let http = HttpClient::new().unwrap();
        let response = http
            .get(&mocks.media_url("/files/x.png"), Duration::from_secs(5))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
    }
}
