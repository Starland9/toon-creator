//! The spending cap of an episode, enforced by the core (data-model.md §7, constitution III).
//!
//! ```text
//! spent(ep)    = Σ ledger rows of the episode (the actual cost when known, else the estimate)
//! reserved(ep) = Σ estimates of the episode's jobs in queued … downloading and needs_attention
//! refused when    spent + reserved + estimate > cap
//! ```
//!
//! Reaching the cap exactly is allowed; one micro-dollar more is refused. Only an explicit
//! [`Engine::raise_budget`] unblocks an episode.
//!
//! # Using the guard correctly
//!
//! * **Check and reserve under the episode lock.** Two concurrent requests would both read the
//!   same `reserved` and both pass. Whoever inserts the job takes
//!   [`Engine::episode_lock`] before [`Engine::check_or_emit`] and keeps it until the job is
//!   inserted (which is what makes it count as reserved).
//! * **Free actions skip the check** (cache hits, imports): they cost nothing, and the formula
//!   would otherwise refuse them for an episode that is already over its cap.
//! * **Write the ledger row before the job leaves `downloading`.** [`BudgetGuard::usage`] reads
//!   `reserved` first and `spent` second, so a job finishing in between is counted twice (the
//!   check is a little too strict for an instant) and never zero times (which would let money
//!   slip through).
//! * Jobs in `needs_attention` (an ambiguous call that may have been billed) **are** in
//!   `reserved` (decision 2026-11-26): they are not in the ledger until the user resolves them,
//!   and the money must not be spent twice in the meantime.

use std::fmt;

use serde::Serialize;
use tc_domain::{Episode, EpisodeId, SeriesId, UsdMicros, ValidationError};
use tc_store::{Db, DbError};

use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::events::EngineEvent;

/// Money already committed by an episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetUsage {
    /// Ledger total (actual cost when known, else the estimate).
    pub spent: UsdMicros,
    /// Estimates of the jobs in progress (`queued … downloading`).
    pub reserved: UsdMicros,
}

/// A generation that fits under the cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetStatus {
    /// The cap of the episode.
    pub cap: UsdMicros,
    /// Already spent.
    pub spent: UsdMicros,
    /// Committed to jobs in progress.
    pub reserved: UsdMicros,
    /// What the checked generation costs.
    pub estimate: UsdMicros,
    /// What is left under the cap once the generation is paid for (never negative).
    pub remaining: UsdMicros,
}

/// A generation refused by the cap: `spent + reserved + estimate > cap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetExceeded {
    /// The cap of the episode.
    pub cap: UsdMicros,
    /// Already spent.
    pub spent: UsdMicros,
    /// Committed to jobs in progress.
    pub reserved: UsdMicros,
    /// What the refused generation would cost.
    pub estimate: UsdMicros,
}

impl BudgetExceeded {
    /// By how much the cap would be exceeded (at least one micro-dollar).
    #[must_use]
    pub fn missing(&self) -> UsdMicros {
        let total = total_micros(self.spent, self.reserved, self.estimate);
        let over = total - i128::from(self.cap.micros());
        UsdMicros::new(i64::try_from(over).unwrap_or(i64::MAX))
    }
}

impl fmt::Display for BudgetExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "budget exceeded: spent {} + reserved {} + estimate {} is over the cap of {}",
            self.spent, self.reserved, self.estimate, self.cap
        )
    }
}

impl std::error::Error for BudgetExceeded {}

/// Why a budget check did not give a go.
#[derive(Debug, thiserror::Error)]
pub enum BudgetError {
    /// The generation would exceed the cap.
    #[error(transparent)]
    Exceeded(#[from] BudgetExceeded),
    /// The spending could not be read: nothing may be spent blindly, so this refuses too.
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<BudgetExceeded> for AppError {
    fn from(error: BudgetExceeded) -> Self {
        Self::new(
            AppErrorKind::BudgetExceeded,
            error.to_string(),
            "errors.budgetExceeded",
        )
        .with_param("cap", error.cap.micros())
        .with_param("spent", error.spent.micros())
        .with_param("reserved", error.reserved.micros())
        .with_param("estimate", error.estimate.micros())
        .with_param("missing", error.missing().micros())
    }
}

impl From<BudgetError> for AppError {
    fn from(error: BudgetError) -> Self {
        match error {
            BudgetError::Exceeded(exceeded) => exceeded.into(),
            BudgetError::Db(error) => error.into(),
        }
    }
}

/// The sum, computed wide so that no amount can overflow into an allowance. Negative amounts
/// (corrupt data, a bug) count as zero: they never make room.
fn total_micros(spent: UsdMicros, reserved: UsdMicros, estimate: UsdMicros) -> i128 {
    [spent, reserved, estimate]
        .into_iter()
        .map(|amount| i128::from(amount.micros().max(0)))
        .sum()
}

impl BudgetUsage {
    /// The rule: allowed when `spent + reserved + estimate <= cap`.
    ///
    /// # Errors
    ///
    /// [`BudgetExceeded`] with every figure, when the generation does not fit.
    pub fn check(
        self,
        cap: UsdMicros,
        estimate: UsdMicros,
    ) -> Result<BudgetStatus, BudgetExceeded> {
        let clamp = |amount: UsdMicros| amount.max(UsdMicros::ZERO);
        let (spent, reserved, estimate) =
            (clamp(self.spent), clamp(self.reserved), clamp(estimate));
        let total = total_micros(spent, reserved, estimate);
        let cap_micros = i128::from(cap.micros());
        if total > cap_micros {
            return Err(BudgetExceeded {
                cap,
                spent,
                reserved,
                estimate,
            });
        }
        // 0 <= total <= cap <= i64::MAX, so the difference fits.
        let remaining = i64::try_from(cap_micros - total).unwrap_or(i64::MAX);
        Ok(BudgetStatus {
            cap,
            spent,
            reserved,
            estimate,
            remaining: UsdMicros::new(remaining),
        })
    }
}

/// Reads what an episode has spent and reserved, and applies the cap.
pub struct BudgetGuard;

impl BudgetGuard {
    /// `spent(ep)` and `reserved(ep)`. `reserved` is read first (see the module documentation).
    pub fn usage(db: &Db, episode_id: EpisodeId) -> Result<BudgetUsage, DbError> {
        let reserved = db.reserved_for_episode(episode_id)?;
        let (_estimated, spent) = db.sum_for_episode(episode_id)?;
        Ok(BudgetUsage { spent, reserved })
    }

    /// Whether `estimate` fits under the cap of `episode` (`Episode.budget_cap`).
    ///
    /// Pass an episode freshly read from disk: a cap raised a moment ago must be seen.
    ///
    /// # Errors
    ///
    /// [`BudgetError::Exceeded`], or [`BudgetError::Db`] when the spending cannot be read.
    pub fn check(
        db: &Db,
        episode: &Episode,
        estimate: UsdMicros,
    ) -> Result<BudgetStatus, BudgetError> {
        let usage = Self::usage(db, episode.id)?;
        Ok(usage.check(episode.budget_cap, estimate)?)
    }
}

impl Engine {
    /// [`BudgetGuard::check`] that also tells the UI when it refuses: emits
    /// [`EngineEvent::BudgetBlocked`] (`budget://blocked`) and returns the `BudgetExceeded`
    /// [`AppError`] (the UI offers to raise the cap).
    ///
    /// See the module documentation: call it under [`Engine::episode_lock`], and not for free
    /// actions.
    pub async fn check_or_emit(
        &self,
        episode: &Episode,
        estimate: UsdMicros,
    ) -> Result<BudgetStatus, AppError> {
        let episode_id = episode.id;
        let episode = episode.clone();
        let checked = self
            .blocking_db(move |db| Ok(BudgetGuard::check(db, &episode, estimate)))
            .await?;
        match checked {
            Ok(status) => Ok(status),
            Err(BudgetError::Exceeded(exceeded)) => {
                tracing::info!(%exceeded, "generation blocked by the budget cap");
                self.emit(EngineEvent::BudgetBlocked {
                    episode_id,
                    cap: exceeded.cap,
                    spent: exceeded.spent,
                    reserved: exceeded.reserved,
                    estimate: exceeded.estimate,
                });
                Err(exceeded.into())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Raises (or changes) the cap of an episode: the explicit action that unblocks it
    /// (FR-022). Persisted in `episode.json`, announced with `EpisodeUpdated`; returns the
    /// updated episode.
    ///
    /// # Errors
    ///
    /// `Validation` when `new_cap` is negative, `NotFound` for an unknown episode.
    pub async fn raise_budget(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        new_cap: UsdMicros,
    ) -> Result<Episode, AppError> {
        if new_cap.is_negative() {
            return Err(ValidationError::new("budgetCap", "budgetCap.negative")
                .with_param("value", new_cap.micros())
                .into());
        }
        self.with_episode(series_id, episode_id, |_, episode| {
            episode.budget_cap = new_cap;
            Ok(episode.clone())
        })
        .await
    }
}
