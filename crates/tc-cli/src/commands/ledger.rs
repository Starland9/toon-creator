//! `toon ledger <EPISODE_ID>`: what the episode cost, step by step and service by service, line by
//! line, and how far the estimates were from the real costs. Free: it reads the ledger.

use std::path::Path;

use serde::Serialize;
use tc_domain::{EpisodeId, SeriesId};
use tc_engine::{AppError, Engine, LedgerSummary};
use tc_store::{EpisodeRepo, SeriesRepo};

use crate::error::CliError;
use crate::output::{Outcome, table, to_json, usd};
use crate::session::open_engine;

/// What `--json` prints: the summary of the engine, and the episode it is about.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    series_id: SeriesId,
    episode_id: EpisodeId,
    title: String,
    #[serde(flatten)]
    summary: LedgerSummary,
}

pub async fn run(workspace: Option<&Path>, episode_id: EpisodeId) -> Result<Outcome, CliError> {
    let (engine, _) = open_engine(workspace).await?;
    let series_id = series_of(&engine, episode_id)?;
    let title = engine.load_episode(series_id, episode_id)?.title;
    let summary = engine.ledger_episode(series_id, episode_id).await?;

    let mut text = format!("{title}\n");
    if summary.entries.is_empty() {
        text.push_str("nothing spent yet\n");
    } else {
        let mut rows = vec![vec![
            "WHEN".to_owned(),
            "STEP".to_owned(),
            "SERVICE".to_owned(),
            "MODEL".to_owned(),
            "ESTIMATED".to_owned(),
            "ACTUAL".to_owned(),
        ]];
        for entry in &summary.entries {
            rows.push(vec![
                entry.created_at.to_string(),
                entry.capability.to_string(),
                entry.provider.to_string(),
                entry.model.clone(),
                usd(entry.estimated),
                entry.actual.map_or_else(|| "-".to_owned(), usd),
            ]);
        }
        text.push_str(&table(&rows));
        text.push_str("\nby step\n");
        for (capability, amounts) in &summary.by_capability {
            text.push_str(&format!(
                "  {capability:<8} {} ({} generation(s))\n",
                usd(amounts.actual_or_estimated),
                amounts.count
            ));
        }
        text.push_str("by service\n");
        for (provider, amounts) in &summary.by_provider {
            text.push_str(&format!(
                "  {provider:<10} {} ({} generation(s))\n",
                usd(amounts.actual_or_estimated),
                amounts.count
            ));
        }
        let gap = &summary.estimate_vs_actual;
        if gap.estimated_total_for_entries_with_actual.micros() > 0 {
            let percent = gap
                .delta_pct
                .map_or_else(String::new, |pct| format!(" ({pct:+.1}%)"));
            text.push_str(&format!(
                "estimated {} against actual {}: {}{percent}\n",
                usd(gap.estimated_total_for_entries_with_actual),
                usd(gap.actual_total),
                usd(gap.delta),
            ));
        }
    }
    text.push_str(&format!(
        "total      {} (estimated {})\n",
        usd(summary.total_actual_or_estimated),
        usd(summary.total_estimated)
    ));

    let report = Report {
        series_id,
        episode_id,
        title,
        summary,
    };
    Ok(Outcome::ok(to_json(&report)?, text))
}

/// The series that holds `episode_id`: the command line gives the episode alone.
fn series_of(engine: &Engine, episode_id: EpisodeId) -> Result<SeriesId, AppError> {
    let series_repo = SeriesRepo::new(engine.workspace());
    let episodes = EpisodeRepo::new(engine.workspace());
    for summary in series_repo.list()?.items {
        let handle = series_repo.find(summary.id)?;
        if episodes.find(&handle, episode_id).is_ok() {
            return Ok(summary.id);
        }
    }
    Err(AppError::not_found(format!("episode {episode_id}")))
}
