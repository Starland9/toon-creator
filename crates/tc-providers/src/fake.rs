//! Test doubles for the engine and the testkit (cargo feature `testing`, always built for this
//! crate's own tests). Nothing here talks to the network and nothing paid can happen
//! (constitution IV).
//!
//! [`FakeAdapter`] plays a provider from a script: every `submit` / `poll` / `cancel` /
//! `verify_key` / `list_voices` call pops the next scripted response, and atomic counters record
//! how many calls were made, so a test can assert that a restarted engine did **not** submit
//! again. [`FakeUploadCache`] is an in-memory [`UploadCache`].

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use secrecy::SecretString;
use tc_catalog::ModelSpec;
use tc_domain::{Capability, ProviderId, Timestamp, now};

use crate::adapter::{AccountStatus, CallCtx, ProviderAdapter, UploadCache, VoiceLibrary};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::HttpClient;
use crate::types::{
    GenOutput, GenRequest, MediaPayload, PollOutcome, RemoteHandle, Submission, VoicePage,
    VoiceQuery,
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A [`GenOutput`] whose only content is one media URL.
#[must_use]
pub fn url_output(url: &str) -> GenOutput {
    GenOutput {
        media: vec![MediaPayload::Url(url.to_owned())],
        ..GenOutput::default()
    }
}

/// A [`RemoteHandle`] with plausible URLs derived from `request_id` (no cancel URL).
#[must_use]
pub fn fake_handle(request_id: &str) -> RemoteHandle {
    RemoteHandle {
        request_id: request_id.to_owned(),
        status_url: format!("https://queue.fake.invalid/requests/{request_id}/status"),
        response_url: format!("https://queue.fake.invalid/requests/{request_id}"),
        cancel_url: None,
    }
}

/// A scripted provider. Responses are consumed in the order they were pushed; an unscripted
/// `submit` or `poll` fails with `Unknown` (so a test notices unexpected calls), an unscripted
/// `verify_key`, `cancel` or `list_voices` succeeds with an empty answer.
pub struct FakeAdapter {
    id: ProviderId,
    capabilities: &'static [Capability],
    verify_script: Mutex<VecDeque<Result<AccountStatus, ProviderError>>>,
    submit_script: Mutex<VecDeque<Result<Submission, ProviderError>>>,
    poll_script: Mutex<VecDeque<Result<PollOutcome, ProviderError>>>,
    cancel_script: Mutex<VecDeque<Result<(), ProviderError>>>,
    voices_script: Mutex<VecDeque<Result<VoicePage, ProviderError>>>,
    verify_calls: AtomicUsize,
    submit_calls: AtomicUsize,
    poll_calls: AtomicUsize,
    cancel_calls: AtomicUsize,
    voices_calls: AtomicUsize,
    submitted: Mutex<Vec<(String, GenRequest)>>,
    polled: Mutex<Vec<RemoteHandle>>,
    cancelled: Mutex<Vec<RemoteHandle>>,
}

impl FakeAdapter {
    /// A fake provider `id` serving `capabilities`, with an empty script.
    #[must_use]
    pub fn new(id: ProviderId, capabilities: &'static [Capability]) -> Self {
        Self {
            id,
            capabilities,
            verify_script: Mutex::default(),
            submit_script: Mutex::default(),
            poll_script: Mutex::default(),
            cancel_script: Mutex::default(),
            voices_script: Mutex::default(),
            verify_calls: AtomicUsize::new(0),
            submit_calls: AtomicUsize::new(0),
            poll_calls: AtomicUsize::new(0),
            cancel_calls: AtomicUsize::new(0),
            voices_calls: AtomicUsize::new(0),
            submitted: Mutex::default(),
            polled: Mutex::default(),
            cancelled: Mutex::default(),
        }
    }

    /// Scripts the next `verify_key` answer.
    pub fn push_verify(&self, response: Result<AccountStatus, ProviderError>) -> &Self {
        lock(&self.verify_script).push_back(response);
        self
    }

    /// Scripts the next `submit` answer.
    pub fn push_submit(&self, response: Result<Submission, ProviderError>) -> &Self {
        lock(&self.submit_script).push_back(response);
        self
    }

    /// Scripts the next `poll` answer.
    pub fn push_poll(&self, response: Result<PollOutcome, ProviderError>) -> &Self {
        lock(&self.poll_script).push_back(response);
        self
    }

    /// Scripts the next `cancel` answer.
    pub fn push_cancel(&self, response: Result<(), ProviderError>) -> &Self {
        lock(&self.cancel_script).push_back(response);
        self
    }

    /// Scripts the next `list_voices` answer.
    pub fn push_voices(&self, response: Result<VoicePage, ProviderError>) -> &Self {
        lock(&self.voices_script).push_back(response);
        self
    }

    /// Number of `verify_key` calls so far.
    #[must_use]
    pub fn verify_calls(&self) -> usize {
        self.verify_calls.load(Ordering::SeqCst)
    }

    /// Number of `submit` calls so far.
    #[must_use]
    pub fn submit_calls(&self) -> usize {
        self.submit_calls.load(Ordering::SeqCst)
    }

    /// Number of `poll` calls so far.
    #[must_use]
    pub fn poll_calls(&self) -> usize {
        self.poll_calls.load(Ordering::SeqCst)
    }

    /// Number of `cancel` calls so far.
    #[must_use]
    pub fn cancel_calls(&self) -> usize {
        self.cancel_calls.load(Ordering::SeqCst)
    }

    /// Number of `list_voices` calls so far.
    #[must_use]
    pub fn list_voices_calls(&self) -> usize {
        self.voices_calls.load(Ordering::SeqCst)
    }

    /// The submitted requests so far, with the `ModelSpec::key()` of the model they ran on.
    #[must_use]
    pub fn submitted(&self) -> Vec<(String, GenRequest)> {
        lock(&self.submitted).clone()
    }

    /// The handles passed to `poll` so far.
    #[must_use]
    pub fn polled_handles(&self) -> Vec<RemoteHandle> {
        lock(&self.polled).clone()
    }

    /// The handles passed to `cancel` so far.
    #[must_use]
    pub fn cancelled_handles(&self) -> Vec<RemoteHandle> {
        lock(&self.cancelled).clone()
    }

    fn unscripted(&self, call: &str) -> ProviderError {
        ProviderError::new(
            ProviderErrorKind::Unknown,
            format!("FakeAdapter {}: no scripted response for {call}", self.id),
        )
    }
}

#[async_trait]
impl ProviderAdapter for FakeAdapter {
    fn id(&self) -> ProviderId {
        self.id.clone()
    }

    fn capabilities(&self) -> &'static [Capability] {
        self.capabilities
    }

    async fn verify_key(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
    ) -> Result<AccountStatus, ProviderError> {
        self.verify_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.verify_script)
            .pop_front()
            .unwrap_or_else(|| Ok(AccountStatus::default()))
    }

    async fn submit(
        &self,
        _ctx: &CallCtx<'_>,
        model: &ModelSpec,
        req: &GenRequest,
    ) -> Result<Submission, ProviderError> {
        self.submit_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.submitted).push((model.key(), req.clone()));
        lock(&self.submit_script)
            .pop_front()
            .unwrap_or_else(|| Err(self.unscripted("submit")))
    }

    async fn poll(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        self.poll_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.polled).push(handle.clone());
        lock(&self.poll_script)
            .pop_front()
            .unwrap_or_else(|| Err(self.unscripted("poll")))
    }

    async fn cancel(&self, _ctx: &CallCtx<'_>, handle: &RemoteHandle) -> Result<(), ProviderError> {
        self.cancel_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.cancelled).push(handle.clone());
        lock(&self.cancel_script).pop_front().unwrap_or(Ok(()))
    }
}

#[async_trait]
impl VoiceLibrary for FakeAdapter {
    async fn list_voices(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
        _query: VoiceQuery,
    ) -> Result<VoicePage, ProviderError> {
        self.voices_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.voices_script)
            .pop_front()
            .unwrap_or_else(|| Ok(VoicePage::default()))
    }
}

/// An in-memory [`UploadCache`] that honours expiry like the SQLite one.
#[derive(Default)]
pub struct FakeUploadCache {
    entries: Mutex<HashMap<String, (String, Timestamp)>>,
    gets: AtomicUsize,
    puts: AtomicUsize,
}

impl FakeUploadCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of stored entries (expired ones included).
    #[must_use]
    pub fn len(&self) -> usize {
        lock(&self.entries).len()
    }

    /// `true` when nothing is stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        lock(&self.entries).is_empty()
    }

    /// Number of `get` calls so far.
    #[must_use]
    pub fn get_calls(&self) -> usize {
        self.gets.load(Ordering::SeqCst)
    }

    /// Number of `put` calls so far.
    #[must_use]
    pub fn put_calls(&self) -> usize {
        self.puts.load(Ordering::SeqCst)
    }
}

impl UploadCache for FakeUploadCache {
    fn get(&self, blake3: &str) -> Option<String> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        lock(&self.entries)
            .get(blake3)
            .filter(|(_, expires_at)| *expires_at > now())
            .map(|(url, _)| url.clone())
    }

    fn put(&self, blake3: &str, url: &str, expires_at: Timestamp) {
        self.puts.fetch_add(1, Ordering::SeqCst);
        lock(&self.entries).insert(blake3.to_owned(), (url.to_owned(), expires_at));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::adapter::upload_expires_at;
    use crate::types::SfxRequest;

    fn spec() -> ModelSpec {
        serde_json::from_value(json!({
            "provider": "fal",
            "modelId": "acme/sfx",
            "capability": "Sfx",
            "displayName": "Acme",
            "pricing": {"kind": "PerRequest", "usdMicros": 1},
        }))
        .unwrap()
    }

    fn request() -> GenRequest {
        GenRequest::Sfx(SfxRequest {
            prompt: "door".into(),
            duration_s: 1.0,
        })
    }

    fn fake() -> FakeAdapter {
        FakeAdapter::new(ProviderId::new("fal").unwrap(), &[Capability::Sfx])
    }

    fn error(kind: ProviderErrorKind) -> ProviderError {
        ProviderError::new(kind, "scripted")
    }

    #[tokio::test]
    async fn plays_the_submit_and_poll_script_in_order_and_counts_calls() {
        let adapter = fake();
        adapter
            .push_submit(Err(error(ProviderErrorKind::Transient)))
            .push_submit(Ok(Submission::Queued(fake_handle("r1"))))
            .push_poll(Ok(PollOutcome::Pending {
                queue_position: Some(2),
            }))
            .push_poll(Ok(PollOutcome::Completed(url_output("https://m/1.wav"))))
            .push_poll(Ok(PollOutcome::Failed(error(
                ProviderErrorKind::ContentRejected,
            ))));

        let key = SecretString::from("test-key-123456");
        let http = HttpClient::new().unwrap();
        let uploads = FakeUploadCache::new();
        let ctx = CallCtx {
            key: &key,
            http: &http,
            uploads: &uploads,
        };
        let spec = spec();

        let first = adapter.submit(&ctx, &spec, &request()).await.unwrap_err();
        assert_eq!(first.kind, ProviderErrorKind::Transient);
        let handle = match adapter.submit(&ctx, &spec, &request()).await.unwrap() {
            Submission::Queued(handle) => handle,
            other => panic!("expected Queued, got {other:?}"),
        };
        assert_eq!(handle, fake_handle("r1"));

        assert_eq!(
            adapter.poll(&ctx, &spec, &handle).await.unwrap(),
            PollOutcome::Pending {
                queue_position: Some(2)
            }
        );
        assert_eq!(
            adapter.poll(&ctx, &spec, &handle).await.unwrap(),
            PollOutcome::Completed(url_output("https://m/1.wav"))
        );
        assert!(matches!(
            adapter.poll(&ctx, &spec, &handle).await.unwrap(),
            PollOutcome::Failed(e) if e.kind == ProviderErrorKind::ContentRejected
        ));

        assert_eq!(adapter.submit_calls(), 2);
        assert_eq!(adapter.poll_calls(), 3);
        assert_eq!(adapter.cancel_calls(), 0);
        assert_eq!(adapter.verify_calls(), 0);
        assert_eq!(
            adapter.polled_handles(),
            [handle.clone(), handle.clone(), handle]
        );
        let submitted = adapter.submitted();
        assert_eq!(submitted.len(), 2);
        assert_eq!(submitted[0].0, "fal/acme/sfx");
        assert_eq!(submitted[0].1, request());
    }

    #[tokio::test]
    async fn synchronous_completion_and_unscripted_calls() {
        let adapter = fake();
        adapter.push_submit(Ok(Submission::Completed(url_output("https://m/2.wav"))));
        let key = SecretString::from("test-key-123456");
        let http = HttpClient::new().unwrap();
        let uploads = FakeUploadCache::new();
        let ctx = CallCtx {
            key: &key,
            http: &http,
            uploads: &uploads,
        };
        let spec = spec();

        let done = adapter.submit(&ctx, &spec, &request()).await.unwrap();
        assert_eq!(done, Submission::Completed(url_output("https://m/2.wav")));

        // Nothing scripted any more: loud failure, still counted.
        let err = adapter.submit(&ctx, &spec, &request()).await.unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Unknown);
        assert!(
            err.message.contains("no scripted response"),
            "{}",
            err.message
        );
        let err = adapter
            .poll(&ctx, &spec, &fake_handle("x"))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Unknown);
        assert_eq!((adapter.submit_calls(), adapter.poll_calls()), (2, 1));
    }

    #[tokio::test]
    async fn verify_cancel_and_voices_default_to_success_and_can_be_scripted() {
        let adapter = fake();
        let key = SecretString::from("test-key-123456");
        let http = HttpClient::new().unwrap();
        let uploads = FakeUploadCache::new();
        let ctx = CallCtx {
            key: &key,
            http: &http,
            uploads: &uploads,
        };

        assert_eq!(
            adapter.verify_key(&key, &http).await.unwrap(),
            AccountStatus::default()
        );
        adapter.push_verify(Err(error(ProviderErrorKind::InvalidKey)));
        assert_eq!(
            adapter.verify_key(&key, &http).await.unwrap_err().kind,
            ProviderErrorKind::InvalidKey
        );
        assert_eq!(adapter.verify_calls(), 2);

        let handle = fake_handle("r9");
        adapter.cancel(&ctx, &handle).await.unwrap();
        adapter.push_cancel(Err(error(ProviderErrorKind::Transient)));
        assert!(adapter.cancel(&ctx, &handle).await.is_err());
        assert_eq!(adapter.cancel_calls(), 2);
        assert_eq!(adapter.cancelled_handles(), [handle.clone(), handle]);

        let page = VoicePage {
            voices: vec![],
            next_cursor: Some("c2".into()),
        };
        adapter.push_voices(Ok(page.clone()));
        let listed = adapter
            .list_voices(&key, &http, VoiceQuery::default())
            .await
            .unwrap();
        assert_eq!(listed, page);
        assert_eq!(
            adapter
                .list_voices(&key, &http, VoiceQuery::default())
                .await
                .unwrap(),
            VoicePage::default()
        );
        assert_eq!(adapter.list_voices_calls(), 2);
    }

    #[test]
    fn reports_its_configured_id_and_capabilities() {
        let adapter = FakeAdapter::new(
            ProviderId::new("elevenlabs").unwrap(),
            &[Capability::Voice, Capability::Music],
        );
        assert_eq!(adapter.id().as_str(), "elevenlabs");
        assert_eq!(
            adapter.capabilities(),
            &[Capability::Voice, Capability::Music]
        );
    }

    #[test]
    fn upload_cache_returns_unexpired_entries_only() {
        let cache = FakeUploadCache::new();
        assert!(cache.is_empty());
        assert_eq!(cache.get("abc"), None);

        let future = upload_expires_at(now());
        let past = now() - chrono::Duration::hours(1);
        cache.put("fresh", "https://cdn/fresh.png", future);
        cache.put("stale", "https://cdn/stale.png", past);

        assert_eq!(cache.get("fresh").as_deref(), Some("https://cdn/fresh.png"));
        assert_eq!(cache.get("stale"), None, "expired entries are misses");
        assert_eq!(cache.len(), 2);
        assert_eq!((cache.get_calls(), cache.put_calls()), (3, 2));

        cache.put("fresh", "https://cdn/fresh2.png", future);
        assert_eq!(
            cache.get("fresh").as_deref(),
            Some("https://cdn/fresh2.png")
        );
    }
}
