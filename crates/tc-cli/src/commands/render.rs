//! `toon render <SERIES_ID> <EPISODE_ID> [--preview] [--out FILE]`: assembles and encodes the
//! episode from its active takes. It calls no service (FR-035): only ffmpeg works.
//!
//! The export (the default) writes the video, the cover and the publication text in a new folder
//! `exports/<timestamp>/` of the episode and moves the episode to `Exported`; `--preview` makes
//! the small fast video `render/preview.mp4` and changes nothing else. `--out` also copies the
//! video where the user wants it. Ctrl-C cancels the render: an export is complete or does not
//! exist.

use std::path::{Path, PathBuf};

use serde_json::json;
use tc_domain::{EpisodeId, SeriesId};
use tc_engine::{AppError, Engine, EngineEvent, RenderId};

use crate::error::CliError;
use crate::output::{Outcome, progress};
use crate::session::{RenderEvents, open_engine};

pub async fn run(
    workspace: Option<&Path>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    preview: bool,
    out: Option<&Path>,
) -> Result<Outcome, CliError> {
    let (engine, mut events) = open_engine(workspace).await?;
    let render_id = if preview {
        engine.preview_render(series_id, episode_id).await?
    } else {
        engine.export_render(series_id, episode_id).await?
    };
    let (video, publication) = wait_for(&engine, render_id, &mut events).await?;
    let root = engine.workspace_root();
    let video = root.join(video);
    let publication = publication.map(|path| root.join(path));
    // An export keeps its cover next to the video.
    let cover = video
        .parent()
        .filter(|_| !preview)
        .map(|folder| folder.join("cover.png"));

    let copy = match out {
        Some(target) => Some(copy_video(&video, target).await?),
        None => None,
    };

    let show = |path: &Path| path.display().to_string();
    let mut text = format!(
        "{} written: {}\n",
        if preview { "preview" } else { "export" },
        show(&video)
    );
    if let Some(cover) = &cover {
        text.push_str(&format!("cover: {}\n", show(cover)));
    }
    if let Some(publication) = &publication {
        text.push_str(&format!("publication: {}\n", show(publication)));
    }
    if let Some(copy) = &copy {
        text.push_str(&format!("copied to: {}\n", show(copy)));
    }
    let json = json!({
        "seriesId": series_id,
        "episodeId": episode_id,
        "profile": if preview { "preview" } else { "export" },
        "video": show(&video),
        "cover": cover.as_deref().map(show),
        "publication": publication.as_deref().map(show),
        "out": copy.as_deref().map(show),
    });
    Ok(Outcome::ok(json, text))
}

/// Waits for the end of the render: the path of the video and of `publication.txt` (an export),
/// both relative to the workspace. Ctrl-C asks the render to stop, then waits for it to end.
async fn wait_for(
    engine: &Engine,
    render_id: RenderId,
    events: &mut RenderEvents,
) -> Result<(PathBuf, Option<PathBuf>), CliError> {
    let mut cancelling = false;
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(EngineEvent::RenderDone { render_id: id, output_path, publication_path })
                    if id == render_id =>
                {
                    return Ok((PathBuf::from(output_path), publication_path.map(PathBuf::from)));
                }
                Some(EngineEvent::RenderFailed { render_id: id, error }) if id == render_id => {
                    return Err(error.into());
                }
                Some(_) => {}
                None => {
                    return Err(AppError::internal("the render ended without a result").into());
                }
            },
            _ = tokio::signal::ctrl_c(), if !cancelling => {
                cancelling = true;
                progress("cancelling the render...");
                engine.render_cancel(render_id);
            }
        }
    }
}

/// Copies the video to `target`, creating its folder.
async fn copy_video(video: &Path, target: &Path) -> Result<PathBuf, AppError> {
    if let Some(folder) = target
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
    {
        tokio::fs::create_dir_all(folder)
            .await
            .map_err(|error| AppError::io(folder, &error))?;
    }
    tokio::fs::copy(video, target)
        .await
        .map_err(|error| AppError::io(target, &error))?;
    Ok(std::path::absolute(target).unwrap_or_else(|_| target.to_owned()))
}
