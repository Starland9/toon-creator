//! T023: the upload cache handed to the adapters (`CallCtx.uploads`) is backed by the `uploads`
//! table: a file uploaded once is not uploaded again, per provider, until its URL expires.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use common::jobs::JobEnv;
use secrecy::SecretString;
use tc_catalog::ModelSpec;
use tc_domain::{Capability, ProviderId, now};
use tc_engine::jobs::DbUploadCache;
use tc_providers::{
    AccountStatus, CallCtx, GenOutput, GenRequest, HttpClient, ImageRequest, LocalFile,
    MediaPayload, PollOutcome, ProviderAdapter, ProviderError, ProviderErrorKind, RemoteHandle,
    Submission, UploadCache, upload_expires_at,
};
use tc_store::db::{JobState, UploadEntry};

fn provider(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
}

#[tokio::test]
async fn the_cache_returns_the_url_of_this_provider_until_it_expires() {
    let env = JobEnv::new().await;
    let db = env.engine.db().clone();
    let fal = DbUploadCache::new(db.clone(), provider("fal"));
    let hash = "ab".repeat(32);

    assert_eq!(fal.get(&hash), None);
    fal.put(
        &hash,
        "https://cdn.example/ref.png",
        upload_expires_at(now()),
    );
    assert_eq!(
        fal.get(&hash).as_deref(),
        Some("https://cdn.example/ref.png")
    );

    // The table is keyed by content: another provider must not be given fal's URL.
    let other = DbUploadCache::new(db.clone(), provider("elevenlabs"));
    assert_eq!(other.get(&hash), None);

    // An expired upload is a miss.
    let stale = "cd".repeat(32);
    db.upload_put(&UploadEntry {
        blake3: stale.clone(),
        provider: provider("fal"),
        url: "https://cdn.example/old.png".into(),
        expires_at: "2020-01-01T00:00:00Z".parse().unwrap(),
    })
    .unwrap();
    assert_eq!(fal.get(&stale), None);
}

/// A provider that "uploads" the reference images through the cache it is given.
struct UploadingAdapter {
    uploads_made: AtomicUsize,
    cache_hits: AtomicUsize,
    urls: Mutex<Vec<String>>,
}

#[async_trait]
impl ProviderAdapter for UploadingAdapter {
    fn id(&self) -> ProviderId {
        provider("fal")
    }

    fn capabilities(&self) -> &'static [Capability] {
        &[Capability::Image]
    }

    async fn verify_key(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
    ) -> Result<AccountStatus, ProviderError> {
        Ok(AccountStatus::default())
    }

    async fn submit(
        &self,
        ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        req: &GenRequest,
    ) -> Result<Submission, ProviderError> {
        let GenRequest::Image(image) = req else {
            return Err(ProviderError::new(
                ProviderErrorKind::InvalidRequest,
                "image only",
            ));
        };
        for reference in &image.references {
            let url = if let Some(url) = ctx.uploads.get(&reference.blake3) {
                self.cache_hits.fetch_add(1, Ordering::SeqCst);
                url
            } else {
                self.uploads_made.fetch_add(1, Ordering::SeqCst);
                let url = format!("https://cdn.example/{}.png", reference.blake3);
                ctx.uploads
                    .put(&reference.blake3, &url, upload_expires_at(now()));
                url
            };
            self.urls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(url);
        }
        Ok(Submission::Completed(GenOutput {
            media: vec![MediaPayload::Bytes {
                bytes: common::jobs::fake_png(),
                mime: "image/png".into(),
            }],
            ..GenOutput::default()
        }))
    }

    async fn poll(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        _handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "synchronous",
        ))
    }

    async fn cancel(
        &self,
        _ctx: &CallCtx<'_>,
        _handle: &RemoteHandle,
    ) -> Result<(), ProviderError> {
        Ok(())
    }
}

#[tokio::test]
async fn a_reference_image_is_uploaded_once_across_jobs() {
    let adapter = Arc::new(UploadingAdapter {
        uploads_made: AtomicUsize::new(0),
        cache_hits: AtomicUsize::new(0),
        urls: Mutex::new(Vec::new()),
    });
    let env = JobEnv::with_fal(adapter.clone()).await;
    let reference = LocalFile {
        path: "/somewhere/ref.png".into(),
        blake3: "ef".repeat(32),
        mime: "image/png".into(),
    };
    let mut ids = Vec::new();
    for prompt in ["first", "second"] {
        let mut spec = env.keyframe_spec(0, prompt);
        spec.request = GenRequest::Image(ImageRequest {
            prompt: prompt.to_owned(),
            references: vec![reference.clone()],
            aspect_ratio: "9:16".into(),
            seed: None,
        });
        ids.push(env.engine.enqueue(spec).await.unwrap().job_id.unwrap());
    }

    env.engine.start_jobs().await.unwrap();
    for id in ids {
        env.wait_state(id, JobState::Succeeded).await;
    }

    assert_eq!(adapter.uploads_made.load(Ordering::SeqCst), 1);
    assert_eq!(adapter.cache_hits.load(Ordering::SeqCst), 1);
    let urls = adapter.urls.lock().unwrap().clone();
    assert_eq!(urls[0], urls[1]);
}
