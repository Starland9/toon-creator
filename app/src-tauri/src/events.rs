//! The bridge from the engine's events to the web UI (contracts/tauri-commands.md « Événements »).
//!
//! The engine calls [`EventSink::emit`]; [`TauriEventSink`] forwards each [`EngineEvent`] on the
//! channel the contract names (`job://updated`, `episode://updated`, `budget://blocked`,
//! `render://progress`, `render://done`, `render://failed`) with the payload the contract
//! describes, in camelCase.

use serde_json::Value;
use tauri::{AppHandle, Emitter, Runtime};
use tc_engine::{EngineEvent, EventSink};

/// The payload of `event` on its channel: the serialization of the engine event without its
/// `type` tag (the channel already says what it is), e.g. a `JobDto` for `job://updated`.
#[must_use]
pub fn event_payload(event: &EngineEvent) -> Value {
    // `EngineEvent` is serialized as `{ "type": "<variant>", ...fields }` (the fields of the
    // newtype variant `JobUpdated(JobDto)` are the fields of the `JobDto`).
    let mut payload = match serde_json::to_value(event) {
        Ok(payload) => payload,
        Err(error) => {
            tracing::error!(%error, channel = event.channel(), "an engine event cannot be serialized");
            return Value::Null;
        }
    };
    if let Some(fields) = payload.as_object_mut() {
        fields.remove("type");
    }
    payload
}

/// Forwards the events of the engine to every webview.
pub struct TauriEventSink<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> TauriEventSink<R> {
    /// A sink that emits through `app`.
    #[must_use]
    pub fn new(app: AppHandle<R>) -> Self {
        Self { app }
    }
}

impl<R: Runtime> EventSink for TauriEventSink<R> {
    fn emit(&self, event: EngineEvent) {
        let channel = event.channel();
        if let Err(error) = self.app.emit(channel, event_payload(&event)) {
            // Nobody to tell: the UI reloads what it shows when it gets focus back.
            tracing::warn!(%error, channel, "an event could not be sent to the UI");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use serde_json::json;
    use tauri::Listener;
    use tc_domain::{Capability, EpisodeId, JobId, ProviderId, SeriesId, UsdMicros};
    use tc_engine::{AppError, JobDto, RenderId};
    use tc_store::db::JobState;

    use super::*;

    fn job() -> JobDto {
        let now = tc_domain::now();
        JobDto {
            id: JobId::new(),
            episode_id: EpisodeId::new(),
            series_id: SeriesId::new(),
            shot_id: None,
            capability: Capability::Video,
            provider: ProviderId::new("fal").expect("provider id"),
            model: "some-model".to_owned(),
            state: JobState::Running,
            attempts: 1,
            estimated: UsdMicros::new(1_500_000),
            actual: None,
            error_kind: None,
            error_message: None,
            result_take_id: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn keys(payload: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = payload
            .as_object()
            .expect("an object payload")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn job_updated_is_the_job_dto_itself() {
        let dto = job();

        let payload = event_payload(&EngineEvent::JobUpdated(dto.clone()));

        assert_eq!(payload, serde_json::to_value(&dto).expect("dto"));
        assert!(payload.get("type").is_none());
        assert_eq!(payload["state"], "running");
        assert_eq!(payload["estimated"], 1_500_000);
        assert_eq!(payload["id"], dto.id.to_string().as_str());
    }

    #[test]
    fn episode_updated_carries_both_ids() {
        let (series_id, episode_id) = (SeriesId::new(), EpisodeId::new());

        let payload = event_payload(&EngineEvent::EpisodeUpdated {
            series_id,
            episode_id,
        });

        assert_eq!(
            payload,
            json!({ "seriesId": series_id.to_string(), "episodeId": episode_id.to_string() })
        );
    }

    #[test]
    fn budget_blocked_amounts_are_plain_numbers() {
        let episode_id = EpisodeId::new();

        let payload = event_payload(&EngineEvent::BudgetBlocked {
            episode_id,
            cap: UsdMicros::from_dollars(25),
            spent: UsdMicros::new(24_000_000),
            reserved: UsdMicros::new(500_000),
            estimate: UsdMicros::new(2_000_000),
        });

        assert_eq!(
            payload,
            json!({
                "episodeId": episode_id.to_string(),
                "cap": 25_000_000,
                "spent": 24_000_000,
                "reserved": 500_000,
                "estimate": 2_000_000,
            })
        );
    }

    #[test]
    fn render_events_follow_the_contract() {
        let render_id = RenderId::new();

        let progress = event_payload(&EngineEvent::RenderProgress {
            render_id,
            phase: "encode".to_owned(),
            progress: 0.5,
        });
        let done = event_payload(&EngineEvent::RenderDone {
            render_id,
            output_path: "series/a/episodes/b/exports/final.mp4".to_owned(),
            publication_path: Some("series/a/episodes/b/exports/publication.txt".to_owned()),
        });
        let failed = event_payload(&EngineEvent::RenderFailed {
            render_id,
            error: AppError::internal("ffmpeg crashed"),
        });

        assert_eq!(keys(&progress), ["phase", "progress", "renderId"]);
        assert_eq!(progress["renderId"], render_id.to_string().as_str());
        assert_eq!(progress["progress"], 0.5);
        assert_eq!(keys(&done), ["outputPath", "publicationPath", "renderId"]);
        assert_eq!(done["outputPath"], "series/a/episodes/b/exports/final.mp4");
        assert_eq!(keys(&failed), ["error", "renderId"]);
        assert_eq!(
            keys(&failed["error"]),
            ["i18nKey", "kind", "message", "params"]
        );
        assert_eq!(failed["error"]["kind"], "Internal");
    }

    #[test]
    fn every_event_is_an_object_without_a_type_tag() {
        let events = [
            EngineEvent::JobUpdated(job()),
            EngineEvent::EpisodeUpdated {
                series_id: SeriesId::new(),
                episode_id: EpisodeId::new(),
            },
            EngineEvent::RenderProgress {
                render_id: RenderId::new(),
                phase: "mix".to_owned(),
                progress: 1.0,
            },
        ];

        for event in events {
            let payload = event_payload(&event);

            assert!(payload.is_object(), "{}: {payload}", event.channel());
            assert!(payload.get("type").is_none(), "{}", event.channel());
        }
    }

    #[test]
    fn the_sink_emits_on_the_contract_channel_with_the_payload() {
        let app = tauri::test::mock_app();
        let (sender, received) = mpsc::channel();
        for channel in ["job://updated", "episode://updated", "render://progress"] {
            let sender = sender.clone();
            app.listen(channel, move |event| {
                sender
                    .send((channel, event.payload().to_owned()))
                    .expect("receiver alive");
            });
        }
        let sink = TauriEventSink::new(app.handle().clone());
        let dto = job();
        let (series_id, episode_id) = (SeriesId::new(), EpisodeId::new());

        sink.emit(EngineEvent::JobUpdated(dto.clone()));
        sink.emit(EngineEvent::EpisodeUpdated {
            series_id,
            episode_id,
        });

        let wait = Duration::from_secs(5);
        let (channel, payload) = received.recv_timeout(wait).expect("job event");
        assert_eq!(channel, "job://updated");
        let payload: Value = serde_json::from_str(&payload).expect("json payload");
        assert_eq!(payload, serde_json::to_value(&dto).expect("dto"));
        let (channel, payload) = received.recv_timeout(wait).expect("episode event");
        assert_eq!(channel, "episode://updated");
        let payload: Value = serde_json::from_str(&payload).expect("json payload");
        assert_eq!(payload["episodeId"], episode_id.to_string().as_str());
        assert_eq!(payload["seriesId"], series_id.to_string().as_str());
    }
}
