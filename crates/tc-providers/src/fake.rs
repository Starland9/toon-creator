//! Test doubles for the engine and the testkit (cargo feature `testing`, always built for this
//! crate's own tests). Nothing here talks to the network and nothing paid can happen
//! (constitution IV).
//!
//! [`FakeAdapter`] plays a provider from a script: every `submit` / `poll` / `cancel` /
//! `verify_key` / `list_voices` / `design_previews` / `save_designed` / `clone_voice` call pops
//! the next scripted response, and atomic counters record how many calls were made, so a test can assert that a restarted engine did **not** submit
//! again. [`FakeUploadCache`] is an in-memory [`UploadCache`].

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use secrecy::SecretString;
use tc_catalog::ModelSpec;
use tc_domain::{Capability, ProviderId, Timestamp, now};

use crate::adapter::{
    AccountStatus, CallCtx, ProviderAdapter, UploadCache, VoiceCloner, VoiceDesigner, VoiceLibrary,
};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::HttpClient;
use crate::types::{
    DesignPreview, GenOutput, GenRequest, LocalFile, MediaPayload, PollOutcome, RemoteHandle,
    Submission, VoicePage, VoiceQuery,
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

/// The arguments of one `design_previews` call, as the fake recorded them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeDesignCall {
    /// The voice description.
    pub description: String,
    /// The sample text (`None` when the caller left it to the provider).
    pub sample_text: Option<String>,
}

/// The arguments of one `save_designed` call, as the fake recorded them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeSaveCall {
    /// The preview kept.
    pub generated_voice_id: String,
    /// The name given to the voice.
    pub name: String,
    /// The description stored with the voice.
    pub description: String,
}

/// The arguments of one `clone_voice` call, as the fake recorded them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeCloneCall {
    /// The name given to the voice.
    pub name: String,
    /// The samples (descriptions of the files; the fake never reads them).
    pub samples: Vec<LocalFile>,
    /// The description stored with the voice.
    pub description: Option<String>,
    /// Whether background noise removal was asked for.
    pub remove_background_noise: bool,
}

/// A scripted provider. Responses are consumed in the order they were pushed; an unscripted
/// `submit`, `poll`, `design_previews`, `save_designed` or `clone_voice` fails with `Unknown` (so
/// a test notices unexpected, possibly paid, calls), an unscripted `verify_key`, `cancel` or
/// `list_voices` succeeds with an empty answer.
pub struct FakeAdapter {
    id: ProviderId,
    capabilities: &'static [Capability],
    verify_script: Mutex<VecDeque<Result<AccountStatus, ProviderError>>>,
    submit_script: Mutex<VecDeque<Result<Submission, ProviderError>>>,
    poll_script: Mutex<VecDeque<Result<PollOutcome, ProviderError>>>,
    cancel_script: Mutex<VecDeque<Result<(), ProviderError>>>,
    voices_script: Mutex<VecDeque<Result<VoicePage, ProviderError>>>,
    design_script: Mutex<VecDeque<Result<Vec<DesignPreview>, ProviderError>>>,
    save_script: Mutex<VecDeque<Result<String, ProviderError>>>,
    clone_script: Mutex<VecDeque<Result<String, ProviderError>>>,
    verify_calls: AtomicUsize,
    submit_calls: AtomicUsize,
    poll_calls: AtomicUsize,
    cancel_calls: AtomicUsize,
    voices_calls: AtomicUsize,
    design_calls: AtomicUsize,
    save_calls: AtomicUsize,
    clone_calls: AtomicUsize,
    submitted: Mutex<Vec<(String, GenRequest)>>,
    polled: Mutex<Vec<RemoteHandle>>,
    cancelled: Mutex<Vec<RemoteHandle>>,
    designed: Mutex<Vec<FakeDesignCall>>,
    saved: Mutex<Vec<FakeSaveCall>>,
    cloned: Mutex<Vec<FakeCloneCall>>,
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
            design_script: Mutex::default(),
            save_script: Mutex::default(),
            clone_script: Mutex::default(),
            verify_calls: AtomicUsize::new(0),
            submit_calls: AtomicUsize::new(0),
            poll_calls: AtomicUsize::new(0),
            cancel_calls: AtomicUsize::new(0),
            voices_calls: AtomicUsize::new(0),
            design_calls: AtomicUsize::new(0),
            save_calls: AtomicUsize::new(0),
            clone_calls: AtomicUsize::new(0),
            submitted: Mutex::default(),
            polled: Mutex::default(),
            cancelled: Mutex::default(),
            designed: Mutex::default(),
            saved: Mutex::default(),
            cloned: Mutex::default(),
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

    /// Scripts the next `design_previews` answer.
    pub fn push_design_previews(
        &self,
        response: Result<Vec<DesignPreview>, ProviderError>,
    ) -> &Self {
        lock(&self.design_script).push_back(response);
        self
    }

    /// Scripts the next `save_designed` answer (the voice id).
    pub fn push_save_designed(&self, response: Result<String, ProviderError>) -> &Self {
        lock(&self.save_script).push_back(response);
        self
    }

    /// Scripts the next `clone_voice` answer (the voice id).
    pub fn push_clone(&self, response: Result<String, ProviderError>) -> &Self {
        lock(&self.clone_script).push_back(response);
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

    /// Number of `design_previews` calls so far.
    #[must_use]
    pub fn design_previews_calls(&self) -> usize {
        self.design_calls.load(Ordering::SeqCst)
    }

    /// Number of `save_designed` calls so far.
    #[must_use]
    pub fn save_designed_calls(&self) -> usize {
        self.save_calls.load(Ordering::SeqCst)
    }

    /// Number of `clone_voice` calls so far.
    #[must_use]
    pub fn clone_voice_calls(&self) -> usize {
        self.clone_calls.load(Ordering::SeqCst)
    }

    /// The `design_previews` calls so far, in order.
    #[must_use]
    pub fn design_requests(&self) -> Vec<FakeDesignCall> {
        lock(&self.designed).clone()
    }

    /// The `save_designed` calls so far, in order.
    #[must_use]
    pub fn save_requests(&self) -> Vec<FakeSaveCall> {
        lock(&self.saved).clone()
    }

    /// The `clone_voice` calls so far, in order.
    #[must_use]
    pub fn clone_requests(&self) -> Vec<FakeCloneCall> {
        lock(&self.cloned).clone()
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

#[async_trait]
impl VoiceDesigner for FakeAdapter {
    async fn design_previews(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
        description: &str,
        sample_text: Option<&str>,
    ) -> Result<Vec<DesignPreview>, ProviderError> {
        self.design_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.designed).push(FakeDesignCall {
            description: description.to_owned(),
            sample_text: sample_text.map(str::to_owned),
        });
        lock(&self.design_script)
            .pop_front()
            .unwrap_or_else(|| Err(self.unscripted("design_previews")))
    }

    async fn save_designed(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
        generated_voice_id: &str,
        name: &str,
        description: &str,
    ) -> Result<String, ProviderError> {
        self.save_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.saved).push(FakeSaveCall {
            generated_voice_id: generated_voice_id.to_owned(),
            name: name.to_owned(),
            description: description.to_owned(),
        });
        lock(&self.save_script)
            .pop_front()
            .unwrap_or_else(|| Err(self.unscripted("save_designed")))
    }
}

#[async_trait]
impl VoiceCloner for FakeAdapter {
    async fn clone_voice(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
        name: &str,
        samples: &[LocalFile],
        description: Option<&str>,
        remove_background_noise: bool,
    ) -> Result<String, ProviderError> {
        self.clone_calls.fetch_add(1, Ordering::SeqCst);
        lock(&self.cloned).push(FakeCloneCall {
            name: name.to_owned(),
            samples: samples.to_vec(),
            description: description.map(str::to_owned),
            remove_background_noise,
        });
        lock(&self.clone_script)
            .pop_front()
            .unwrap_or_else(|| Err(self.unscripted("clone_voice")))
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

    fn preview(id: &str) -> DesignPreview {
        DesignPreview {
            generated_voice_id: id.to_owned(),
            audio: vec![1, 2, 3],
            mime: "audio/mpeg".to_owned(),
            duration_s: Some(1.5),
        }
    }

    fn sample(name: &str) -> LocalFile {
        LocalFile {
            path: format!("/tmp/{name}").into(),
            blake3: "0".repeat(64),
            mime: "audio/mpeg".to_owned(),
        }
    }

    #[tokio::test]
    async fn voice_creation_plays_its_script_records_its_calls_and_fails_loudly_when_unscripted() {
        let adapter =
            FakeAdapter::new(ProviderId::new("elevenlabs").unwrap(), &[Capability::Voice]);
        let key = SecretString::from("test-key-123456");
        let http = HttpClient::new().unwrap();
        adapter
            .push_design_previews(Ok(vec![preview("g1"), preview("g2")]))
            .push_design_previews(Err(error(ProviderErrorKind::Ambiguous)))
            .push_save_designed(Ok("voice-1".to_owned()))
            .push_clone(Err(ProviderError::new(
                ProviderErrorKind::InvalidRequest,
                "plan",
            )
            .with_provider_code("plan_insufficient")))
            .push_clone(Ok("voice-2".to_owned()));

        let previews = adapter
            .design_previews(&key, &http, "a fox voice, deep and sly", None)
            .await
            .unwrap();
        assert_eq!(previews, [preview("g1"), preview("g2")]);
        let err = adapter
            .design_previews(&key, &http, "another voice", Some("some text"))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Ambiguous);
        assert_eq!(
            adapter
                .save_designed(&key, &http, "g1", "Fox", "a fox voice, deep and sly")
                .await
                .unwrap(),
            "voice-1"
        );
        let plan = adapter
            .clone_voice(&key, &http, "Dad", &[sample("a.mp3")], Some("warm"), true)
            .await
            .unwrap_err();
        assert_eq!(plan.provider_code.as_deref(), Some("plan_insufficient"));
        assert_eq!(
            adapter
                .clone_voice(
                    &key,
                    &http,
                    "Dad",
                    &[sample("a.mp3"), sample("b.mp3")],
                    None,
                    false
                )
                .await
                .unwrap(),
            "voice-2"
        );

        assert_eq!(adapter.design_previews_calls(), 2);
        assert_eq!(adapter.save_designed_calls(), 1);
        assert_eq!(adapter.clone_voice_calls(), 2);
        assert_eq!(adapter.submit_calls(), 0, "voice creation is not a submit");
        assert_eq!(
            adapter.design_requests(),
            [
                FakeDesignCall {
                    description: "a fox voice, deep and sly".to_owned(),
                    sample_text: None
                },
                FakeDesignCall {
                    description: "another voice".to_owned(),
                    sample_text: Some("some text".to_owned())
                }
            ]
        );
        assert_eq!(
            adapter.save_requests(),
            [FakeSaveCall {
                generated_voice_id: "g1".to_owned(),
                name: "Fox".to_owned(),
                description: "a fox voice, deep and sly".to_owned()
            }]
        );
        let clones = adapter.clone_requests();
        assert_eq!(clones.len(), 2);
        assert_eq!(clones[0].description.as_deref(), Some("warm"));
        assert!(clones[0].remove_background_noise);
        assert_eq!(clones[1].samples, [sample("a.mp3"), sample("b.mp3")]);
        assert_eq!(clones[1].description, None);

        // Nothing scripted any more: a loud failure, still counted and recorded.
        for err in [
            adapter
                .design_previews(&key, &http, "x", None)
                .await
                .map(|_| ())
                .unwrap_err(),
            adapter
                .save_designed(&key, &http, "g", "n", "d")
                .await
                .map(|_| ())
                .unwrap_err(),
            adapter
                .clone_voice(&key, &http, "n", &[], None, false)
                .await
                .map(|_| ())
                .unwrap_err(),
        ] {
            assert_eq!(err.kind, ProviderErrorKind::Unknown);
            assert!(
                err.message.contains("no scripted response"),
                "{}",
                err.message
            );
        }
        assert_eq!(
            (
                adapter.design_previews_calls(),
                adapter.save_designed_calls(),
                adapter.clone_voice_calls()
            ),
            (3, 2, 3)
        );
    }

    #[test]
    fn fake_voice_creation_is_usable_as_trait_objects() {
        let adapter = std::sync::Arc::new(fake());
        let _designer: std::sync::Arc<dyn VoiceDesigner> = adapter.clone();
        let _cloner: std::sync::Arc<dyn VoiceCloner> = adapter;
    }
}
