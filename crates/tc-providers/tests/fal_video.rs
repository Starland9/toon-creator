//! fal.ai `Video` and `LipSync` capabilities: duration typed by `paramMap` and bounded by
//! `limits`, resolution, `stripAudio`, the uploads of the first frame, the clip and the voice
//! track, against a wiremock server (constitution IV: no real call). Fixtures:
//! `tests/fixtures/fal/`.

mod common;

use common::*;
use serde_json::{Value, json};
use tc_providers::{
    GenRequest, LipSyncRequest, LocalFile, MediaPayload, ProviderErrorKind, VideoRequest,
};

const SYNC_LIPSYNC_ENDPOINT: &str = "fal-ai/sync-lipsync/v2/pro";
const VIDEO_URL: &str = "https://v3.fal.media/files/lion/Hd4sP0eXa1-out.mp4";
const LIPSYNC_URL: &str = "https://v3.fal.media/files/panda/Rt9yU3bNk6-lipsync.mp4";

fn video_request(start_image: LocalFile, duration_s: f32, resolution: Option<&str>) -> GenRequest {
    GenRequest::Video(VideoRequest {
        start_image,
        prompt: "The rabbit turns his head and smiles".to_owned(),
        duration_s,
        resolution: resolution.map(str::to_owned),
    })
}

/// The URL the mock gives to the first upload of `file`.
fn uploaded_url(number: usize, file: &LocalFile, extension: &str) -> String {
    format!(
        "https://v3b.fal.media/files/b/{number:04}/{}.{extension}",
        &file.blake3[..16]
    )
}

// ---------------------------------------------------------------------------------------------
// Video
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn kling_gets_the_first_frame_and_an_integer_duration() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(KLING_ENDPOINT, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);
    let model = model(KLING_ENDPOINT);

    let handle = queued(
        fal.submit(&model, &video_request(frame.clone(), 4.5, None))
            .await
            .unwrap(),
    );

    let body = fal.submitted_body(KLING_ENDPOINT).await;
    assert_eq!(
        body,
        json!({
            "resolution": "720p",
            "start_image_url": uploaded_url(1, &frame, "png"),
            "prompt": "The rabbit turns his head and smiles",
            "duration": 5,
        })
    );
    assert!(
        body["duration"].is_i64(),
        "an integer, not a string: {body}"
    );

    let (outcome, polls) = fal.poll_to_the_end(&model, &handle).await;
    assert_eq!(polls, 3);
    let output = completed(outcome);
    assert_eq!(output.media, vec![MediaPayload::Url(VIDEO_URL.to_owned())]);
    // Kling has no way to turn its sound off: the track is dropped at editing.
    assert!(output.strip_audio);
    assert_eq!(
        output.raw_usage.unwrap()["video"]["content_type"],
        "video/mp4"
    );
}

#[tokio::test]
async fn the_requested_resolution_replaces_the_default() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(KLING_ENDPOINT, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);

    fal.submit(
        &model(KLING_ENDPOINT),
        &video_request(frame, 5.0, Some("1080p")),
    )
    .await
    .unwrap();

    assert_eq!(
        fal.submitted_body(KLING_ENDPOINT).await["resolution"],
        "1080p"
    );
}

#[tokio::test]
async fn an_unsupported_resolution_is_refused_before_anything_is_uploaded() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(KLING_ENDPOINT, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);

    let err = fal
        .submit(
            &model(KLING_ENDPOINT),
            &video_request(frame, 5.0, Some("4k")),
        )
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    assert!(
        err.message.contains("4k") && err.message.contains("720p"),
        "{err}"
    );
    assert!(fal.server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_model_that_does_not_map_the_resolution_does_not_get_it() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    let endpoint = "kling/v4/flash/image-to-video";
    fal.mount_job(endpoint, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);

    fal.submit(&model(endpoint), &video_request(frame, 5.0, Some("720p")))
        .await
        .unwrap();

    let body = fal.submitted_body(endpoint).await;
    assert!(body.get("resolution").is_none(), "{body}");
    assert_eq!(body["duration"], 5);
}

#[tokio::test]
async fn the_duration_is_kept_within_the_limits_of_the_model() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(KLING_ENDPOINT, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);
    let model = model(KLING_ENDPOINT);

    for requested in [1.0, 2.99, 3.0, 12.2, 99.0] {
        fal.submit(&model, &video_request(frame.clone(), requested, None))
            .await
            .unwrap();
    }

    let durations: Vec<Value> = fal
        .submitted_bodies(KLING_ENDPOINT)
        .await
        .into_iter()
        .map(|body| body["duration"].clone())
        .collect();
    // Limits of the catalog entry: 3 to 30 seconds, whole seconds.
    assert_eq!(
        durations,
        [json!(3), json!(3), json!(3), json!(13), json!(30)]
    );
}

#[tokio::test]
async fn seedance_gets_image_url_and_a_duration_string() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(SEEDANCE_ENDPOINT, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);
    let model = model(SEEDANCE_ENDPOINT);

    let handle = queued(
        fal.submit(&model, &video_request(frame.clone(), 5.2, None))
            .await
            .unwrap(),
    );

    let body = fal.submitted_body(SEEDANCE_ENDPOINT).await;
    assert_eq!(
        body,
        json!({
            "resolution": "720p",
            "generate_audio": false,
            "aspect_ratio": "auto",
            "image_url": uploaded_url(1, &frame, "png"),
            "prompt": "The rabbit turns his head and smiles",
            "duration": "6",
        })
    );
    let (outcome, _) = fal.poll_to_the_end(&model, &handle).await;
    let output = completed(outcome);
    assert_eq!(output.media, vec![MediaPayload::Url(VIDEO_URL.to_owned())]);
    assert!(!output.strip_audio, "Seedance is asked for a silent clip");
}

#[tokio::test]
async fn wan_keeps_its_silent_vertical_defaults() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(WAN_ENDPOINT, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);

    fal.submit(
        &model(WAN_ENDPOINT),
        &video_request(frame, 3.0, Some("480p")),
    )
    .await
    .unwrap();

    let body = fal.submitted_body(WAN_ENDPOINT).await;
    assert_eq!(body["audio"], false);
    assert_eq!(body["aspect_ratio"], "9:16");
    assert_eq!(body["resolution"], "480p");
    assert_eq!(body["duration"], 3);
    assert!(
        body["start_image_url"]
            .as_str()
            .unwrap()
            .contains("/files/b/0001/")
    );
}

#[tokio::test]
async fn the_first_frame_is_uploaded_once_across_takes() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(KLING_ENDPOINT, &fixture("result_video_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);
    let model = model(KLING_ENDPOINT);

    fal.submit(&model, &video_request(frame.clone(), 4.0, None))
        .await
        .unwrap();
    fal.submit(&model, &video_request(frame, 6.0, None))
        .await
        .unwrap();

    assert_eq!(fal.count("POST", "/storage/upload/initiate").await, 1);
    let bodies = fal.submitted_bodies(KLING_ENDPOINT).await;
    assert_eq!(bodies[0]["start_image_url"], bodies[1]["start_image_url"]);
}

// ---------------------------------------------------------------------------------------------
// Lip-sync
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn lipsync_uploads_the_clip_and_the_voice_and_returns_the_synced_clip() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(LIPSYNC_ENDPOINT, &fixture("result_lipsync_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let clip = mp4(dir.path(), "shot.mp4", 1);
    let voice = mp3(dir.path(), "line.mp3", 2);
    let model = model(LIPSYNC_ENDPOINT);

    let handle = queued(
        fal.submit(
            &model,
            &GenRequest::LipSync(LipSyncRequest {
                video: clip.clone(),
                audio: voice.clone(),
            }),
        )
        .await
        .unwrap(),
    );

    // Two uploads, the clip first, each with its own type.
    let initiations = fal.requests("POST", "/storage/upload/initiate").await;
    let announced: Vec<Value> = initiations
        .iter()
        .map(|request| request.body_json().unwrap())
        .collect();
    assert_eq!(announced[0]["content_type"], "video/mp4");
    assert_eq!(announced[1]["content_type"], "audio/mpeg");
    let puts = fal.requests_under("PUT", "/storage/upload-target/").await;
    assert_eq!(puts[0].body, std::fs::read(&clip.path).unwrap());
    assert_eq!(puts[1].body, std::fs::read(&voice.path).unwrap());
    assert_eq!(content_type(&puts[0]), "video/mp4");
    assert_eq!(content_type(&puts[1]), "audio/mpeg");
    // The model's own field names; the three-segment-plus endpoint keeps two in its job URLs.
    assert_eq!(
        fal.submitted_body(LIPSYNC_ENDPOINT).await,
        json!({
            "video_url": uploaded_url(1, &clip, "mp4"),
            "audio_url": uploaded_url(2, &voice, "mp3"),
        })
    );
    assert!(handle.status_url.contains("/fal-ai/kling-video/requests/"));

    let (outcome, polls) = fal.poll_to_the_end(&model, &handle).await;
    assert_eq!(polls, 3);
    let output = completed(outcome);
    assert_eq!(
        output.media,
        vec![MediaPayload::Url(LIPSYNC_URL.to_owned())]
    );
    assert!(!output.strip_audio);
}

#[tokio::test]
async fn lipsync_models_keep_their_defaults() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(SYNC_LIPSYNC_ENDPOINT, &fixture("result_lipsync_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();

    fal.submit(
        &model(SYNC_LIPSYNC_ENDPOINT),
        &GenRequest::LipSync(LipSyncRequest {
            video: mp4(dir.path(), "shot.mp4", 1),
            audio: mp3(dir.path(), "line.mp3", 2),
        }),
    )
    .await
    .unwrap();

    let body = fal.submitted_body(SYNC_LIPSYNC_ENDPOINT).await;
    assert_eq!(body["sync_mode"], "cut_off");
    assert!(body["video_url"].is_string() && body["audio_url"].is_string());
}

#[tokio::test]
async fn a_lipsync_failure_reported_by_the_job_is_a_failed_poll() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_submit(LIPSYNC_ENDPOINT).await;
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path(format!(
            "/fal-ai/kling-video/requests/{REQUEST_ID}/status"
        )))
        .respond_with(json_response(
            200,
            json!({
                "status": "COMPLETED",
                "error": "No face detected in the video",
                "error_type": "no_face_detected"
            })
            .to_string(),
        ))
        .mount(&fal.server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let model = model(LIPSYNC_ENDPOINT);
    let handle = queued(
        fal.submit(
            &model,
            &GenRequest::LipSync(LipSyncRequest {
                video: mp4(dir.path(), "shot.mp4", 1),
                audio: mp3(dir.path(), "line.mp3", 2),
            }),
        )
        .await
        .unwrap(),
    );

    let (outcome, _) = fal.poll_to_the_end(&model, &handle).await;

    let err = failed(outcome);
    assert_eq!(err.provider_code.as_deref(), Some("no_face_detected"));
    assert!(err.message.contains("No face"), "{}", err.message);
}
