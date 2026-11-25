//! Shared helpers of the fal adapter integration tests (`fal_queue`, `fal_image`, `fal_video`,
//! `fal_audio`): a wiremock server standing for the queue, platform and storage hosts, the
//! fixtures of `tests/fixtures/fal/`, models of the embedded catalog, an in-memory upload cache.
//!
//! Every test file uses a different subset, hence the `dead_code` allowance.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{Catalog, ModelSpec};
use tc_domain::{ModelRef, ProviderId, Timestamp, now};
use tc_providers::fal::{DEFAULT_VERIFY_ENDPOINT_ID, FalAdapter, FalConfig};
use tc_providers::{
    CallCtx, GenOutput, GenRequest, HttpClient, LocalFile, PollOutcome, ProviderAdapter,
    ProviderError, RemoteHandle, Submission, UploadCache,
};
use wiremock::matchers::{header, method, path, path_regex, query_param};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

/// fal keys have the form `<id>:<secret>`.
pub const KEY: &str = "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9:5f6e7d8c9b0a1f2e3d4c5b6a79880011";
/// The secret half of [`KEY`]: must never appear in an error message.
pub const KEY_SECRET: &str = "5f6e7d8c9b0a1f2e3d4c5b6a79880011";
/// The request id of every fixture (`submit_ok.json`, `status_*.json`).
pub const REQUEST_ID: &str = "764cabcf-b745-4b3e-ae38-1200304cf45b";

/// Endpoints of the embedded catalog used by the tests.
pub const IMAGE_ENDPOINT: &str = "fal-ai/nano-banana-pro/edit";
pub const KLING_ENDPOINT: &str = "kling/v4/image-to-video";
pub const SEEDANCE_ENDPOINT: &str = "bytedance/seedance-2.5/image-to-video";
pub const WAN_ENDPOINT: &str = "alibaba/wan-3.0/image-to-video";
pub const LIPSYNC_ENDPOINT: &str = "fal-ai/kling-video/lipsync/audio-to-video";
pub const MUSIC_ENDPOINT: &str = "fal-ai/stable-audio-3/medium/text-to-audio";
pub const SFX_ENDPOINT: &str = "fal-ai/stable-audio-3/small/sfx/text-to-audio";

/// Hosts that appear in the fixtures and are replaced by the mock server.
const FIXTURE_HOSTS: [&str; 2] = ["https://queue.fal.run", "https://storage.googleapis.com"];
/// The endpoint prefix of the URLs in the queue fixtures.
const FIXTURE_ENDPOINT: &str = "fal-ai/nano-banana-pro";

pub fn auth_value() -> String {
    format!("Key {KEY}")
}

pub fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/fal/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

pub fn fixture_json(name: &str) -> Value {
    serde_json::from_str(&fixture(name)).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

pub fn json_response(status: u16, body: impl Into<String>) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body.into(), "application/json")
}

/// A model of the embedded catalog.
pub fn model(model_id: &str) -> ModelSpec {
    let (catalog, _warnings) = Catalog::load(Catalog::embedded(), None);
    let reference = ModelRef::new(ProviderId::new("fal").unwrap(), model_id);
    catalog
        .get(&reference)
        .unwrap_or_else(|| panic!("fal/{model_id} is not in the embedded catalog"))
        .clone()
}

/// The first two segments of an endpoint id: what fal keeps in the URLs of a job.
pub fn short_endpoint(endpoint_id: &str) -> String {
    endpoint_id.split('/').take(2).collect::<Vec<_>>().join("/")
}

// ---------------------------------------------------------------------------------------------
// Local files
// ---------------------------------------------------------------------------------------------

/// Writes `bytes` to `dir/name` and describes the file the way the engine does.
pub fn file(dir: &Path, name: &str, bytes: &[u8]) -> LocalFile {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    LocalFile::from_path(path).unwrap()
}

/// A PNG-looking file whose content depends on `seed` (so different seeds hash differently).
pub fn png(dir: &Path, name: &str, seed: u8) -> LocalFile {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&[seed; 64]);
    file(dir, name, &bytes)
}

pub fn mp4(dir: &Path, name: &str, seed: u8) -> LocalFile {
    let mut bytes = b"\0\0\0\x20ftypisom\0\0\0\0".to_vec();
    bytes.extend_from_slice(&[seed; 64]);
    file(dir, name, &bytes)
}

pub fn mp3(dir: &Path, name: &str, seed: u8) -> LocalFile {
    let mut bytes = b"ID3\x04\0\0\0\0\0\0".to_vec();
    bytes.extend_from_slice(&[seed; 64]);
    file(dir, name, &bytes)
}

// ---------------------------------------------------------------------------------------------
// Upload cache
// ---------------------------------------------------------------------------------------------

/// In-memory [`UploadCache`] that honours expiry (the fake of `tc-providers` needs a feature
/// that integration tests do not enable).
#[derive(Default)]
pub struct TestCache {
    entries: Mutex<HashMap<String, (String, Timestamp)>>,
    puts: AtomicUsize,
}

impl TestCache {
    pub fn preload(&self, blake3: &str, url: &str, expires_at: Timestamp) {
        self.entries
            .lock()
            .unwrap()
            .insert(blake3.to_owned(), (url.to_owned(), expires_at));
    }

    pub fn entry(&self, blake3: &str) -> Option<(String, Timestamp)> {
        self.entries.lock().unwrap().get(blake3).cloned()
    }

    pub fn puts(&self) -> usize {
        self.puts.load(Ordering::SeqCst)
    }
}

impl UploadCache for TestCache {
    fn get(&self, blake3: &str) -> Option<String> {
        self.entries
            .lock()
            .unwrap()
            .get(blake3)
            .filter(|(_, expires_at)| *expires_at > now())
            .map(|(url, _)| url.clone())
    }

    fn put(&self, blake3: &str, url: &str, expires_at: Timestamp) {
        self.puts.fetch_add(1, Ordering::SeqCst);
        self.preload(blake3, url, expires_at);
    }
}

// ---------------------------------------------------------------------------------------------
// Matchers
// ---------------------------------------------------------------------------------------------

/// Matches a request that carries no `Authorization` header (the upload target must never get
/// the key).
pub struct NoAuthorization;

impl Match for NoAuthorization {
    fn matches(&self, request: &Request) -> bool {
        !request.headers.contains_key("authorization")
    }
}

// ---------------------------------------------------------------------------------------------
// The mock fal
// ---------------------------------------------------------------------------------------------

/// One mock server standing for the queue, platform and storage hosts, and the adapter pointed
/// at it.
pub struct Fal {
    pub server: MockServer,
    pub http: HttpClient,
    pub key: SecretString,
    pub cache: TestCache,
    pub adapter: FalAdapter,
}

impl Fal {
    pub async fn start() -> Self {
        let server = MockServer::start().await;
        let adapter = FalAdapter::new(
            FalConfig::with_base_url(server.uri()),
            DEFAULT_VERIFY_ENDPOINT_ID,
        );
        Self {
            server,
            http: HttpClient::new().unwrap(),
            key: SecretString::from(KEY),
            cache: TestCache::default(),
            adapter,
        }
    }

    pub fn ctx(&self) -> CallCtx<'_> {
        CallCtx {
            key: &self.key,
            http: &self.http,
            uploads: &self.cache,
        }
    }

    pub fn base(&self) -> String {
        self.server.uri()
    }

    pub async fn submit(
        &self,
        model: &ModelSpec,
        req: &GenRequest,
    ) -> Result<Submission, ProviderError> {
        self.adapter.submit(&self.ctx(), model, req).await
    }

    pub async fn poll(
        &self,
        model: &ModelSpec,
        handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        self.adapter.poll(&self.ctx(), model, handle).await
    }

    pub async fn cancel(&self, handle: &RemoteHandle) -> Result<(), ProviderError> {
        self.adapter.cancel(&self.ctx(), handle).await
    }

    /// Replaces the real hosts of a fixture by the mock server.
    pub fn localize(&self, raw: &str) -> String {
        let base = self.base();
        FIXTURE_HOSTS
            .iter()
            .fold(raw.to_owned(), |text, host| text.replace(host, &base))
    }

    /// A queue fixture pointed at the mock server and at the URLs fal would give `endpoint_id`.
    pub fn queue_fixture(&self, name: &str, endpoint_id: &str) -> String {
        self.localize(&fixture(name).replace(FIXTURE_ENDPOINT, &short_endpoint(endpoint_id)))
    }

    /// The handle `submit_ok.json` gives for `endpoint_id`, as served by [`Fal::mount_job`].
    pub fn handle(&self, endpoint_id: &str) -> RemoteHandle {
        let requests = format!(
            "{}/{}/requests/{REQUEST_ID}",
            self.base(),
            short_endpoint(endpoint_id)
        );
        RemoteHandle {
            request_id: REQUEST_ID.to_owned(),
            status_url: format!("{requests}/status"),
            response_url: requests.clone(),
            cancel_url: Some(format!("{requests}/cancel")),
        }
    }

    /// The submission endpoint: `POST /{endpoint_id}` answers `submit_ok.json`.
    pub async fn mount_submit(&self, endpoint_id: &str) {
        Mock::given(method("POST"))
            .and(path(format!("/{endpoint_id}")))
            .and(header("authorization", auth_value().as_str()))
            .respond_with(json_response(
                200,
                self.queue_fixture("submit_ok.json", endpoint_id),
            ))
            .mount(&self.server)
            .await;
    }

    /// A job that goes `IN_QUEUE` (202, position 1), `IN_PROGRESS` (202), `COMPLETED` (200) and
    /// serves `result` (a JSON text), after a submission accepted at `endpoint_id`. Status
    /// requests must carry `logs=0` and the key; so must the result request.
    pub async fn mount_job(&self, endpoint_id: &str, result: &str) {
        self.mount_submit(endpoint_id).await;
        let requests = format!("/{}/requests/{REQUEST_ID}", short_endpoint(endpoint_id));
        let status =
            |status: u16, name: &str| json_response(status, self.queue_fixture(name, endpoint_id));
        for (code, name, times) in [
            (202, "status_in_queue.json", Some(1)),
            (202, "status_in_progress.json", Some(1)),
            (200, "status_completed.json", None),
        ] {
            let mock = Mock::given(method("GET"))
                .and(path(format!("{requests}/status")))
                .and(query_param("logs", "0"))
                .and(header("authorization", auth_value().as_str()))
                .respond_with(status(code, name));
            match times {
                Some(n) => mock.up_to_n_times(n).mount(&self.server).await,
                None => mock.mount(&self.server).await,
            }
        }
        self.mount_result(&requests, 200, result.to_owned()).await;
        Mock::given(method("PUT"))
            .and(path(format!("{requests}/cancel")))
            .and(header("authorization", auth_value().as_str()))
            .respond_with(json_response(202, fixture("cancel_ok.json")))
            .mount(&self.server)
            .await;
    }

    /// `GET {request_path}` (the response URL) answers `status` and `body`.
    pub async fn mount_result(&self, request_path: &str, status: u16, body: String) {
        Mock::given(method("GET"))
            .and(path(request_path))
            .and(header("authorization", auth_value().as_str()))
            .respond_with(json_response(status, body))
            .mount(&self.server)
            .await;
    }

    /// The two-step upload (`POST /storage/upload/initiate`, then `PUT` of the bytes with no
    /// `Authorization`). The nth upload gets `file_url` `.../files/b/000n/<file_name>` and
    /// `upload_url` `{base}/storage/upload-target/000n`.
    pub async fn mount_upload(&self) {
        self.mount_upload_with_put(ResponseTemplate::new(200)).await;
    }

    /// Like [`Fal::mount_upload`], with `put_response` as the answer of the storage target.
    pub async fn mount_upload_with_put(&self, put_response: ResponseTemplate) {
        let base = self.base();
        let template = fixture_json("upload_initiate_ok.json");
        let uploads = AtomicUsize::new(0);
        let initiate = move |request: &Request| {
            let number = uploads.fetch_add(1, Ordering::SeqCst) + 1;
            let file_name = request
                .body_json::<Value>()
                .ok()
                .and_then(|body| body["file_name"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let mut body = template.clone();
            body["file_url"] = json!(format!(
                "https://v3b.fal.media/files/b/{number:04}/{file_name}"
            ));
            body["upload_url"] = json!(format!("{base}/storage/upload-target/{number:04}"));
            ResponseTemplate::new(200).set_body_json(body)
        };
        Mock::given(method("POST"))
            .and(path("/storage/upload/initiate"))
            .and(query_param("storage_type", "fal-cdn-v3"))
            .and(header("authorization", auth_value().as_str()))
            .respond_with(initiate)
            .mount(&self.server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(r"^/storage/upload-target/\d{4}$"))
            .and(NoAuthorization)
            .respond_with(put_response)
            .mount(&self.server)
            .await;
    }

    /// The requests received so far with this method and exactly this path.
    pub async fn requests(&self, http_method: &str, request_path: &str) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .expect("request recording is enabled")
            .into_iter()
            .filter(|request| {
                request.method.as_str() == http_method && request.url.path() == request_path
            })
            .collect()
    }

    /// The requests received so far with this method and a path starting with `prefix`.
    pub async fn requests_under(&self, http_method: &str, prefix: &str) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .expect("request recording is enabled")
            .into_iter()
            .filter(|request| {
                request.method.as_str() == http_method && request.url.path().starts_with(prefix)
            })
            .collect()
    }

    pub async fn count(&self, http_method: &str, request_path: &str) -> usize {
        self.requests(http_method, request_path).await.len()
    }

    /// The JSON bodies sent to `POST /{endpoint_id}`, in order.
    pub async fn submitted_bodies(&self, endpoint_id: &str) -> Vec<Value> {
        self.requests("POST", &format!("/{endpoint_id}"))
            .await
            .iter()
            .map(|request| request.body_json().expect("a JSON submission body"))
            .collect()
    }

    /// The only JSON body sent to `POST /{endpoint_id}`.
    pub async fn submitted_body(&self, endpoint_id: &str) -> Value {
        let mut bodies = self.submitted_bodies(endpoint_id).await;
        assert_eq!(bodies.len(), 1, "one submission expected: {bodies:?}");
        bodies.remove(0)
    }

    /// Polls until the job is no longer pending (at most 10 times); returns the final outcome
    /// and the number of polls it took.
    pub async fn poll_to_the_end(
        &self,
        model: &ModelSpec,
        handle: &RemoteHandle,
    ) -> (PollOutcome, usize) {
        for polls in 1..=10 {
            let outcome = self.poll(model, handle).await.expect("polling works");
            if !matches!(outcome, PollOutcome::Pending { .. }) {
                return (outcome, polls);
            }
        }
        panic!("the job is still pending after 10 polls");
    }
}

pub fn queued(submission: Submission) -> RemoteHandle {
    match submission {
        Submission::Queued(handle) => handle,
        other => panic!("expected a queued job, got {other:?}"),
    }
}

pub fn completed(outcome: PollOutcome) -> GenOutput {
    match outcome {
        PollOutcome::Completed(output) => output,
        other => panic!("expected a completed job, got {other:?}"),
    }
}

pub fn failed(outcome: PollOutcome) -> ProviderError {
    match outcome {
        PollOutcome::Failed(error) => error,
        other => panic!("expected a failed job, got {other:?}"),
    }
}

/// The `Content-Type` of a received request.
pub fn content_type(request: &Request) -> String {
    request
        .headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}
