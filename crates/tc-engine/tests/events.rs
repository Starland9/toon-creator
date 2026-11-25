//! T020: `EngineEvent`, `EventSink` and `RecordingSink` (contracts/tauri-commands.md « Événements »).
//! Written before the implementation.

use std::sync::Arc;

use serde_json::json;
use tc_domain::{Capability, EpisodeId, JobId, SeriesId, UsdMicros, now};
use tc_engine::{AppError, AppErrorKind, EngineEvent, EventSink, JobDto, RecordingSink, RenderId};
use tc_store::db::{JobRecord, JobState};

fn sample_job() -> JobRecord {
    let at = now();
    JobRecord {
        id: JobId::new(),
        episode_id: EpisodeId::new(),
        series_id: SeriesId::new(),
        shot_id: None,
        capability: Capability::Video,
        provider: "fal".parse().unwrap(),
        model: "some/model".into(),
        fingerprint: "a".repeat(64).parse().unwrap(),
        request_json: r#"{"prompt":"a private prompt"}"#.into(),
        state: JobState::NeedsAttention,
        attempts: 2,
        remote_json: Some(r#"{"requestId":"abc"}"#.into()),
        estimated: UsdMicros::new(1_500_000),
        actual: Some(UsdMicros::new(1_400_000)),
        error_kind: Some("ambiguous".into()),
        error_message: Some("timed out".into()),
        result_take_id: None,
        created_at: at,
        updated_at: at,
    }
}

#[test]
fn episode_updated_is_tagged_and_camel_case() {
    let (series_id, episode_id) = (SeriesId::new(), EpisodeId::new());
    let event = EngineEvent::EpisodeUpdated {
        series_id,
        episode_id,
    };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        json!({
            "type": "episodeUpdated",
            "seriesId": series_id.to_string(),
            "episodeId": episode_id.to_string(),
        })
    );
}

#[test]
fn budget_blocked_carries_the_amounts_as_integers() {
    let episode_id = EpisodeId::new();
    let event = EngineEvent::BudgetBlocked {
        episode_id,
        cap: UsdMicros::new(25_000_000),
        spent: UsdMicros::new(20_000_000),
        reserved: UsdMicros::new(4_000_000),
        estimate: UsdMicros::new(2_000_000),
    };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        json!({
            "type": "budgetBlocked",
            "episodeId": episode_id.to_string(),
            "cap": 25_000_000,
            "spent": 20_000_000,
            "reserved": 4_000_000,
            "estimate": 2_000_000,
        })
    );
}

#[test]
fn render_events_use_the_contract_field_names() {
    let render_id = RenderId::new();
    let progress = EngineEvent::RenderProgress {
        render_id,
        phase: "encode".into(),
        progress: 0.5,
    };
    assert_eq!(
        serde_json::to_value(&progress).unwrap(),
        json!({"type": "renderProgress", "renderId": render_id.to_string(), "phase": "encode", "progress": 0.5})
    );
    let done = EngineEvent::RenderDone {
        render_id,
        output_path: "series/a/episodes/b/exports/x/episode.mp4".into(),
        publication_path: None,
    };
    let value = serde_json::to_value(&done).unwrap();
    assert_eq!(value["type"], "renderDone");
    assert_eq!(
        value["outputPath"],
        "series/a/episodes/b/exports/x/episode.mp4"
    );
    assert_eq!(value["publicationPath"], json!(null));

    let failed = EngineEvent::RenderFailed {
        render_id,
        error: AppError::new(
            AppErrorKind::FfmpegMissing,
            "no ffmpeg",
            "errors.ffmpegMissing",
        ),
    };
    let value = serde_json::to_value(&failed).unwrap();
    assert_eq!(value["type"], "renderFailed");
    assert_eq!(value["error"]["kind"], "FfmpegMissing");
    assert_eq!(value["error"]["i18nKey"], "errors.ffmpegMissing");
}

#[test]
fn render_ids_round_trip_as_plain_uuid_strings() {
    let id = RenderId::new();
    let text = id.to_string();
    assert_eq!(text.parse::<RenderId>().unwrap(), id);
    assert_eq!(serde_json::to_value(id).unwrap(), json!(text));
    assert_ne!(RenderId::new(), RenderId::new());
    assert!("not-a-uuid".parse::<RenderId>().is_err());
}

#[test]
fn a_job_event_exposes_the_summary_and_hides_the_request_and_remote_handles() {
    let job = sample_job();
    let dto = JobDto::from(&job);
    let event = EngineEvent::JobUpdated(dto);
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value["type"], "jobUpdated");
    assert_eq!(value["id"], job.id.to_string());
    assert_eq!(value["episodeId"], job.episode_id.to_string());
    assert_eq!(value["capability"], "Video");
    assert_eq!(value["provider"], "fal");
    assert_eq!(value["state"], "needs_attention");
    assert_eq!(value["attempts"], 2);
    assert_eq!(value["estimated"], 1_500_000);
    assert_eq!(value["actual"], 1_400_000);
    assert_eq!(value["errorKind"], "ambiguous");
    assert_eq!(value["errorMessage"], "timed out");
    let text = value.to_string();
    assert!(
        !text.contains("a private prompt"),
        "request_json must not leak: {text}"
    );
    assert!(
        !text.contains("requestId"),
        "remote_json must not leak: {text}"
    );
}

#[test]
fn the_job_error_message_is_redacted_again_on_the_way_out() {
    tc_providers::redact::register_secret("zz-job-dto-secret-999");
    let mut job = sample_job();
    job.error_message = Some("failed with zz-job-dto-secret-999".into());
    let dto = JobDto::from(&job);
    assert_eq!(dto.error_message.as_deref(), Some("failed with [REDACTED]"));
}

#[test]
fn the_recording_sink_keeps_events_in_order_and_can_be_drained() {
    let sink = Arc::new(RecordingSink::new());
    let (series_id, episode_id) = (SeriesId::new(), EpisodeId::new());
    sink.emit(EngineEvent::EpisodeUpdated {
        series_id,
        episode_id,
    });
    sink.emit(EngineEvent::BudgetBlocked {
        episode_id,
        cap: UsdMicros::ZERO,
        spent: UsdMicros::ZERO,
        reserved: UsdMicros::ZERO,
        estimate: UsdMicros::new(1),
    });
    let seen = sink.events();
    assert_eq!(seen.len(), 2);
    assert!(matches!(seen[0], EngineEvent::EpisodeUpdated { .. }));
    assert!(matches!(seen[1], EngineEvent::BudgetBlocked { .. }));
    assert_eq!(sink.events().len(), 2, "events() does not drain");

    let drained = sink.take();
    assert_eq!(drained, seen);
    assert!(sink.events().is_empty());

    // Usable behind the trait object the engine holds.
    let dynamic: Arc<dyn EventSink> = sink.clone();
    dynamic.emit(EngineEvent::EpisodeUpdated {
        series_id,
        episode_id,
    });
    assert_eq!(sink.events().len(), 1);
}

#[test]
fn every_event_knows_its_channel_name_from_the_contract() {
    let (series_id, episode_id, render_id) = (SeriesId::new(), EpisodeId::new(), RenderId::new());
    let channels = [
        (
            EngineEvent::JobUpdated(JobDto::from(&sample_job())),
            "job://updated",
        ),
        (
            EngineEvent::EpisodeUpdated {
                series_id,
                episode_id,
            },
            "episode://updated",
        ),
        (
            EngineEvent::BudgetBlocked {
                episode_id,
                cap: UsdMicros::ZERO,
                spent: UsdMicros::ZERO,
                reserved: UsdMicros::ZERO,
                estimate: UsdMicros::ZERO,
            },
            "budget://blocked",
        ),
        (
            EngineEvent::RenderProgress {
                render_id,
                phase: String::new(),
                progress: 0.0,
            },
            "render://progress",
        ),
        (
            EngineEvent::RenderDone {
                render_id,
                output_path: String::new(),
                publication_path: None,
            },
            "render://done",
        ),
        (
            EngineEvent::RenderFailed {
                render_id,
                error: AppError::internal("x"),
            },
            "render://failed",
        ),
    ];
    for (event, channel) in channels {
        assert_eq!(event.channel(), channel);
    }
}

#[test]
fn events_round_trip_through_json() {
    let event = EngineEvent::JobUpdated(JobDto::from(&sample_job()));
    let back: EngineEvent = serde_json::from_value(serde_json::to_value(&event).unwrap()).unwrap();
    assert_eq!(back, event);
}
