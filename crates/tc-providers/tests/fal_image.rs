//! fal.ai `Image` capability: the body built from the catalog entry (`paramMap`, `defaults`),
//! the reference uploads and the media found at `outputPath`, against a wiremock server
//! (constitution IV: no real call). Fixtures: `tests/fixtures/fal/`.

mod common;

use common::*;
use serde_json::json;
use tc_providers::{GenRequest, ImageRequest, LocalFile, MediaPayload, ProviderErrorKind};

const SEEDREAM_ENDPOINT: &str = "bytedance/seedream/v5.5/edit";
const IMAGE_URL: &str = "https://v3b.fal.media/files/b/0a8e5f1c/Qm7vT2c4Lw-out.png";

fn request(references: Vec<LocalFile>) -> GenRequest {
    GenRequest::Image(ImageRequest {
        prompt: "The rabbit waves from the kitchen door".to_owned(),
        references,
        aspect_ratio: "9:16".to_owned(),
        seed: Some(42),
    })
}

#[tokio::test]
async fn an_image_is_generated_from_uploaded_references() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(IMAGE_ENDPOINT, &fixture("result_image_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let rabbit = png(dir.path(), "rabbit.png", 1);
    let kitchen = png(dir.path(), "kitchen.png", 2);
    let model = model(IMAGE_ENDPOINT);

    let handle = queued(
        fal.submit(&model, &request(vec![rabbit.clone(), kitchen.clone()]))
            .await
            .unwrap(),
    );

    // Both references were uploaded, in order, with their own content.
    let uploads = fal.requests_under("PUT", "/storage/upload-target/").await;
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[0].body, std::fs::read(&rabbit.path).unwrap());
    assert_eq!(uploads[1].body, std::fs::read(&kitchen.path).unwrap());
    // The body is the catalog's `defaults` plus the mapped parameters.
    let body = fal.submitted_body(IMAGE_ENDPOINT).await;
    assert_eq!(
        body,
        json!({
            "prompt": "The rabbit waves from the kitchen door",
            "image_urls": [
                format!("https://v3b.fal.media/files/b/0001/{}.png", &rabbit.blake3[..16]),
                format!("https://v3b.fal.media/files/b/0002/{}.png", &kitchen.blake3[..16]),
            ],
            "aspect_ratio": "9:16",
            "num_images": 1,
            "resolution": "1K",
            "output_format": "png",
        })
    );

    // submit -> poll (queue, progress) -> poll (completed) -> result, as one flow.
    let (outcome, polls) = fal.poll_to_the_end(&model, &handle).await;
    assert_eq!(polls, 3);
    let output = completed(outcome);
    assert_eq!(output.media, vec![MediaPayload::Url(IMAGE_URL.to_owned())]);
    assert!(!output.strip_audio);
    assert_eq!(
        output.raw_usage.unwrap()["images"][0]["content_type"],
        "image/png"
    );
}

#[tokio::test]
async fn without_references_no_image_urls_field_is_sent_and_nothing_is_uploaded() {
    let fal = Fal::start().await;
    fal.mount_job(IMAGE_ENDPOINT, &fixture("result_image_ok.json"))
        .await;

    fal.submit(&model(IMAGE_ENDPOINT), &request(vec![]))
        .await
        .unwrap();

    let body = fal.submitted_body(IMAGE_ENDPOINT).await;
    assert!(body.get("image_urls").is_none(), "{body}");
    assert_eq!(body["aspect_ratio"], "9:16");
    assert!(fal.requests_under("POST", "/storage").await.is_empty());
}

#[tokio::test]
async fn a_model_without_aspect_ratio_keeps_its_own_image_size() {
    let fal = Fal::start().await;
    fal.mount_job(SEEDREAM_ENDPOINT, &fixture("result_image_ok.json"))
        .await;

    fal.submit(&model(SEEDREAM_ENDPOINT), &request(vec![]))
        .await
        .unwrap();

    let body = fal.submitted_body(SEEDREAM_ENDPOINT).await;
    assert!(body.get("aspect_ratio").is_none(), "{body}");
    assert_eq!(body["image_size"], json!({"width": 1080, "height": 1920}));
    assert_eq!(body["num_images"], 1);
}

#[tokio::test]
async fn only_the_media_at_the_output_path_is_returned() {
    let fal = Fal::start().await;
    let mut result = fixture_json("result_image_ok.json");
    let second = json!({
        "url": "https://v3b.fal.media/files/b/0a8e5f1c/second.png",
        "content_type": "image/png",
        "file_name": "second.png",
        "file_size": 10
    });
    result["images"].as_array_mut().unwrap().push(second);
    fal.mount_job(IMAGE_ENDPOINT, &result.to_string()).await;
    let model = model(IMAGE_ENDPOINT);
    let handle = queued(fal.submit(&model, &request(vec![])).await.unwrap());

    let (outcome, _) = fal.poll_to_the_end(&model, &handle).await;

    let output = completed(outcome);
    assert_eq!(output.media, vec![MediaPayload::Url(IMAGE_URL.to_owned())]);
    // The whole result is kept for the ledger.
    assert_eq!(
        output.raw_usage.unwrap()["images"].as_array().map(Vec::len),
        Some(2)
    );
}

#[tokio::test]
async fn the_references_of_a_second_image_are_not_uploaded_again() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_job(IMAGE_ENDPOINT, &fixture("result_image_ok.json"))
        .await;
    let dir = tempfile::tempdir().unwrap();
    let rabbit = png(dir.path(), "rabbit.png", 1);
    let owl = png(dir.path(), "owl.png", 3);
    let model = model(IMAGE_ENDPOINT);

    fal.submit(&model, &request(vec![rabbit.clone()]))
        .await
        .unwrap();
    fal.submit(&model, &request(vec![rabbit, owl]))
        .await
        .unwrap();

    assert_eq!(fal.count("POST", "/storage/upload/initiate").await, 2);
    let bodies = fal.submitted_bodies(IMAGE_ENDPOINT).await;
    assert_eq!(bodies[0]["image_urls"][0], bodies[1]["image_urls"][0]);
    assert_eq!(bodies[1]["image_urls"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn an_image_with_a_moderation_error_fails_with_content_rejected() {
    let fal = Fal::start().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    let model = model(IMAGE_ENDPOINT);
    let handle = queued(fal.submit(&model, &request(vec![])).await.unwrap());
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path(format!(
            "/fal-ai/nano-banana-pro/requests/{REQUEST_ID}/status"
        )))
        .respond_with(json_response(200, fixture("status_completed_error.json")))
        .mount(&fal.server)
        .await;

    let (outcome, polls) = fal.poll_to_the_end(&model, &handle).await;

    assert_eq!(polls, 1);
    let err = failed(outcome);
    assert_eq!(err.kind, ProviderErrorKind::ContentRejected);
}
