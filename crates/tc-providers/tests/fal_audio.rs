//! fal.ai `Music` and `Sfx` capabilities (contracts/provider-adapter.md section 5,
//! `outputPath` `audio.url`) against a wiremock server (constitution IV: no real call).
//! Fixtures: `tests/fixtures/fal/`.

mod common;

use common::*;
use serde_json::json;
use tc_providers::{GenRequest, MediaPayload, MusicRequest, ProviderErrorKind, SfxRequest};

const AUDIO_URL: &str = "https://v3.fal.media/files/zebra/Jc2wE8vFg5-out.wav";

fn music(duration_s: f32) -> GenRequest {
    GenRequest::Music(MusicRequest {
        prompt: "Playful pizzicato strings, light and bouncy".to_owned(),
        duration_s,
        instrumental: true,
    })
}

fn sfx(duration_s: f32) -> GenRequest {
    GenRequest::Sfx(SfxRequest {
        prompt: "A cartoon boing".to_owned(),
        duration_s,
    })
}

#[tokio::test]
async fn music_goes_through_the_queue_and_returns_the_audio_url() {
    let fal = Fal::start().await;
    fal.mount_job(MUSIC_ENDPOINT, &fixture("result_audio_ok.json"))
        .await;
    let model = model(MUSIC_ENDPOINT);

    let handle = queued(fal.submit(&model, &music(30.4)).await.unwrap());

    // Mapped by the catalog: prompt, and a whole-second duration rounded up. The instrumental
    // flag has no counterpart in this model's `paramMap`, so it is not sent.
    assert_eq!(
        fal.submitted_body(MUSIC_ENDPOINT).await,
        json!({
            "prompt": "Playful pizzicato strings, light and bouncy",
            "duration": 31,
        })
    );
    let (outcome, polls) = fal.poll_to_the_end(&model, &handle).await;
    assert_eq!(polls, 3);
    let output = completed(outcome);
    assert_eq!(output.media, vec![MediaPayload::Url(AUDIO_URL.to_owned())]);
    assert!(!output.strip_audio);
    assert_eq!(
        output.raw_usage.unwrap()["audio"]["content_type"],
        "audio/wav"
    );
    assert!(
        fal.requests_under("POST", "/storage").await.is_empty(),
        "no file to upload"
    );
}

#[tokio::test]
async fn a_sound_effect_is_a_short_whole_second_request() {
    let fal = Fal::start().await;
    fal.mount_job(SFX_ENDPOINT, &fixture("result_audio_ok.json"))
        .await;
    let model = model(SFX_ENDPOINT);

    let handle = queued(fal.submit(&model, &sfx(0.5)).await.unwrap());

    // The model's shortest effect is one second.
    assert_eq!(
        fal.submitted_body(SFX_ENDPOINT).await,
        json!({"prompt": "A cartoon boing", "duration": 1})
    );
    let (outcome, _) = fal.poll_to_the_end(&model, &handle).await;
    assert_eq!(
        completed(outcome).media,
        vec![MediaPayload::Url(AUDIO_URL.to_owned())]
    );
}

#[tokio::test]
async fn the_duration_of_music_is_capped_by_the_model() {
    let fal = Fal::start().await;
    fal.mount_job(MUSIC_ENDPOINT, &fixture("result_audio_ok.json"))
        .await;

    fal.submit(&model(MUSIC_ENDPOINT), &music(1000.0))
        .await
        .unwrap();

    assert_eq!(fal.submitted_body(MUSIC_ENDPOINT).await["duration"], 380);
}

#[tokio::test]
async fn an_audio_result_without_audio_fails_the_job() {
    let fal = Fal::start().await;
    fal.mount_job(MUSIC_ENDPOINT, r#"{"seed": 1}"#).await;
    let model = model(MUSIC_ENDPOINT);
    let handle = queued(fal.submit(&model, &music(10.0)).await.unwrap());

    let (outcome, _) = fal.poll_to_the_end(&model, &handle).await;

    let err = failed(outcome);
    assert_eq!(err.kind, ProviderErrorKind::Unknown);
    assert!(err.message.contains("audio.url"), "{}", err.message);
}

#[tokio::test]
async fn a_moderated_audio_prompt_is_rejected_at_submission() {
    let fal = Fal::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path(format!("/{SFX_ENDPOINT}")))
        .respond_with(json_response(422, fixture("error_422_content_policy.json")))
        .mount(&fal.server)
        .await;

    let err = fal
        .submit(&model(SFX_ENDPOINT), &sfx(2.0))
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::ContentRejected);
}
