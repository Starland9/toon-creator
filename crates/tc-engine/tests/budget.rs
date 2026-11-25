//! T022: the budget guard (constitution III: the cap is enforced by the core, never only by the
//! UI). Written before the implementation.
//!
//! `spent` = ledger rows of the episode (actual cost when known, else the estimate); `reserved` =
//! estimates of its jobs in `queued … downloading`. A generation is refused when
//! `spent + reserved + estimate > cap`: reaching the cap exactly is allowed, one micro-dollar more
//! is not.

mod common;

use common::{create_series_with_episode, job_row, ledger_row, open_env};
use tc_domain::{EpisodeId, UsdMicros};
use tc_engine::budget::{BudgetError, BudgetExceeded, BudgetGuard, BudgetStatus, BudgetUsage};
use tc_engine::{AppErrorKind, EngineEvent};
use tc_store::db::JobState;

fn usd(micros: i64) -> UsdMicros {
    UsdMicros::new(micros)
}

// ------------------------------------------------------------------- the pure rule (no database)

#[test]
fn spending_exactly_the_cap_is_allowed() {
    let usage = BudgetUsage {
        spent: usd(10_000_000),
        reserved: usd(5_000_000),
    };
    let status = usage.check(usd(25_000_000), usd(10_000_000)).unwrap();
    assert_eq!(
        status,
        BudgetStatus {
            cap: usd(25_000_000),
            spent: usd(10_000_000),
            reserved: usd(5_000_000),
            estimate: usd(10_000_000),
            remaining: UsdMicros::ZERO,
        }
    );
}

#[test]
fn one_micro_dollar_over_the_cap_is_refused_with_all_the_numbers() {
    let usage = BudgetUsage {
        spent: usd(10_000_000),
        reserved: usd(5_000_000),
    };
    let refused = usage
        .check(usd(25_000_000), usd(10_000_001))
        .expect_err("1 micro-dollar over");
    assert_eq!(
        refused,
        BudgetExceeded {
            cap: usd(25_000_000),
            spent: usd(10_000_000),
            reserved: usd(5_000_000),
            estimate: usd(10_000_001),
        }
    );
    assert_eq!(refused.missing(), usd(1));
}

#[test]
fn the_remaining_budget_is_what_is_left_after_the_estimate() {
    let usage = BudgetUsage {
        spent: usd(1_000_000),
        reserved: usd(2_000_000),
    };
    let status = usage.check(usd(10_000_000), usd(3_000_000)).unwrap();
    assert_eq!(status.remaining, usd(4_000_000));
}

#[test]
fn a_zero_cap_allows_only_free_things() {
    let nothing = BudgetUsage::default();
    assert!(nothing.check(UsdMicros::ZERO, UsdMicros::ZERO).is_ok());
    assert!(nothing.check(UsdMicros::ZERO, usd(1)).is_err());
}

#[test]
fn a_negative_cap_refuses_everything_even_a_free_generation() {
    assert!(
        BudgetUsage::default()
            .check(usd(-1), UsdMicros::ZERO)
            .is_err()
    );
}

#[test]
fn an_episode_already_over_its_cap_refuses_everything() {
    // Actual costs can exceed estimates: spent may already be above the cap.
    let usage = BudgetUsage {
        spent: usd(26_000_000),
        reserved: UsdMicros::ZERO,
    };
    let refused = usage.check(usd(25_000_000), usd(1)).expect_err("over");
    assert_eq!(refused.missing(), usd(1_000_001));
}

#[test]
fn huge_amounts_cannot_overflow_into_an_allowance() {
    let usage = BudgetUsage {
        spent: usd(i64::MAX),
        reserved: usd(i64::MAX),
    };
    assert!(usage.check(usd(i64::MAX), usd(i64::MAX)).is_err());
    assert!(
        BudgetUsage::default()
            .check(usd(i64::MAX), usd(i64::MAX))
            .is_ok()
    );
}

#[test]
fn a_negative_estimate_never_creates_room() {
    let usage = BudgetUsage {
        spent: usd(25_000_000),
        reserved: UsdMicros::ZERO,
    };
    assert!(
        usage.check(usd(25_000_000), usd(-5_000_000)).is_ok(),
        "exactly the cap"
    );
    let over = BudgetUsage {
        spent: usd(25_000_001),
        reserved: UsdMicros::ZERO,
    };
    assert!(over.check(usd(25_000_000), usd(-5_000_000)).is_err());
}

// ------------------------------------------------------------------------------ with the database

#[tokio::test]
async fn usage_adds_the_ledger_with_actual_costs_and_the_active_jobs() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(25_000_000));
    let db = env.engine.db();

    // spent: 2.0 (actual, below its 3.0 estimate) + 1.0 (no actual: the estimate counts).
    db.insert_entry(&ledger_row(
        series.id,
        episode.id,
        3_000_000,
        Some(2_000_000),
    ))
    .unwrap();
    db.insert_entry(&ledger_row(series.id, episode.id, 1_000_000, None))
        .unwrap();
    // reserved: every state from queued to downloading counts, and so does `needs_attention` (an
    // ambiguous call may have been billed); the finished states do not.
    for (state, estimate) in [
        (JobState::Queued, 100),
        (JobState::Submitting, 200),
        (JobState::Submitted, 400),
        (JobState::Running, 800),
        (JobState::Downloading, 1_600),
        (JobState::Succeeded, 10_000_000),
        (JobState::Failed, 10_000_000),
        (JobState::Cancelled, 10_000_000),
        (JobState::NeedsAttention, 10_000_000),
    ] {
        db.insert_job(&job_row(series.id, episode.id, state, estimate))
            .unwrap();
    }
    // Another episode's money is never mixed in.
    let other = EpisodeId::new();
    db.insert_entry(&ledger_row(series.id, other, 9_000_000, None))
        .unwrap();
    db.insert_job(&job_row(series.id, other, JobState::Running, 9_000_000))
        .unwrap();

    let usage = BudgetGuard::usage(db, episode.id).unwrap();
    assert_eq!(usage.spent, usd(3_000_000));
    assert_eq!(usage.reserved, usd(10_003_100));
}

#[tokio::test]
async fn check_uses_the_cap_of_the_episode_and_the_boundary_holds_end_to_end() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(10_000_000));
    let db = env.engine.db();
    db.insert_entry(&ledger_row(
        series.id,
        episode.id,
        4_000_000,
        Some(4_000_000),
    ))
    .unwrap();
    db.insert_job(&job_row(
        series.id,
        episode.id,
        JobState::Running,
        3_000_000,
    ))
    .unwrap();

    // 4.0 spent + 3.0 reserved + 3.0 estimate = exactly the 10.0 cap.
    let status = BudgetGuard::check(db, &episode, usd(3_000_000)).unwrap();
    assert_eq!(status.remaining, UsdMicros::ZERO);
    assert_eq!(status.cap, usd(10_000_000));

    let refused = BudgetGuard::check(db, &episode, usd(3_000_001)).expect_err("1 over");
    match refused {
        BudgetError::Exceeded(exceeded) => {
            assert_eq!(exceeded.cap, usd(10_000_000));
            assert_eq!(exceeded.spent, usd(4_000_000));
            assert_eq!(exceeded.reserved, usd(3_000_000));
            assert_eq!(exceeded.estimate, usd(3_000_001));
        }
        other => panic!("expected Exceeded, got {other:?}"),
    }
}

#[tokio::test]
async fn a_finished_job_moves_from_reserved_to_spent_without_changing_the_total() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(10_000_000));
    let db = env.engine.db();
    let job = job_row(series.id, episode.id, JobState::Running, 2_000_000);
    db.insert_job(&job).unwrap();
    let before = BudgetGuard::usage(db, episode.id).unwrap();
    assert_eq!(
        (before.spent, before.reserved),
        (UsdMicros::ZERO, usd(2_000_000))
    );

    // The worker writes the ledger row first, then the job leaves the active states.
    let mut row = ledger_row(series.id, episode.id, 2_000_000, Some(1_800_000));
    row.job_id = job.id;
    db.insert_entry(&row).unwrap();
    db.update_job_state(
        job.id,
        &[JobState::Running],
        JobState::Succeeded,
        &tc_store::db::JobPatch::none(),
    )
    .unwrap();
    let after = BudgetGuard::usage(db, episode.id).unwrap();
    assert_eq!(
        (after.spent, after.reserved),
        (usd(1_800_000), UsdMicros::ZERO)
    );
}

#[tokio::test]
async fn check_or_emit_announces_a_blocked_generation_and_stays_silent_otherwise() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(5_000_000));
    let db = env.engine.db();
    db.insert_entry(&ledger_row(series.id, episode.id, 2_000_000, None))
        .unwrap();
    db.insert_job(&job_row(series.id, episode.id, JobState::Queued, 1_000_000))
        .unwrap();

    let allowed = env
        .engine
        .check_or_emit(&episode, usd(2_000_000))
        .await
        .unwrap();
    assert_eq!(allowed.remaining, UsdMicros::ZERO);
    assert!(
        env.sink.events().is_empty(),
        "nothing is announced when it passes"
    );

    let refused = env
        .engine
        .check_or_emit(&episode, usd(2_000_001))
        .await
        .expect_err("1 micro-dollar over");
    assert_eq!(refused.kind, AppErrorKind::BudgetExceeded);
    assert_eq!(refused.i18n_key, "errors.budgetExceeded");
    assert_eq!(refused.params["cap"], 5_000_000);
    assert_eq!(refused.params["spent"], 2_000_000);
    assert_eq!(refused.params["reserved"], 1_000_000);
    assert_eq!(refused.params["estimate"], 2_000_001);
    assert_eq!(
        env.sink.events(),
        vec![EngineEvent::BudgetBlocked {
            episode_id: episode.id,
            cap: usd(5_000_000),
            spent: usd(2_000_000),
            reserved: usd(1_000_000),
            estimate: usd(2_000_001),
        }]
    );
}

// ------------------------------------------------------------------------------------ raising

#[tokio::test]
async fn raising_the_budget_persists_announces_and_unblocks() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(5_000_000));
    env.engine
        .db()
        .insert_entry(&ledger_row(series.id, episode.id, 5_000_000, None))
        .unwrap();
    assert!(env.engine.check_or_emit(&episode, usd(1)).await.is_err());
    env.sink.take();

    let updated = env
        .engine
        .raise_budget(series.id, episode.id, usd(8_000_000))
        .await
        .unwrap();
    assert_eq!(updated.budget_cap, usd(8_000_000));
    let reloaded = env.engine.load_episode(series.id, episode.id).unwrap();
    assert_eq!(
        reloaded.budget_cap,
        usd(8_000_000),
        "persisted in episode.json"
    );
    assert_eq!(
        env.sink.events(),
        vec![EngineEvent::EpisodeUpdated {
            series_id: series.id,
            episode_id: episode.id
        }]
    );

    // The next check reads the new cap.
    let status = env
        .engine
        .check_or_emit(&reloaded, usd(3_000_000))
        .await
        .unwrap();
    assert_eq!(status.remaining, UsdMicros::ZERO);
    assert!(
        env.engine
            .check_or_emit(&reloaded, usd(3_000_001))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn raising_to_a_negative_cap_is_refused_and_changes_nothing() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(5_000_000));
    let error = env
        .engine
        .raise_budget(series.id, episode.id, usd(-1))
        .await
        .expect_err("negative cap");
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(
        env.engine
            .load_episode(series.id, episode.id)
            .unwrap()
            .budget_cap,
        usd(5_000_000)
    );
    assert!(env.sink.events().is_empty());
}

#[tokio::test]
async fn raising_the_budget_of_an_unknown_episode_is_not_found() {
    let env = open_env().await;
    let (series, _) = create_series_with_episode(&env.engine, usd(5_000_000));
    let error = env
        .engine
        .raise_budget(series.id, EpisodeId::new(), usd(9_000_000))
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn a_cap_of_zero_can_be_set_explicitly() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(5_000_000));
    let updated = env
        .engine
        .raise_budget(series.id, episode.id, UsdMicros::ZERO)
        .await
        .unwrap();
    assert_eq!(updated.budget_cap, UsdMicros::ZERO);
}

#[test]
fn budget_exceeded_converts_to_an_app_error_with_every_amount() {
    let exceeded = BudgetExceeded {
        cap: usd(10),
        spent: usd(6),
        reserved: usd(3),
        estimate: usd(2),
    };
    let error: tc_engine::AppError = exceeded.into();
    assert_eq!(error.kind, AppErrorKind::BudgetExceeded);
    assert_eq!(error.params["cap"], 10);
    assert_eq!(error.params["spent"], 6);
    assert_eq!(error.params["reserved"], 3);
    assert_eq!(error.params["estimate"], 2);
    assert_eq!(error.params["missing"], 1);

    let via_error: tc_engine::AppError = BudgetError::Exceeded(exceeded).into();
    assert_eq!(via_error, error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_checked_and_reserved_under_the_episode_lock_cannot_overshoot() {
    // The pattern the job queue follows: take the episode lock, check, insert the job (which makes
    // it count as reserved), release. Cap 5.0, estimate 2.0 each: exactly two of the six fit.
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, usd(5_000_000));

    let mut tasks = Vec::new();
    for _ in 0..6 {
        let engine = env.engine.clone();
        let (series_id, episode_id) = (series.id, episode.id);
        tasks.push(tokio::spawn(async move {
            let _lock = engine.episode_lock(episode_id).await;
            let fresh = engine.load_episode(series_id, episode_id).unwrap();
            engine.check_or_emit(&fresh, usd(2_000_000)).await?;
            engine
                .db()
                .insert_job(&job_row(series_id, episode_id, JobState::Queued, 2_000_000))
                .unwrap();
            Ok::<(), tc_engine::AppError>(())
        }));
    }
    let mut accepted = 0;
    let mut refused = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(()) => accepted += 1,
            Err(error) => {
                assert_eq!(error.kind, AppErrorKind::BudgetExceeded);
                refused += 1;
            }
        }
    }
    assert_eq!((accepted, refused), (2, 4));
    let usage = BudgetGuard::usage(env.engine.db(), episode.id).unwrap();
    assert_eq!(usage.reserved, usd(4_000_000));
    let blocked = env
        .sink
        .events()
        .into_iter()
        .filter(|event| matches!(event, EngineEvent::BudgetBlocked { .. }))
        .count();
    assert_eq!(blocked, 4);
}
