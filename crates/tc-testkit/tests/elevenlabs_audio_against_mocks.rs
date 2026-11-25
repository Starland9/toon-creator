//! The real ElevenLabs adapter driven against the testkit's fake ElevenLabs (`MockProviders`):
//! `mount_elevenlabs_sfx_ok` and `mount_elevenlabs_music_ok` must agree with what the adapter
//! sends (path, key header) and reads back (the audio itself, not JSON). No real service is
//! called (constitution IV).

use secrecy::SecretString;
use tc_catalog::{Catalog, ModelSpec};
use tc_domain::{Capability, Timestamp};
use tc_providers::{
    CallCtx, GenRequest, HttpClient, MediaPayload, MusicRequest, ProviderAdapter, SfxRequest,
    Submission, UploadCache,
};
use tc_testkit::audit::test_keys;
use tc_testkit::fixtures::load_fixture_bytes;
use tc_testkit::mock::{MockProvider, MockProviders};

struct NoUploads;

impl UploadCache for NoUploads {
    fn get(&self, _blake3: &str) -> Option<String> {
        None
    }
    fn put(&self, _blake3: &str, _url: &str, _expires_at: Timestamp) {}
}

/// The default ElevenLabs model of `capability` in the embedded catalog.
fn model(capability: Capability) -> ModelSpec {
    let (catalog, _warnings) = Catalog::load_embedded(None);
    catalog
        .for_capability(capability)
        .find(|model| model.provider.as_str() == "elevenlabs")
        .unwrap_or_else(|| panic!("no ElevenLabs {capability} model in the embedded catalog"))
        .clone()
}

async fn submit(mocks: &MockProviders, capability: Capability, request: GenRequest) -> Submission {
    let adapter = mocks.adapters().elevenlabs;
    let http = HttpClient::new().unwrap();
    let key = SecretString::from(test_keys().elevenlabs);
    let ctx = CallCtx {
        key: &key,
        http: &http,
        uploads: &NoUploads,
    };
    adapter
        .submit(&ctx, &model(capability), &request)
        .await
        .unwrap_or_else(|err| panic!("{capability}: {err}"))
}

fn the_audio(submission: Submission) -> (Vec<u8>, String) {
    let Submission::Completed(output) = submission else {
        panic!("a synchronous provider must complete at once");
    };
    assert_eq!(output.media.len(), 1);
    match output.media.into_iter().next().unwrap() {
        MediaPayload::Bytes { bytes, mime } => (bytes, mime),
        other => panic!("expected the audio bytes, got {other:?}"),
    }
}

#[tokio::test]
async fn a_sound_effect_comes_back_from_the_mock_as_the_recorded_audio() {
    let mocks = MockProviders::start().await;
    let audio = load_fixture_bytes("elevenlabs", "sfx_ok.mp3");
    mocks.mount_elevenlabs_sfx_ok(&audio).await;

    let submission = submit(
        &mocks,
        Capability::Sfx,
        GenRequest::Sfx(SfxRequest {
            prompt: "A cartoon boing".to_owned(),
            duration_s: 1.5,
        }),
    )
    .await;

    let (bytes, mime) = the_audio(submission);
    assert_eq!(bytes, audio);
    assert_eq!(mime, "audio/mpeg");
    assert_eq!(
        mocks
            .received_count(MockProvider::ElevenLabs, "POST", "^/v1/sound-generation$")
            .await,
        1
    );
}

#[tokio::test]
async fn music_comes_back_from_the_mock_as_the_recorded_audio() {
    let mocks = MockProviders::start().await;
    let audio = load_fixture_bytes("elevenlabs", "music_ok.mp3");
    mocks.mount_elevenlabs_music_ok(&audio).await;

    let submission = submit(
        &mocks,
        Capability::Music,
        GenRequest::Music(MusicRequest {
            prompt: "Playful pizzicato strings".to_owned(),
            duration_s: 20.0,
            instrumental: true,
        }),
    )
    .await;

    let (bytes, mime) = the_audio(submission);
    assert_eq!(bytes, audio);
    assert_eq!(mime, "audio/mpeg");
    assert_eq!(
        mocks
            .received_count(MockProvider::ElevenLabs, "POST", "^/v1/music$")
            .await,
        1
    );
}

#[tokio::test]
async fn the_two_endpoints_are_not_mixed_up() {
    let mocks = MockProviders::start().await;
    let sfx = load_fixture_bytes("elevenlabs", "sfx_ok.mp3");
    let music = load_fixture_bytes("elevenlabs", "music_ok.mp3");
    mocks.mount_elevenlabs_sfx_ok(&sfx).await;
    mocks.mount_elevenlabs_music_ok(&music).await;
    assert_ne!(sfx, music, "the fixtures are distinct files");

    let (heard_sfx, _) = the_audio(
        submit(
            &mocks,
            Capability::Sfx,
            GenRequest::Sfx(SfxRequest {
                prompt: "A door slam".to_owned(),
                duration_s: 1.0,
            }),
        )
        .await,
    );
    let (heard_music, _) = the_audio(
        submit(
            &mocks,
            Capability::Music,
            GenRequest::Music(MusicRequest {
                prompt: "A jingle".to_owned(),
                duration_s: 5.0,
                instrumental: false,
            }),
        )
        .await,
    );

    assert_eq!(heard_sfx, sfx);
    assert_eq!(heard_music, music);
}
