//! `toon estimate <SERIES_ID> <EPISODE_ID>`: what the rest of the episode will cost, step by
//! step. Free: it calls no service.

use std::path::Path;

use serde::Serialize;
use tc_domain::{EpisodeId, EpisodeStage, SeriesId, UsdMicros};
use tc_engine::pipeline::EpisodeEstimate;

use crate::error::CliError;
use crate::output::{Outcome, table, to_json, usd};
use crate::session::open_engine;

/// What `--json` prints: the estimate of the engine, and where it applies.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    series_id: SeriesId,
    episode_id: EpisodeId,
    title: String,
    stage: EpisodeStage,
    #[serde(flatten)]
    estimate: EpisodeEstimate,
    /// `cap - spent - reserved - total`: negative when the episode would go over its cap.
    remaining: UsdMicros,
}

pub async fn run(
    workspace: Option<&Path>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Outcome, CliError> {
    let (engine, _) = open_engine(workspace).await?;
    let episode = engine.load_episode(series_id, episode_id)?;
    let estimate = engine.episode_estimate(series_id, episode_id).await?;
    let remaining = estimate
        .cap
        .saturating_sub(estimate.spent)
        .saturating_sub(estimate.reserved)
        .saturating_sub(estimate.total);

    let mut rows = vec![vec!["STEP".to_owned(), "STILL TO PAY".to_owned()]];
    for (capability, cost) in &estimate.by_capability {
        rows.push(vec![capability.to_string(), usd(*cost)]);
    }
    let mut text = format!("{} (stage {:?})\n", episode.title, episode.stage);
    text.push_str(&table(&rows));
    text.push_str(&format!("total      {}\n", usd(estimate.total)));
    text.push_str(&format!("spent      {}\n", usd(estimate.spent)));
    text.push_str(&format!(
        "held       {} (generations in progress)\n",
        usd(estimate.reserved)
    ));
    text.push_str(&format!("cap        {}\n", usd(estimate.cap)));
    text.push_str(&format!("remaining  {}\n", usd(remaining)));
    if remaining.is_negative() {
        text.push_str("warning: finishing the episode would go over its spending cap\n");
    }

    let report = Report {
        series_id,
        episode_id,
        title: episode.title,
        stage: episode.stage,
        estimate,
        remaining,
    };
    Ok(Outcome::ok(to_json(&report)?, text))
}
