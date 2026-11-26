//! Spending commands (US7, contracts/tauri-commands.md « Dépenses »): what an episode cost, step
//! by step and service by service, and how far the estimates were from the real costs; and the
//! spending of every episode of a series.
//!
//! Both are free: they read the ledger and call no service. The figures are the engine's
//! ([`Engine::ledger_episode`], [`Engine::ledger_series`]); the UI shows them and computes
//! nothing but the width of a bar.
//!
//! The engine does not depend on specta, so this module mirrors its types for TypeScript: same
//! fields, same names and therefore the same JSON (a test pins it), and the names of the
//! contract in TypeScript (`LedgerSummary`, `LedgerEntry`, `EpisodeSpend`...). Amounts are
//! [`UsdMicros`] (`number`), dates are ISO-8601 strings.
//!
//! The default cap of the new episodes is not here: it is a setting (`settings_update`,
//! `defaultBudgetCap`).

use std::collections::BTreeMap;

use serde::Serialize;
use specta::Type;
use specta_typescript::Number;
use tauri::State;
use tc_domain::{Capability, EpisodeId, ProviderId, SeriesId, Timestamp, UsdMicros};
use tc_engine::{AppError, Engine};

use crate::error::CommandError;
use crate::state::Shell;

// ------------------------------------------------------------------------------------ commands

/// What an episode cost (FR-024): the total, the detail by step and by service, every line of the
/// ledger and the gap between estimated and real costs. `NotFound` when the series or the
/// episode does not exist.
#[tauri::command]
#[specta::specta]
pub async fn ledger_episode(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<LedgerSummaryDto, CommandError> {
    let engine = shell.engine()?;
    Ok(episode_ledger(&engine, series_id, episode_id).await?)
}

/// The spending page of a series: every episode with what it cost and its cap, oldest first.
/// `NotFound` when the series does not exist.
#[tauri::command]
#[specta::specta]
pub async fn ledger_series(
    shell: State<'_, Shell>,
    series_id: SeriesId,
) -> Result<Vec<EpisodeSpendDto>, CommandError> {
    let engine = shell.engine()?;
    Ok(series_ledger(&engine, series_id).await?)
}

/// The logic of [`ledger_episode`].
///
/// # Errors
///
/// See [`Engine::ledger_episode`].
pub async fn episode_ledger(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<LedgerSummaryDto, AppError> {
    engine
        .ledger_episode(series_id, episode_id)
        .await
        .map(Into::into)
}

/// The logic of [`ledger_series`].
///
/// # Errors
///
/// See [`Engine::ledger_series`].
pub async fn series_ledger(
    engine: &Engine,
    series_id: SeriesId,
) -> Result<Vec<EpisodeSpendDto>, AppError> {
    let list = engine.ledger_series(series_id).await?;
    Ok(list.into_iter().map(Into::into).collect())
}

// ------------------------------------------------------------------------------------- mirrors

/// What a group of ledger rows (a step, a service) cost. In TypeScript it is `LedgerAmounts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "LedgerAmounts", rename_all = "camelCase")]
pub struct LedgerAmountsDto {
    /// Sum of the estimates.
    pub estimated: UsdMicros,
    /// Sum of the real costs, each row counting its estimate when its real cost is unknown.
    pub actual_or_estimated: UsdMicros,
    /// Number of generations.
    pub count: u32,
}

impl From<tc_engine::Amounts> for LedgerAmountsDto {
    fn from(amounts: tc_engine::Amounts) -> Self {
        let tc_engine::Amounts {
            estimated,
            actual_or_estimated,
            count,
        } = amounts;
        Self {
            estimated,
            actual_or_estimated,
            count,
        }
    }
}

/// One line of the ledger of an episode. In TypeScript it is `LedgerEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "LedgerEntry", rename_all = "camelCase")]
pub struct LedgerEntryDto {
    /// The row id: unique, increasing with the order of recording (a key for the list). Far
    /// below 2^53, so a plain `number` in TypeScript.
    #[specta(type = Number)]
    pub id: i64,
    /// When the spending was recorded.
    pub created_at: Timestamp,
    /// The step that was generated.
    pub capability: Capability,
    /// The service that billed.
    pub provider: ProviderId,
    /// The model at that service.
    pub model: String,
    /// The estimated cost.
    pub estimated: UsdMicros,
    /// The real cost, when the service reported it (`null` is unknown, not zero).
    pub actual: Option<UsdMicros>,
}

impl From<tc_engine::LedgerEntryDto> for LedgerEntryDto {
    fn from(entry: tc_engine::LedgerEntryDto) -> Self {
        let tc_engine::LedgerEntryDto {
            id,
            created_at,
            capability,
            provider,
            model,
            estimated,
            actual,
        } = entry;
        Self {
            id,
            created_at,
            capability,
            provider,
            model,
            estimated,
            actual,
        }
    }
}

/// The estimates of the rows that have a real cost, against those real costs. In TypeScript it
/// is `EstimateVsActual`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Type)]
#[serde(rename = "EstimateVsActual", rename_all = "camelCase")]
pub struct EstimateVsActualDto {
    /// Sum of the estimates of the rows whose real cost is known.
    pub estimated_total_for_entries_with_actual: UsdMicros,
    /// Sum of those real costs.
    pub actual_total: UsdMicros,
    /// `actualTotal - estimatedTotalForEntriesWithActual`: positive when it cost more than
    /// estimated.
    pub delta: UsdMicros,
    /// The gap as a percentage of the estimate (`12.5` is 12.5 % more than estimated); `null`
    /// when there is no estimate to compare with.
    pub delta_pct: Option<f64>,
}

impl From<tc_engine::EstimateVsActual> for EstimateVsActualDto {
    fn from(gap: tc_engine::EstimateVsActual) -> Self {
        let tc_engine::EstimateVsActual {
            estimated_total_for_entries_with_actual,
            actual_total,
            delta,
            delta_pct,
        } = gap;
        Self {
            estimated_total_for_entries_with_actual,
            actual_total,
            delta,
            delta_pct,
        }
    }
}

/// What an episode cost (`ledger_episode`). In TypeScript it is `LedgerSummary`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "LedgerSummary", rename_all = "camelCase")]
pub struct LedgerSummaryDto {
    /// Sum of the estimates of every row.
    pub total_estimated: UsdMicros,
    /// What the episode cost: the real cost of each row when known, else its estimate (the
    /// `spent` of the budget).
    pub total_actual_or_estimated: UsdMicros,
    /// The detail by step. A step that cost nothing is absent.
    pub by_capability: BTreeMap<Capability, LedgerAmountsDto>,
    /// The detail by service. A service that cost nothing is absent.
    pub by_provider: BTreeMap<ProviderId, LedgerAmountsDto>,
    /// Every row, oldest first.
    pub entries: Vec<LedgerEntryDto>,
    /// How far the estimates were from the real costs.
    pub estimate_vs_actual: EstimateVsActualDto,
}

impl From<tc_engine::LedgerSummary> for LedgerSummaryDto {
    fn from(summary: tc_engine::LedgerSummary) -> Self {
        let tc_engine::LedgerSummary {
            total_estimated,
            total_actual_or_estimated,
            by_capability,
            by_provider,
            entries,
            estimate_vs_actual,
        } = summary;
        Self {
            total_estimated,
            total_actual_or_estimated,
            by_capability: by_capability
                .into_iter()
                .map(|(step, amounts)| (step, amounts.into()))
                .collect(),
            by_provider: by_provider
                .into_iter()
                .map(|(service, amounts)| (service, amounts.into()))
                .collect(),
            entries: entries.into_iter().map(Into::into).collect(),
            estimate_vs_actual: estimate_vs_actual.into(),
        }
    }
}

/// One episode on the spending page (`ledger_series`). In TypeScript it is `EpisodeSpend`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "EpisodeSpend", rename_all = "camelCase")]
pub struct EpisodeSpendDto {
    /// The episode.
    pub episode_id: EpisodeId,
    /// Its title.
    pub title: String,
    /// What it cost: the real cost of each row when known, else its estimate.
    pub total: UsdMicros,
    /// Its spending cap.
    pub cap: UsdMicros,
}

impl From<tc_engine::EpisodeSpend> for EpisodeSpendDto {
    fn from(spend: tc_engine::EpisodeSpend) -> Self {
        let tc_engine::EpisodeSpend {
            episode_id,
            title,
            total,
            cap,
        } = spend;
        Self {
            episode_id,
            title,
            total,
            cap,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tc_domain::{
        Capability, Character, Episode, EpisodeId, JobId, LanguageTag, ProviderId, Series,
        SeriesId, Timestamp, UsdMicros,
    };
    use tc_engine::{AppErrorKind, Engine, EngineConfig, NullSink};
    use tc_providers::ProviderRegistry;
    use tc_secrets::MemoryStore;
    use tc_store::db::NewLedgerEntry;
    use tc_store::{EpisodeRepo, SeriesRepo};

    use super::*;

    const CAP: UsdMicros = UsdMicros::from_dollars(25);

    fn at(text: &str) -> Timestamp {
        text.parse().expect("timestamp")
    }

    /// An engine over a temporary workspace with one series (and no episode yet).
    struct Env {
        engine: Arc<Engine>,
        series: Series,
        _tmp: tempfile::TempDir,
    }

    impl Env {
        async fn new() -> Self {
            let tmp = tempfile::tempdir().expect("temp dir");
            let engine = Engine::open(EngineConfig {
                workspace_dir: tmp.path().join("workspace"),
                secret_store: Arc::new(MemoryStore::new()),
                registry: ProviderRegistry::new(),
                event_sink: Arc::new(NullSink),
                catalog_override: None,
            })
            .await
            .expect("engine");
            let mut series = Series::new("Mr Lonely Comedy", LanguageTag::default());
            series.characters.push(Character::new(
                "Mr Lonely",
                "A blasé man with a pink phone.",
            ));
            SeriesRepo::new(engine.workspace())
                .create(&series)
                .expect("series");
            Self {
                engine,
                series,
                _tmp: tmp,
            }
        }

        /// An episode of the series with the spending cap `cap`.
        fn episode(&self, title: &str, cap: UsdMicros) -> Episode {
            let cast = self.series.characters.iter().map(|c| c.id).collect();
            let episode = Episode::new(self.series.id, title, "An idea.", cast, cap);
            let handle = SeriesRepo::new(self.engine.workspace())
                .find(self.series.id)
                .expect("series folder");
            EpisodeRepo::new(self.engine.workspace())
                .create(&handle, &episode)
                .expect("episode");
            episode
        }

        /// Appends a row to the ledger of `episode`.
        #[allow(clippy::too_many_arguments)]
        fn spend(
            &self,
            episode: &Episode,
            capability: Capability,
            provider: &str,
            model: &str,
            estimated: i64,
            actual: Option<i64>,
            created_at: &str,
        ) {
            self.engine
                .db()
                .insert_entry(&NewLedgerEntry {
                    job_id: JobId::new(),
                    episode_id: episode.id,
                    series_id: self.series.id,
                    capability,
                    provider: ProviderId::new(provider).expect("provider id"),
                    model: model.to_owned(),
                    estimated: UsdMicros::new(estimated),
                    actual: actual.map(UsdMicros::new),
                    created_at: at(created_at),
                })
                .expect("ledger row");
        }

        /// The generations of an episode that went through the pipeline: the script (real cost
        /// below the estimate), two key images (one real cost), a video (billed above its
        /// estimate).
        fn run_pipeline(&self, episode: &Episode) {
            use Capability::{Image, Text, Video};
            self.spend(
                episode,
                Text,
                "openrouter",
                "llm/script",
                20_000,
                Some(12_300),
                "2026-11-25T10:00:00Z",
            );
            self.spend(
                episode,
                Image,
                "fal",
                "img/one",
                150_000,
                None,
                "2026-11-25T10:05:00Z",
            );
            self.spend(
                episode,
                Image,
                "fal",
                "img/one",
                150_000,
                Some(140_000),
                "2026-11-25T10:06:00Z",
            );
            self.spend(
                episode,
                Video,
                "fal",
                "video/one",
                1_000_000,
                Some(1_200_000),
                "2026-11-25T10:10:00Z",
            );
        }
    }

    // ------------------------------------------------------------------------------- ledger_episode

    #[tokio::test]
    async fn the_episode_ledger_totals_groups_lines_and_gap() {
        let env = Env::new().await;
        let episode = env.episode("Le téléphone rose", CAP);
        env.run_pipeline(&episode);

        let summary = episode_ledger(&env.engine, env.series.id, episode.id)
            .await
            .expect("summary");

        assert_eq!(summary.total_estimated, UsdMicros::new(1_320_000));
        // The actual cost when known, else the estimate: 12_300 + 150_000 + 140_000 + 1_200_000.
        assert_eq!(summary.total_actual_or_estimated, UsdMicros::new(1_502_300));
        // What the budget guard counts for the episode.
        let (_, spent) = env.engine.db().sum_for_episode(episode.id).expect("sum");
        assert_eq!(summary.total_actual_or_estimated, spent);

        assert_eq!(summary.by_capability.len(), 3);
        let images = &summary.by_capability[&Capability::Image];
        assert_eq!(images.estimated, UsdMicros::new(300_000));
        assert_eq!(images.actual_or_estimated, UsdMicros::new(290_000));
        assert_eq!(images.count, 2);
        assert_eq!(
            summary.by_capability[&Capability::Video].actual_or_estimated,
            UsdMicros::new(1_200_000)
        );
        assert!(!summary.by_capability.contains_key(&Capability::Music));

        assert_eq!(summary.by_provider.len(), 2);
        let fal = &summary.by_provider[&ProviderId::new("fal").unwrap()];
        assert_eq!(fal.count, 3);
        assert_eq!(fal.actual_or_estimated, UsdMicros::new(1_490_000));
        // The groups add up to the total.
        let by_provider_sum: i64 = summary
            .by_provider
            .values()
            .map(|amounts| amounts.actual_or_estimated.micros())
            .sum();
        assert_eq!(by_provider_sum, summary.total_actual_or_estimated.micros());

        // Oldest first, with the fields the table shows.
        let steps: Vec<_> = summary.entries.iter().map(|e| e.capability).collect();
        assert_eq!(
            steps,
            [
                Capability::Text,
                Capability::Image,
                Capability::Image,
                Capability::Video
            ]
        );
        let first = &summary.entries[0];
        assert_eq!(first.provider, ProviderId::new("openrouter").unwrap());
        assert_eq!(first.model, "llm/script");
        assert_eq!(first.estimated, UsdMicros::new(20_000));
        assert_eq!(first.actual, Some(UsdMicros::new(12_300)));
        assert_eq!(first.created_at, at("2026-11-25T10:00:00Z"));
        assert_eq!(summary.entries[1].actual, None);

        // Only the rows with a real cost count in the gap: 1_352_300 against 1_170_000.
        let gap = summary.estimate_vs_actual;
        assert_eq!(
            gap.estimated_total_for_entries_with_actual,
            UsdMicros::new(1_170_000)
        );
        assert_eq!(gap.actual_total, UsdMicros::new(1_352_300));
        assert_eq!(gap.delta, UsdMicros::new(182_300));
        let pct = gap.delta_pct.expect("a percentage");
        assert!((pct - 15.581_196_581_196_58).abs() < 1e-9, "{pct}");
    }

    #[tokio::test]
    async fn an_episode_that_cost_nothing_has_an_empty_ledger() {
        let env = Env::new().await;
        let episode = env.episode("Vide", CAP);

        let summary = episode_ledger(&env.engine, env.series.id, episode.id)
            .await
            .expect("summary");

        assert_eq!(summary.total_estimated, UsdMicros::ZERO);
        assert_eq!(summary.total_actual_or_estimated, UsdMicros::ZERO);
        assert!(summary.by_capability.is_empty());
        assert!(summary.by_provider.is_empty());
        assert!(summary.entries.is_empty());
        assert_eq!(summary.estimate_vs_actual.delta, UsdMicros::ZERO);
        assert_eq!(summary.estimate_vs_actual.delta_pct, None);
    }

    #[tokio::test]
    async fn the_ledger_of_another_episode_is_not_mixed_in() {
        let env = Env::new().await;
        let first = env.episode("Premier", CAP);
        let second = env.episode("Second", CAP);
        env.run_pipeline(&first);

        let summary = episode_ledger(&env.engine, env.series.id, second.id)
            .await
            .expect("summary");

        assert!(summary.entries.is_empty());
        assert_eq!(summary.total_actual_or_estimated, UsdMicros::ZERO);
    }

    #[tokio::test]
    async fn the_ledger_of_an_unknown_episode_or_series_is_not_found() {
        let env = Env::new().await;
        let episode = env.episode("Existe", CAP);

        let no_episode = episode_ledger(&env.engine, env.series.id, EpisodeId::new())
            .await
            .expect_err("no such episode");
        assert_eq!(no_episode.kind, AppErrorKind::NotFound);

        let no_series = episode_ledger(&env.engine, SeriesId::new(), episode.id)
            .await
            .expect_err("no such series");
        assert_eq!(no_series.kind, AppErrorKind::NotFound);
    }

    // -------------------------------------------------------------------------------- ledger_series

    #[tokio::test]
    async fn the_series_ledger_lists_every_episode_with_its_total_and_cap() {
        let env = Env::new().await;
        let spent = env.episode("Dépensier", CAP);
        let frugal = env.episode("Sobre", UsdMicros::from_dollars(5));
        env.run_pipeline(&spent);

        let list = series_ledger(&env.engine, env.series.id)
            .await
            .expect("list");

        assert_eq!(list.len(), 2);
        let spent_line = list
            .iter()
            .find(|line| line.episode_id == spent.id)
            .expect("the first episode");
        assert_eq!(spent_line.title, "Dépensier");
        assert_eq!(spent_line.total, UsdMicros::new(1_502_300));
        assert_eq!(spent_line.cap, CAP);
        let frugal_line = list
            .iter()
            .find(|line| line.episode_id == frugal.id)
            .expect("the second episode");
        assert_eq!(frugal_line.total, UsdMicros::ZERO);
        assert_eq!(frugal_line.cap, UsdMicros::from_dollars(5));
    }

    #[tokio::test]
    async fn the_ledger_of_a_series_without_episodes_is_empty() {
        let env = Env::new().await;

        let list = series_ledger(&env.engine, env.series.id)
            .await
            .expect("list");

        assert!(list.is_empty());
    }

    #[tokio::test]
    async fn the_ledger_of_an_unknown_series_is_not_found() {
        let env = Env::new().await;

        let error = series_ledger(&env.engine, SeriesId::new())
            .await
            .expect_err("no such series");

        assert_eq!(error.kind, AppErrorKind::NotFound);
    }

    // ------------------------------------------------------------------------------------- wire

    /// The mirrors have the same JSON as the engine's types: the UI reads what the engine says.
    #[tokio::test]
    async fn the_dtos_serialize_exactly_like_the_engine_types() {
        let env = Env::new().await;
        let episode = env.episode("Le téléphone rose", CAP);
        env.run_pipeline(&episode);

        let engine_summary = env
            .engine
            .ledger_episode(env.series.id, episode.id)
            .await
            .expect("engine summary");
        let engine_list = env
            .engine
            .ledger_series(env.series.id)
            .await
            .expect("engine list");

        let summary = episode_ledger(&env.engine, env.series.id, episode.id)
            .await
            .expect("summary");
        let list = series_ledger(&env.engine, env.series.id)
            .await
            .expect("list");

        assert_eq!(
            serde_json::to_value(&summary).unwrap(),
            serde_json::to_value(&engine_summary).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&list).unwrap(),
            serde_json::to_value(&engine_list).unwrap()
        );
        let json = serde_json::to_value(&summary).unwrap();
        for field in [
            "totalEstimated",
            "totalActualOrEstimated",
            "byCapability",
            "byProvider",
            "entries",
            "estimateVsActual",
        ] {
            assert!(json.get(field).is_some(), "{field} in {json}");
        }
    }
}
