//! The spending summary (US7, FR-024, SC-004): what an episode cost, step by step and service by
//! service, and how far the estimates were from the real costs.
//!
//! * [`Engine::ledger_episode`] is the `ledger_episode` command: the [`LedgerSummary`] of one
//!   episode (total, detail by step and by service, every line, estimated against actual);
//! * [`Engine::ledger_series`] is the list of the spending page: every episode of a series with
//!   its total and its cap ([`EpisodeSpend`]).
//!
//! The default cap that new episodes get is a setting
//! ([`Engine::update_settings`](crate::Engine::update_settings), `defaultBudgetCap`): this module
//! only reads spending, it never changes anything.
//!
//! # How the figures are counted
//!
//! The same rule as the budget guard (data-model.md §7): a ledger row counts for its **actual**
//! cost when the provider reported one, else for its estimate. [`LedgerSummary::total_actual_or_estimated`]
//! is therefore the `spent` of the episode, which the tests check against
//! [`Db::sum_for_episode`](tc_store::Db::sum_for_episode). Every figure of a summary is computed
//! from one read of the rows, so the groups always add up to the totals, even while a generation
//! is being recorded.
//!
//! [`EstimateVsActual`] compares only the rows that have an actual cost, on both sides: an
//! estimate that was never confirmed is not a gap. An actual cost of zero is an actual cost (a
//! free generation), not an unknown one.

use std::collections::BTreeMap;

use serde::Serialize;
use tc_domain::{Capability, EpisodeId, ProviderId, SeriesId, Timestamp, UsdMicros};
use tc_store::db::LedgerEntry;
use tc_store::{EpisodeRepo, SeriesRepo};

use crate::engine::Engine;
use crate::error::AppError;

/// What a group of ledger rows (a step, a service) cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Amounts {
    /// Sum of the estimates.
    pub estimated: UsdMicros,
    /// Sum of the actual costs, each row counting its estimate when its actual cost is unknown.
    pub actual_or_estimated: UsdMicros,
    /// Number of ledger rows (generations).
    pub count: u32,
}

impl Amounts {
    fn add(&mut self, entry: &LedgerEntry) {
        self.estimated = self.estimated + entry.estimated;
        self.actual_or_estimated = self.actual_or_estimated + entry.cost();
        self.count = self.count.saturating_add(1);
    }
}

/// One line of the ledger of an episode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerEntryDto {
    /// The row id: increasing with the order in which the spending was recorded, unique (a key
    /// for the list in the UI).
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
    /// The actual cost, when the service reported it (`None` is unknown, not zero).
    pub actual: Option<UsdMicros>,
}

impl From<LedgerEntry> for LedgerEntryDto {
    fn from(entry: LedgerEntry) -> Self {
        Self {
            id: entry.id,
            created_at: entry.created_at,
            capability: entry.capability,
            provider: entry.provider,
            model: entry.model,
            estimated: entry.estimated,
            actual: entry.actual,
        }
    }
}

/// The estimates of the rows that have an actual cost, against those actual costs (SC-004: the
/// real total stays within 20 % of the estimate).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EstimateVsActual {
    /// Sum of the estimates of the rows whose actual cost is known.
    pub estimated_total_for_entries_with_actual: UsdMicros,
    /// Sum of those actual costs.
    pub actual_total: UsdMicros,
    /// `actual_total - estimated_total_for_entries_with_actual`: positive when the generations
    /// cost more than estimated.
    pub delta: UsdMicros,
    /// The gap as a percentage of the estimate (`12.5` = 12.5 % more than estimated). `None`
    /// when there is no estimate to compare with. For display only.
    pub delta_pct: Option<f64>,
}

/// What an episode cost (`ledger_episode`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerSummary {
    /// Sum of the estimates of every row.
    pub total_estimated: UsdMicros,
    /// What the episode cost: the actual cost of each row when known, else its estimate (the
    /// `spent` of the budget).
    pub total_actual_or_estimated: UsdMicros,
    /// The detail by step. A step that cost nothing is absent.
    pub by_capability: BTreeMap<Capability, Amounts>,
    /// The detail by service. A service that cost nothing is absent.
    pub by_provider: BTreeMap<ProviderId, Amounts>,
    /// Every row, oldest first.
    pub entries: Vec<LedgerEntryDto>,
    /// How far the estimates were from the real costs.
    pub estimate_vs_actual: EstimateVsActual,
}

impl LedgerSummary {
    /// Builds the summary of `rows` (the ledger of one episode).
    fn of(rows: Vec<LedgerEntry>) -> Self {
        let mut total = Amounts::default();
        let mut by_capability: BTreeMap<Capability, Amounts> = BTreeMap::new();
        let mut by_provider: BTreeMap<ProviderId, Amounts> = BTreeMap::new();
        let mut estimated_with_actual = UsdMicros::ZERO;
        let mut actual_total = UsdMicros::ZERO;

        for row in &rows {
            total.add(row);
            by_capability.entry(row.capability).or_default().add(row);
            by_provider
                .entry(row.provider.clone())
                .or_default()
                .add(row);
            if let Some(actual) = row.actual {
                estimated_with_actual = estimated_with_actual + row.estimated;
                actual_total = actual_total + actual;
            }
        }

        Self {
            total_estimated: total.estimated,
            total_actual_or_estimated: total.actual_or_estimated,
            by_capability,
            by_provider,
            entries: rows.into_iter().map(LedgerEntryDto::from).collect(),
            estimate_vs_actual: EstimateVsActual {
                estimated_total_for_entries_with_actual: estimated_with_actual,
                actual_total,
                delta: actual_total - estimated_with_actual,
                delta_pct: percent_gap(estimated_with_actual, actual_total),
            },
        }
    }
}

/// `(actual - estimated) / estimated * 100`; `None` without an estimate (zero or negative).
#[allow(clippy::cast_precision_loss)] // a ratio for display: amounts stay far below 2^53
fn percent_gap(estimated: UsdMicros, actual: UsdMicros) -> Option<f64> {
    (estimated.micros() > 0).then(|| {
        let gap = i128::from(actual.micros()) - i128::from(estimated.micros());
        gap as f64 / estimated.micros() as f64 * 100.0
    })
}

/// One episode on the spending page (`ledger_series`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeSpend {
    /// The episode.
    pub episode_id: EpisodeId,
    /// Its title.
    pub title: String,
    /// What it cost: the actual cost of each row when known, else its estimate.
    pub total: UsdMicros,
    /// Its spending cap.
    pub cap: UsdMicros,
}

impl Engine {
    /// `ledger_episode`: what the episode cost (FR-024, US7 scenario 1). Free: it reads the
    /// ledger and calls no provider.
    ///
    /// # Errors
    ///
    /// `NotFound` when the series or the episode does not exist, `Io` when the ledger cannot be
    /// read.
    pub async fn ledger_episode(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<LedgerSummary, AppError> {
        self.locate_episode(series_id, episode_id)?;
        let rows = self
            .blocking_db(move |db| Ok(db.entries_for_episode(episode_id)?))
            .await?;
        Ok(LedgerSummary::of(rows))
    }

    /// The spending page of a series: every episode with its total and its cap, oldest first. An
    /// episode folder that cannot be read is left out (and logged): one damaged episode never
    /// hides the others.
    ///
    /// # Errors
    ///
    /// `NotFound` when the series does not exist, `Io` when its episodes or the ledger cannot be
    /// read.
    pub async fn ledger_series(&self, series_id: SeriesId) -> Result<Vec<EpisodeSpend>, AppError> {
        let series = SeriesRepo::new(self.workspace()).find(series_id)?;
        let repo = EpisodeRepo::new(self.workspace());
        let listing = repo.list(&series)?;
        for warning in &listing.warnings {
            tracing::warn!(folder = %warning.folder, reason = %warning.message, "unreadable episode folder");
        }
        let mut episodes = Vec::with_capacity(listing.items.len());
        for summary in listing.items {
            // The summary of the list has no cap: read the episode for it.
            match repo.load(&series, &summary.folder) {
                Ok(episode) => episodes.push((summary.id, summary.title, episode.budget_cap)),
                Err(error) => {
                    tracing::warn!(folder = %summary.folder, %error, "unreadable episode");
                }
            }
        }

        self.blocking_db(move |db| {
            episodes
                .into_iter()
                .map(|(episode_id, title, cap)| {
                    let (_, total) = db.sum_for_episode(episode_id)?;
                    Ok(EpisodeSpend {
                        episode_id,
                        title,
                        total,
                        cap,
                    })
                })
                .collect()
        })
        .await
    }
}
