//! T063: the spending summary of an episode (US7, FR-024, SC-004). Rows are written straight into
//! the ledger of a temporary engine; nothing is generated and nothing is paid. Written before the
//! implementation.
//!
//! * scenario 1: with past generations, the summary of an episode gives the total, the detail by
//!   step and by service, every line, and the gap between estimated and actual;
//! * scenario 2: once the default cap was changed, a new episode gets that cap.

mod common;

use common::{TestEnv, create_series_with_episode, open_env, provider};
use serde_json::json;
use tc_domain::{
    AppSettings, Capability, Episode, EpisodeId, JobId, SeriesId, TargetDuration, Timestamp,
    UsdMicros,
};
use tc_engine::pipeline::EpisodeDraft;
use tc_engine::{AppErrorKind, Engine};
use tc_store::db::NewLedgerEntry;
use tc_store::{EpisodeRepo, SeriesRepo};

const MR_LONELY_CAP: UsdMicros = UsdMicros::from_dollars(25);

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

/// A row of the ledger of `episode`.
#[allow(clippy::too_many_arguments)]
fn row(
    series_id: SeriesId,
    episode_id: EpisodeId,
    capability: Capability,
    service: &str,
    model: &str,
    estimated: i64,
    actual: Option<i64>,
    created_at: &str,
) -> NewLedgerEntry {
    NewLedgerEntry {
        job_id: JobId::new(),
        episode_id,
        series_id,
        capability,
        provider: provider(service),
        model: model.to_owned(),
        estimated: UsdMicros::new(estimated),
        actual: actual.map(UsdMicros::new),
        created_at: at(created_at),
    }
}

fn insert(engine: &Engine, entries: &[NewLedgerEntry]) {
    for entry in entries {
        engine.db().insert_entry(entry).unwrap();
    }
}

/// An engine with one series and one episode (cap 25 dollars).
struct Fixture {
    env: TestEnv,
    series: SeriesId,
    episode: EpisodeId,
}

async fn fixture() -> Fixture {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, MR_LONELY_CAP);
    Fixture {
        series: series.id,
        episode: episode.id,
        env,
    }
}

impl Fixture {
    fn engine(&self) -> &Engine {
        &self.env.engine
    }

    /// The five generations of an episode that went through the whole pipeline: the script (the
    /// provider reported the real cost), two key images (one with a real cost), a voice and a video
    /// (the provider billed more than the estimate).
    fn spend(&self) {
        let (s, e) = (self.series, self.episode);
        insert(
            self.engine(),
            &[
                row(
                    s,
                    e,
                    Capability::Text,
                    "openrouter",
                    "llm/script",
                    20_000,
                    Some(12_300),
                    "2026-11-25T10:00:00Z",
                ),
                row(
                    s,
                    e,
                    Capability::Image,
                    "fal",
                    "img/one",
                    150_000,
                    None,
                    "2026-11-25T10:05:00Z",
                ),
                row(
                    s,
                    e,
                    Capability::Image,
                    "fal",
                    "img/one",
                    150_000,
                    Some(140_000),
                    "2026-11-25T10:06:00Z",
                ),
                row(
                    s,
                    e,
                    Capability::Voice,
                    "elevenlabs",
                    "voice/v2",
                    30_000,
                    Some(33_000),
                    "2026-11-25T10:07:00Z",
                ),
                row(
                    s,
                    e,
                    Capability::Video,
                    "fal",
                    "vid/kling",
                    500_000,
                    Some(600_000),
                    "2026-11-25T10:10:00Z",
                ),
            ],
        );
    }
}

// ------------------------------------------------------------------- scenario 1: the summary

#[tokio::test]
async fn an_episode_without_spending_has_an_empty_summary() {
    let fx = fixture().await;

    let summary = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap();

    assert_eq!(summary.total_estimated, UsdMicros::ZERO);
    assert_eq!(summary.total_actual_or_estimated, UsdMicros::ZERO);
    assert!(summary.by_capability.is_empty());
    assert!(summary.by_provider.is_empty());
    assert!(summary.entries.is_empty());
    assert_eq!(
        summary
            .estimate_vs_actual
            .estimated_total_for_entries_with_actual,
        UsdMicros::ZERO
    );
    assert_eq!(summary.estimate_vs_actual.actual_total, UsdMicros::ZERO);
    assert_eq!(summary.estimate_vs_actual.delta, UsdMicros::ZERO);
    assert_eq!(
        summary.estimate_vs_actual.delta_pct, None,
        "nothing to compare with"
    );
}

#[tokio::test]
async fn the_summary_gives_the_total_and_the_detail_by_step_and_by_service() {
    let fx = fixture().await;
    fx.spend();

    let summary = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap();

    // Estimates: 20 000 + 150 000 + 150 000 + 30 000 + 500 000.
    assert_eq!(summary.total_estimated, UsdMicros::new(850_000));
    // The actual cost where known, the estimate otherwise: 12 300 + 150 000 + 140 000 + 33 000
    // + 600 000.
    assert_eq!(summary.total_actual_or_estimated, UsdMicros::new(935_300));
    // It is what the budget guard counts as spent.
    let (_, spent) = fx.engine().db().sum_for_episode(fx.episode).unwrap();
    assert_eq!(summary.total_actual_or_estimated, spent);

    let by_capability: Vec<_> = summary
        .by_capability
        .iter()
        .map(|(capability, amounts)| {
            (
                *capability,
                amounts.estimated.micros(),
                amounts.actual_or_estimated.micros(),
                amounts.count,
            )
        })
        .collect();
    assert_eq!(
        by_capability,
        [
            (Capability::Text, 20_000, 12_300, 1),
            (Capability::Image, 300_000, 290_000, 2),
            (Capability::Video, 500_000, 600_000, 1),
            (Capability::Voice, 30_000, 33_000, 1),
        ]
    );

    let by_provider: Vec<_> = summary
        .by_provider
        .iter()
        .map(|(service, amounts)| {
            (
                service.to_string(),
                amounts.estimated.micros(),
                amounts.actual_or_estimated.micros(),
                amounts.count,
            )
        })
        .collect();
    assert_eq!(
        by_provider,
        [
            ("elevenlabs".to_owned(), 30_000, 33_000, 1),
            ("fal".to_owned(), 800_000, 890_000, 3),
            ("openrouter".to_owned(), 20_000, 12_300, 1),
        ]
    );

    // Each group adds up to the total.
    let of_capabilities: UsdMicros = summary
        .by_capability
        .values()
        .map(|a| a.actual_or_estimated)
        .sum();
    let of_providers: UsdMicros = summary
        .by_provider
        .values()
        .map(|a| a.actual_or_estimated)
        .sum();
    assert_eq!(of_capabilities, summary.total_actual_or_estimated);
    assert_eq!(of_providers, summary.total_actual_or_estimated);
}

#[tokio::test]
async fn every_expense_is_listed_with_its_date_step_service_model_and_costs() {
    let fx = fixture().await;
    fx.spend();

    let summary = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap();

    assert_eq!(summary.entries.len(), 5, "one line per generation");
    let first = &summary.entries[0];
    assert_eq!(first.created_at, at("2026-11-25T10:00:00Z"));
    assert_eq!(first.capability, Capability::Text);
    assert_eq!(first.provider, provider("openrouter"));
    assert_eq!(first.model, "llm/script");
    assert_eq!(first.estimated, UsdMicros::new(20_000));
    assert_eq!(first.actual, Some(UsdMicros::new(12_300)));
    // The actual cost is unknown for the second line: it is not shown as zero.
    assert_eq!(summary.entries[1].actual, None);
    // Oldest first.
    let dates: Vec<_> = summary
        .entries
        .iter()
        .map(|entry| entry.created_at)
        .collect();
    let mut sorted = dates.clone();
    sorted.sort();
    assert_eq!(dates, sorted);
    // Every line has its own id (the UI uses it as a key).
    let ids: Vec<_> = summary.entries.iter().map(|entry| entry.id).collect();
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
}

#[tokio::test]
async fn the_gap_between_estimated_and_actual_only_compares_what_has_an_actual_cost() {
    let fx = fixture().await;
    fx.spend();

    let gap = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap()
        .estimate_vs_actual;

    // The row without an actual cost (150 000 estimated) is left out of both sides:
    // estimated 20 000 + 150 000 + 30 000 + 500 000 against actual 12 300 + 140 000 + 33 000
    // + 600 000.
    assert_eq!(
        gap.estimated_total_for_entries_with_actual,
        UsdMicros::new(700_000)
    );
    assert_eq!(gap.actual_total, UsdMicros::new(785_300));
    assert_eq!(gap.delta, UsdMicros::new(85_300), "actual - estimated");
    let pct = gap.delta_pct.expect("there is something to compare");
    assert!((pct - 12.185_714_285).abs() < 1e-6, "{pct}");
}

#[tokio::test]
async fn an_actual_cost_below_the_estimate_gives_a_negative_gap() {
    let fx = fixture().await;
    insert(
        fx.engine(),
        &[row(
            fx.series,
            fx.episode,
            Capability::Video,
            "fal",
            "vid/kling",
            1_000_000,
            Some(800_000),
            "2026-11-25T10:00:00Z",
        )],
    );

    let gap = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap()
        .estimate_vs_actual;

    assert_eq!(gap.delta, UsdMicros::new(-200_000));
    let pct = gap.delta_pct.unwrap();
    assert!((pct + 20.0).abs() < 1e-9, "{pct}");
}

#[tokio::test]
async fn an_actual_cost_of_zero_is_an_actual_cost() {
    // A free generation (the provider reported 0) is compared with its estimate; it is not
    // mistaken for an unknown cost.
    let fx = fixture().await;
    insert(
        fx.engine(),
        &[row(
            fx.series,
            fx.episode,
            Capability::Image,
            "fal",
            "img/one",
            150_000,
            Some(0),
            "2026-11-25T10:00:00Z",
        )],
    );

    let summary = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap();

    assert_eq!(summary.total_actual_or_estimated, UsdMicros::ZERO);
    assert_eq!(
        summary
            .estimate_vs_actual
            .estimated_total_for_entries_with_actual,
        UsdMicros::new(150_000)
    );
    assert_eq!(summary.estimate_vs_actual.delta, UsdMicros::new(-150_000));
    assert_eq!(summary.estimate_vs_actual.delta_pct, Some(-100.0));
}

#[tokio::test]
async fn the_rows_of_other_episodes_are_not_mixed_in() {
    let fx = fixture().await;
    fx.spend();
    let other = EpisodeId::new();
    insert(
        fx.engine(),
        &[row(
            fx.series,
            other,
            Capability::Video,
            "fal",
            "vid/kling",
            9_000_000,
            None,
            "2026-11-25T11:00:00Z",
        )],
    );

    let summary = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap();

    assert_eq!(summary.total_estimated, UsdMicros::new(850_000));
    assert_eq!(summary.entries.len(), 5);
}

#[tokio::test]
async fn an_episode_that_does_not_exist_is_not_found() {
    let fx = fixture().await;

    let missing = fx
        .engine()
        .ledger_episode(fx.series, EpisodeId::new())
        .await
        .unwrap_err();
    assert_eq!(missing.kind, AppErrorKind::NotFound);
    let wrong_series = fx
        .engine()
        .ledger_episode(SeriesId::new(), fx.episode)
        .await
        .unwrap_err();
    assert_eq!(wrong_series.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn the_summary_crosses_the_ipc_boundary_in_camel_case_with_amounts_as_integers() {
    let fx = fixture().await;
    insert(
        fx.engine(),
        &[
            row(
                fx.series,
                fx.episode,
                Capability::Video,
                "fal",
                "vid/kling",
                500_000,
                Some(600_000),
                "2026-11-25T10:10:00Z",
            ),
            row(
                fx.series,
                fx.episode,
                Capability::Image,
                "fal",
                "img/one",
                150_000,
                None,
                "2026-11-25T10:05:00Z",
            ),
        ],
    );

    let summary = fx
        .engine()
        .ledger_episode(fx.series, fx.episode)
        .await
        .unwrap();
    let wire = serde_json::to_value(&summary).unwrap();

    assert_eq!(wire["totalEstimated"], 650_000);
    assert_eq!(wire["totalActualOrEstimated"], 750_000);
    assert_eq!(
        wire["byCapability"]["Video"],
        json!({"estimated": 500_000, "actualOrEstimated": 600_000, "count": 1})
    );
    assert_eq!(
        wire["byProvider"]["fal"],
        json!({"estimated": 650_000, "actualOrEstimated": 750_000, "count": 2})
    );
    let line = &wire["entries"][0];
    assert_eq!(line["capability"], "Video");
    assert_eq!(line["provider"], "fal");
    assert_eq!(line["model"], "vid/kling");
    assert_eq!(line["estimated"], 500_000);
    assert_eq!(line["actual"], 600_000);
    assert_eq!(line["createdAt"], "2026-11-25T10:10:00Z");
    assert!(wire["entries"][1]["actual"].is_null());
    assert_eq!(
        wire["estimateVsActual"],
        json!({
            "estimatedTotalForEntriesWithActual": 500_000,
            "actualTotal": 600_000,
            "delta": 100_000,
            "deltaPct": 20.0
        })
    );
}

// ------------------------------------------------------------------ the list of a series

#[tokio::test]
async fn the_spending_list_of_a_series_shows_every_episode_with_its_total_and_its_cap() {
    let fx = fixture().await;
    fx.spend();
    // A second episode, never generated, with its own cap, and an episode of another series.
    let series = fx.series;
    let handle = SeriesRepo::new(fx.engine().workspace())
        .find(series)
        .unwrap();
    let hero = fx.engine().load_series(series).unwrap().characters[0].id;
    let mut quiet = Episode::new(
        series,
        "Le silence",
        "Nothing happens.",
        vec![hero],
        UsdMicros::from_dollars(5),
    );
    quiet.created_at = at("2099-01-01T00:00:00Z");
    EpisodeRepo::new(fx.engine().workspace())
        .create(&handle, &quiet)
        .unwrap();
    let (_, foreign) = create_series_with_episode(fx.engine(), UsdMicros::from_dollars(7));
    insert(
        fx.engine(),
        &[row(
            foreign.series_id,
            foreign.id,
            Capability::Video,
            "fal",
            "vid/kling",
            1_000_000,
            None,
            "2026-11-25T11:00:00Z",
        )],
    );

    let list = fx.engine().ledger_series(series).await.unwrap();

    assert_eq!(list.len(), 2, "only the episodes of this series");
    assert_eq!(list[0].episode_id, fx.episode);
    assert_eq!(list[0].title, "Le téléphone rose");
    assert_eq!(list[0].total, UsdMicros::new(935_300));
    assert_eq!(list[0].cap, MR_LONELY_CAP);
    assert_eq!(list[1].episode_id, quiet.id);
    assert_eq!(list[1].title, "Le silence");
    assert_eq!(list[1].total, UsdMicros::ZERO);
    assert_eq!(list[1].cap, UsdMicros::from_dollars(5));

    let wire = serde_json::to_value(&list[0]).unwrap();
    assert_eq!(wire["episodeId"], fx.episode.to_string());
    assert_eq!(wire["total"], 935_300);
    assert_eq!(wire["cap"], 25_000_000);
}

#[tokio::test]
async fn the_spending_list_of_an_unknown_series_is_not_found() {
    let fx = fixture().await;

    let error = fx
        .engine()
        .ledger_series(SeriesId::new())
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::NotFound);
}

// ----------------------------------------------------- scenario 2: the default cap applies

#[tokio::test]
async fn a_new_episode_gets_the_default_cap_that_was_set_before_it() {
    let fx = fixture().await;
    let series = fx.engine().load_series(fx.series).unwrap();
    let draft = |title: &str| EpisodeDraft {
        title: title.to_owned(),
        idea: "Mr Lonely finds a second pink phone.".to_owned(),
        tone: String::new(),
        target_duration: TargetDuration::default(),
        cast: vec![series.characters[0].id],
    };

    // Before the change: the factory default (25 dollars).
    let before = fx
        .engine()
        .episode_create(fx.series, draft("Avant"))
        .await
        .unwrap();
    assert_eq!(before.episode.budget_cap, AppSettings::DEFAULT_BUDGET_CAP);

    // The user lowers the default cap in the settings.
    let settings = fx
        .engine()
        .update_settings(|settings| settings.default_budget_cap = UsdMicros::from_dollars(8))
        .unwrap();
    assert_eq!(settings.default_budget_cap, UsdMicros::from_dollars(8));

    // No text service is connected: the episode is created all the same (script_job is an
    // error), and it carries the new cap, on disk too.
    let created = fx
        .engine()
        .episode_create(fx.series, draft("Après"))
        .await
        .unwrap();
    assert!(created.script_job.is_err(), "nothing is connected");
    assert_eq!(created.episode.budget_cap, UsdMicros::from_dollars(8));
    let on_disk = fx
        .engine()
        .load_episode(fx.series, created.episode.id)
        .unwrap();
    assert_eq!(on_disk.budget_cap, UsdMicros::from_dollars(8));
    // The episode created before keeps its own cap: changing the default is not retroactive.
    let earlier = fx
        .engine()
        .load_episode(fx.series, before.episode.id)
        .unwrap();
    assert_eq!(earlier.budget_cap, AppSettings::DEFAULT_BUDGET_CAP);

    // The spending page shows each cap.
    let list = fx.engine().ledger_series(fx.series).await.unwrap();
    let cap_of = |id: EpisodeId| list.iter().find(|line| line.episode_id == id).unwrap().cap;
    assert_eq!(cap_of(created.episode.id), UsdMicros::from_dollars(8));
    assert_eq!(cap_of(before.episode.id), AppSettings::DEFAULT_BUDGET_CAP);
}

#[tokio::test]
async fn a_negative_default_cap_is_refused_and_the_previous_one_stays() {
    let fx = fixture().await;

    let error = fx
        .engine()
        .update_settings(|settings| settings.default_budget_cap = UsdMicros::new(-1))
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(
        fx.engine().settings().default_budget_cap,
        AppSettings::DEFAULT_BUDGET_CAP
    );
}
