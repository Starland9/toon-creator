//! The branding of a series (FR-008c): a watermark logo, an intro (an image or a short video, and
//! an excerpt of an audio file), an end card (the same), and the audio files they draw from.
//!
//! ```text
//! branding/logo.<ext>  branding/intro.<ext>  branding/endcard.<ext>   one file each, replaced
//! branding/audio-01.<ext>  audio-02.<ext> ...                          appended
//! ```
//!
//! [`Engine::branding_import`] brings the files in; [`Engine::branding_update`] changes
//! everything that is not a file (position and opacity of the logo, the excerpts and durations
//! of the intro and the end card) and removes what is not wanted any more. An
//! [`AudioClip`](tc_domain::AudioClip) is checked against the **real duration of its file**
//! (ffprobe), so that an out point past the end is refused here, not at render time.
//!
//! # Duration of the intro and of the end card
//!
//! The audio excerpt gives its length to the segment; without one the segment lasts as long as
//! its video, and an image lasts 3 s (intro) or 2 s (end card). The length of a video is read
//! with ffprobe, in seconds rounded to the millisecond. Without ffprobe the length of a video is
//! unknown: it counts as an image (3 s / 2 s) and a warning is logged, the way an audio file is
//! imported unchecked (the render needs ffmpeg anyway, and `doctor` says so).

use std::collections::HashMap;
use std::io::Read as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tc_domain::{
    AssetPath, AudioClip, Branding, EndCard, Intro, IntroPosition, Logo, LogoPosition, Series,
    SeriesId, ValidationError,
};
use tc_render::probe::{self, FfmpegTools};
use tc_store::{ImportKind, MediaFormat, SeriesHandle, detect_format};

use super::{
    double_option, import_file_blocking, import_numbered_blocking, remove_file_quietly,
    validate_series,
};
use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};

/// Where an imported file goes. Serialized as `"logo" | "intro" | "endCard" | "audio"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BrandingSlot {
    /// The watermark: `branding/logo.<ext>`.
    Logo,
    /// The image or the short video of the intro: `branding/intro.<ext>`.
    Intro,
    /// The image or the short video of the end card: `branding/endcard.<ext>`.
    EndCard,
    /// An audio file the intro and the end card draw excerpts from: `branding/audio-NN.<ext>`.
    Audio,
}

impl BrandingSlot {
    /// The file name (without extension) of a slot that holds one file.
    const fn stem(self) -> Option<&'static str> {
        match self {
            Self::Logo => Some("logo"),
            Self::Intro => Some("intro"),
            Self::EndCard => Some("endcard"),
            Self::Audio => None,
        }
    }
}

/// The settings of the logo. A field that is absent is left alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogoPatch {
    /// Corner of the picture (inside the safe zone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<LogoPosition>,
    /// 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// Width, in percent of the width of the picture (over 0, at most 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_pct: Option<f32>,
}

/// The settings of the intro. A field that is absent is left alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntroPatch {
    /// `Some(Some(clip))` sets the excerpt, `Some(None)` (JSON `null`) removes it. Unless
    /// `duration_s` is given too, the intro then lasts as long as the excerpt (without one: as
    /// long as its video, 3 s for an image).
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio: Option<Option<AudioClip>>,
    /// How long the intro lasts, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f32>,
    /// Where the intro goes in the episode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<IntroPosition>,
}

/// The settings of the end card. A field that is absent is left alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndCardPatch {
    /// `Some(Some(clip))` sets the excerpt, `Some(None)` (JSON `null`) removes it. Unless
    /// `duration_s` is given too, the card then lasts as long as the excerpt (without one: as
    /// long as its video, 2 s for an image).
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio: Option<Option<AudioClip>>,
    /// How long the card lasts, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f32>,
}

/// What `branding_update` may change. The settings need the media (image or video) of their slot
/// to be imported first; everything absent is left alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrandingPatch {
    /// Settings of the logo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<LogoPatch>,
    /// Settings of the intro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<IntroPatch>,
    /// Settings of the end card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_card: Option<EndCardPatch>,
    /// Slots to empty (their file is deleted): `Logo`, `Intro` or `EndCard`. `Audio` is not one:
    /// remove its files with `remove_audio_files`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clear: Vec<BrandingSlot>,
    /// Audio files to delete (refused while the intro or the end card draws from them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_audio_files: Vec<AssetPath>,
}

impl LogoPatch {
    fn apply(&self, logo: &mut Logo) {
        if let Some(position) = self.position {
            logo.position = position;
        }
        if let Some(opacity) = self.opacity {
            logo.opacity = opacity;
        }
        if let Some(width_pct) = self.width_pct {
            logo.width_pct = width_pct;
        }
    }
}

/// The duration an excerpt gives to its intro or card, when it is a real one.
fn excerpt_duration(clip: &AudioClip) -> Option<f32> {
    Some(clip.duration_s()).filter(|duration| *duration > 0.0)
}

impl IntroPatch {
    /// Whether applying this patch needs the length of the video of the intro: its excerpt is
    /// removed and no explicit duration replaces it.
    fn needs_video_length(&self) -> bool {
        matches!(self.audio, Some(None)) && self.duration_s.is_none()
    }

    /// `video_s` is the length of the video of the intro, when it is one and the patch needs it
    /// (see [`Self::needs_video_length`]).
    fn apply(&self, intro: &mut Intro, video_s: Option<f32>) {
        if let Some(audio) = &self.audio {
            intro.audio.clone_from(audio);
            intro.duration_s = match audio.as_ref() {
                None => video_s.unwrap_or(Intro::DEFAULT_DURATION_S),
                Some(clip) => excerpt_duration(clip).unwrap_or(intro.duration_s),
            };
        }
        if let Some(duration_s) = self.duration_s {
            intro.duration_s = duration_s;
        }
        if let Some(position) = self.position {
            intro.position = position;
        }
    }
}

impl EndCardPatch {
    /// Same as [`IntroPatch::needs_video_length`].
    fn needs_video_length(&self) -> bool {
        matches!(self.audio, Some(None)) && self.duration_s.is_none()
    }

    /// `video_s` as in [`IntroPatch::apply`].
    fn apply(&self, card: &mut EndCard, video_s: Option<f32>) {
        if let Some(audio) = &self.audio {
            card.audio.clone_from(audio);
            card.duration_s = match audio.as_ref() {
                None => video_s.unwrap_or(EndCard::DEFAULT_DURATION_S),
                Some(clip) => excerpt_duration(clip).unwrap_or(card.duration_s),
            };
        }
        if let Some(duration_s) = self.duration_s {
            card.duration_s = duration_s;
        }
    }
}

/// Adds `more` to `found`, leaving out what is already reported (same path and code).
fn merge(found: &mut Vec<ValidationError>, more: Vec<ValidationError>) {
    for violation in more {
        if !found
            .iter()
            .any(|known| known.path == violation.path && known.code == violation.code)
        {
            found.push(violation);
        }
    }
}

impl Engine {
    /// `branding_import`: copies a file into `branding/`.
    ///
    /// * `Logo`: a PNG, JPEG or WebP image, stored as `branding/logo.<ext>`.
    /// * `Intro`, `EndCard`: a PNG, JPEG or WebP image, **or** a short MP4, MOV or WebM video
    ///   (at most 500 MiB) with a readable video stream, stored as
    ///   `branding/{intro,endcard}.<ext>`. The kind of the file is told by its magic bytes, not
    ///   by its name.
    ///
    ///   The media **replaces** the previous one of the slot (and its file is deleted), keeping
    ///   the settings of the slot: the audio excerpt, the position of the intro, and the
    ///   duration when there is an excerpt. A first import creates the slot with its defaults
    ///   (logo: top left, 0.85, 18 %; intro: 3 s after the first shot; end card: 2 s). Without
    ///   an excerpt, the duration follows the media: a video gives its own length (in
    ///   milliseconds); an image gives 3 s (intro) or 2 s (end card) when it replaces a video,
    ///   and otherwise leaves the duration the slot has.
    /// * `Audio`: an MP3, WAV or M4A file with a sound track, appended as `branding/audio-NN.<ext>`.
    ///
    /// # Errors
    ///
    /// `NotFound` (series, or the file); `Validation`: `errors.unsupportedMedia` (a format the
    /// slot does not take: a video for the logo, a sound for the intro...), `errors.fileTooLarge`,
    /// `audioFiles.unreadable` (an audio file with no sound), `intro.mediaUnreadable` or
    /// `endCard.mediaUnreadable` (a video file that has no readable video stream, checked with
    /// ffprobe; without ffprobe the file is kept unchecked, with a warning).
    /// Nothing is written, and the previous media is left alone, when the import is refused.
    pub async fn branding_import(
        &self,
        series_id: SeriesId,
        slot: BrandingSlot,
        src: &Path,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        let dir = open.handle.branding_dir();
        let Some(stem) = slot.stem() else {
            let imported = import_numbered_blocking(src, dir, "audio", ImportKind::Audio).await?;
            let stored = async {
                self.check_audio_file(&imported.abs).await?;
                let relative = imported.rel_to(&open.handle.dir).map_err(AppError::from)?;
                open.series
                    .branding
                    .get_or_insert_with(Branding::default)
                    .audio_files
                    .push(relative);
                validate_series(&open.series)?;
                self.save_series(&mut open)
            }
            .await;
            return match stored {
                Ok(()) => Ok(open.series),
                Err(error) => {
                    remove_file_quietly(&imported.abs);
                    Err(error)
                }
            };
        };

        // The new media is first imported next to the old one, checked, then renamed over it: a
        // refused import never touches the old media.
        let kind = match slot {
            BrandingSlot::Intro | BrandingSlot::EndCard => sniff_media_kind(src).await?,
            _ => ImportKind::Image,
        };
        let incoming =
            import_file_blocking(src, dir.clone(), format!("{stem}-incoming"), kind).await?;
        let video_s = if kind == ImportKind::Video {
            match self.check_video_file(slot, &incoming.abs).await {
                Ok(length) => length,
                Err(error) => {
                    remove_file_quietly(&incoming.abs);
                    return Err(error);
                }
            }
        } else {
            None
        };
        let file_name = format!("{stem}.{}", incoming.ext);
        let target = dir.join(&file_name);
        if let Err(error) = std::fs::rename(&incoming.abs, &target) {
            remove_file_quietly(&incoming.abs);
            return Err(AppError::io(&target, &error));
        }
        let relative = AssetPath::new(format!("branding/{file_name}"))
            .map_err(|e| AppError::internal(e.to_string()))?;

        let branding = open.series.branding.get_or_insert_with(Branding::default);
        let previous = match slot {
            BrandingSlot::Logo => {
                replace_media(&mut branding.logo, &relative, Logo::new, |l| &mut l.image)
            }
            BrandingSlot::Intro => {
                let previous = replace_media(
                    &mut branding.intro,
                    &relative,
                    |media| Intro::new(media, None),
                    |i| &mut i.media,
                );
                if let Some(intro) = branding.intro.as_mut() {
                    intro.duration_s = duration_after_import(
                        intro.duration_s,
                        intro.audio.is_some(),
                        previous.as_ref().is_some_and(AssetPath::is_video),
                        &intro.media,
                        video_s,
                        Intro::DEFAULT_DURATION_S,
                    );
                }
                previous
            }
            BrandingSlot::EndCard => {
                let previous = replace_media(
                    &mut branding.end_card,
                    &relative,
                    |media| EndCard::new(media, None),
                    |c| &mut c.media,
                );
                if let Some(card) = branding.end_card.as_mut() {
                    card.duration_s = duration_after_import(
                        card.duration_s,
                        card.audio.is_some(),
                        previous.as_ref().is_some_and(AssetPath::is_video),
                        &card.media,
                        video_s,
                        EndCard::DEFAULT_DURATION_S,
                    );
                }
                previous
            }
            BrandingSlot::Audio => None,
        };
        let saved = validate_series(&open.series).and_then(|()| self.save_series(&mut open));
        let replaced_in_place = previous.as_ref() == Some(&relative);
        if let Err(error) = saved {
            if !replaced_in_place {
                remove_file_quietly(&target);
            }
            return Err(error);
        }
        if let Some(previous) = previous.filter(|previous| *previous != relative) {
            // Another extension: the old file is a leftover now.
            remove_file_quietly(&open.handle.dir.join(previous.as_path()));
        }
        Ok(open.series)
    }

    /// `branding_update`: the settings of the logo, the intro and the end card, the removal of
    /// slots and audio files. Every excerpt is checked against the real duration of its audio
    /// file (when ffprobe is available), and the violations of the whole request are reported
    /// together.
    ///
    /// # Errors
    ///
    /// * `Validation`: a setting of a slot with no media (`logo.imageMissing`...), an excerpt
    ///   of an unknown file (`file.unknown`) or past the end of its file (`outS.exceedsFile`),
    ///   any other out-of-range value, `clear` holding `Audio`;
    /// * `NotFound`: an audio file to remove that is not one of the series;
    /// * `Conflict` (`errors.brandingAudioInUse`): an audio file to remove is still used by the
    ///   intro or the end card.
    ///
    /// Removing the excerpt of an intro or an end card (`audio: null`) brings its duration back
    /// to the length of its video (probed with ffprobe), or to 3 s / 2 s for an image, unless the
    /// same request gives a `duration_s`.
    ///
    /// Nothing is changed when the request is refused.
    pub async fn branding_update(
        &self,
        series_id: SeriesId,
        patch: BrandingPatch,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        let mut branding = open.series.branding.clone().unwrap_or_default();
        let mut violations = Vec::new();
        let mut garbage: Vec<AssetPath> = Vec::new();

        if let Some(settings) = &patch.logo {
            match branding.logo.as_mut() {
                Some(logo) => settings.apply(logo),
                None => violations.push(image_missing("logo")),
            }
        }
        if let Some(settings) = &patch.intro {
            match branding.intro.as_mut() {
                Some(intro) => {
                    let video_s = if settings.needs_video_length() {
                        self.video_length_of(&open.handle, &intro.media).await
                    } else {
                        None
                    };
                    settings.apply(intro, video_s);
                }
                None => violations.push(image_missing("intro")),
            }
        }
        if let Some(settings) = &patch.end_card {
            match branding.end_card.as_mut() {
                Some(card) => {
                    let video_s = if settings.needs_video_length() {
                        self.video_length_of(&open.handle, &card.media).await
                    } else {
                        None
                    };
                    settings.apply(card, video_s);
                }
                None => violations.push(image_missing("endCard")),
            }
        }
        for slot in &patch.clear {
            match slot {
                BrandingSlot::Logo => garbage.extend(branding.logo.take().map(|l| l.image)),
                BrandingSlot::Intro => garbage.extend(branding.intro.take().map(|i| i.media)),
                BrandingSlot::EndCard => {
                    garbage.extend(branding.end_card.take().map(|c| c.media));
                }
                BrandingSlot::Audio => violations.push(
                    ValidationError::new("branding.clear", "clear.invalid")
                        .with_param("slot", "audio"),
                ),
            }
        }
        for file in &patch.remove_audio_files {
            if !branding.audio_files.contains(file) {
                return Err(AppError::not_found(format!("branding audio file {file}")));
            }
            branding.audio_files.retain(|stored| stored != file);
            garbage.push(file.clone());
        }

        // Audio that is still drawn from cannot go (checked on the result, so that one request
        // can detach an excerpt and delete its file).
        let drawn: Vec<&AudioClip> = clips(&branding).into_iter().map(|(_, clip)| clip).collect();
        if let Some(file) = patch
            .remove_audio_files
            .iter()
            .find(|file| drawn.iter().any(|clip| &clip.file == *file))
        {
            return Err(AppError::new(
                AppErrorKind::Conflict,
                format!("{file} is still used by the intro or the end card"),
                "errors.brandingAudioInUse",
            )
            .with_param("file", file.as_str()));
        }

        merge(
            &mut violations,
            self.check_clips(&open.handle, &branding).await?,
        );
        open.series.branding = Some(branding);
        if let Err(structural) = open.series.validate() {
            merge(
                &mut violations,
                structural
                    .into_iter()
                    .filter(|violation| violation.code != "referenceImages.tooFew")
                    .collect(),
            );
        }
        if !violations.is_empty() {
            return Err(violations.into());
        }
        self.save_series(&mut open)?;
        for file in garbage {
            remove_file_quietly(&open.handle.dir.join(file.as_path()));
        }
        Ok(open.series)
    }

    /// The real duration of an audio file of the branding, in seconds.
    ///
    /// # Errors
    ///
    /// `NotFound` when the series does not have this branding audio file; `FfmpegMissing` when
    /// ffprobe is not available; `Io` when the file cannot be read.
    pub async fn branding_audio_duration_s(
        &self,
        series_id: SeriesId,
        file: &AssetPath,
    ) -> Result<f32, AppError> {
        let series = self.load_series(series_id)?;
        let known = series
            .branding
            .as_ref()
            .is_some_and(|branding| branding.audio_files.contains(file));
        if !known {
            return Err(AppError::not_found(format!("branding audio file {file}")));
        }
        let handle = tc_store::SeriesRepo::new(self.workspace()).find(series_id)?;
        let tools = self.require_ffmpeg()?;
        file_duration_s(&tools, &handle.dir.join(file.as_path())).await
    }

    /// Refuses an imported audio file that has no sound (an audio-only MP4 passes the type
    /// check, a video does not have to). Skipped, with a warning, without ffprobe.
    async fn check_audio_file(&self, file: &Path) -> Result<(), AppError> {
        let Ok(tools) = self.require_ffmpeg() else {
            tracing::warn!(file = %file.display(), "ffprobe is not available: the audio file was not checked");
            return Ok(());
        };
        let unreadable = || ValidationError::new("branding.audioFiles", "audioFiles.unreadable");
        match probe::probe(&tools, file).await {
            Ok(info) if info.has_audio && info.meta.duration_s.is_some() => Ok(()),
            Ok(_) | Err(probe::ProbeError::Exec { .. }) => Err(unreadable().into()),
            Err(other) => Err(other.into()),
        }
    }

    /// Refuses an imported video that has no readable video stream (an audio-only MP4 passes
    /// the type check), and returns its length in seconds, rounded to the millisecond. `None`
    /// without ffprobe: the file is then kept unchecked, with a warning.
    async fn check_video_file(
        &self,
        slot: BrandingSlot,
        file: &Path,
    ) -> Result<Option<f32>, AppError> {
        let Ok(tools) = self.require_ffmpeg() else {
            tracing::warn!(file = %file.display(), "ffprobe is not available: the video was not checked");
            return Ok(None);
        };
        let unreadable = || media_unreadable(slot);
        match probe::probe(&tools, file).await {
            Ok(info) => video_length_s(&info)
                .map(Some)
                .ok_or_else(|| unreadable().into()),
            Err(probe::ProbeError::Exec { .. }) => Err(unreadable().into()),
            Err(other) => Err(other.into()),
        }
    }

    /// The length of `media` in seconds (rounded to the millisecond) when it is a video the
    /// probe can read; `None` for an image, and, with a warning, without ffprobe or when the file
    /// cannot be read any more (the duration then falls back to its default).
    async fn video_length_of(&self, handle: &SeriesHandle, media: &AssetPath) -> Option<f32> {
        if !media.is_video() {
            return None;
        }
        let file = handle.dir.join(media.as_path());
        let Ok(tools) = self.require_ffmpeg() else {
            tracing::warn!(file = %file.display(), "ffprobe is not available: the length of the video is unknown");
            return None;
        };
        match probe::probe(&tools, &file).await {
            Ok(info) => {
                let length = video_length_s(&info);
                if length.is_none() {
                    tracing::warn!(file = %file.display(), "the video has no usable length");
                }
                length
            }
            Err(error) => {
                tracing::warn!(file = %file.display(), %error, "the video could not be probed: its length is unknown");
                None
            }
        }
    }

    /// The violations of the excerpts of `branding`: an unknown file, or an out point past the
    /// end of the real file. Without ffprobe only the files are checked (with a warning).
    async fn check_clips(
        &self,
        handle: &SeriesHandle,
        branding: &Branding,
    ) -> Result<Vec<ValidationError>, AppError> {
        let tools = self.require_ffmpeg().ok();
        let mut found = Vec::new();
        let mut durations: HashMap<&AssetPath, f32> = HashMap::new();
        for (base, clip) in clips(branding) {
            if !branding.audio_files.contains(&clip.file) {
                found.push(
                    ValidationError::new(format!("{base}.file"), "file.unknown")
                        .with_param("file", clip.file.as_str()),
                );
                continue;
            }
            let Some(tools) = &tools else {
                tracing::warn!(
                    clip = base,
                    "ffprobe is not available: the excerpt was not checked against its file"
                );
                continue;
            };
            let duration = match durations.get(&clip.file) {
                Some(duration) => *duration,
                None => {
                    let duration =
                        file_duration_s(tools, &handle.dir.join(clip.file.as_path())).await?;
                    durations.insert(&clip.file, duration);
                    duration
                }
            };
            if let Err(violations) = clip.validate_with_file_duration(duration) {
                found.extend(violations.into_iter().map(|mut violation| {
                    violation.path = format!("{base}.{}", violation.path);
                    violation
                }));
            }
        }
        Ok(found)
    }
}

/// The excerpts of the branding with their place in the document.
fn clips(branding: &Branding) -> Vec<(&'static str, &AudioClip)> {
    let mut found = Vec::new();
    if let Some(clip) = branding.intro.as_ref().and_then(|i| i.audio.as_ref()) {
        found.push(("branding.intro.audio", clip));
    }
    if let Some(clip) = branding.end_card.as_ref().and_then(|c| c.audio.as_ref()) {
        found.push(("branding.endCard.audio", clip));
    }
    found
}

fn image_missing(slot: &str) -> ValidationError {
    ValidationError::new(format!("branding.{slot}"), format!("{slot}.imageMissing"))
}

/// Puts `relative` in the slot: replaces the media (image or video) of the existing one (its
/// settings stay) or creates the slot. Returns the media that was replaced.
fn replace_media<T>(
    slot: &mut Option<T>,
    relative: &AssetPath,
    create: impl FnOnce(AssetPath) -> T,
    media_of: impl FnOnce(&mut T) -> &mut AssetPath,
) -> Option<AssetPath> {
    match slot {
        Some(existing) => Some(std::mem::replace(media_of(existing), relative.clone())),
        None => {
            *slot = Some(create(relative.clone()));
            None
        }
    }
}

/// The duration of an intro or an end card whose media has just been replaced.
///
/// * with an audio excerpt, the duration is the user's and stays;
/// * a new video gives its length (`video_s`; `default_s` when it is unknown);
/// * a new image gives `default_s` when it replaces a video (the old duration was the video's),
///   and otherwise leaves the duration the slot had (an image replaced by an image, or a slot
///   that has just been created).
fn duration_after_import(
    current_s: f32,
    has_excerpt: bool,
    replaced_video: bool,
    media: &AssetPath,
    video_s: Option<f32>,
    default_s: f32,
) -> f32 {
    if has_excerpt {
        current_s
    } else if media.is_video() {
        video_s.unwrap_or(default_s)
    } else if replaced_video {
        default_s
    } else {
        current_s
    }
}

/// Which kind of file an intro or an end card is given, from its magic bytes: a video when it is
/// an MP4, MOV or WebM file, an image otherwise (the import then refuses what is not an image).
/// A file that cannot be read is left to the import, which reports why.
async fn sniff_media_kind(src: &Path) -> Result<ImportKind, AppError> {
    /// As many bytes as `tc_store::detect_format` looks at.
    const HEAD_LEN: u64 = 64;
    let src = src.to_owned();
    let head = tokio::task::spawn_blocking(move || {
        let mut head = Vec::new();
        std::fs::File::open(src)
            .and_then(|file| file.take(HEAD_LEN).read_to_end(&mut head))
            .map(|_| head)
    })
    .await?;
    Ok(match head.ok().as_deref().and_then(detect_format) {
        Some(MediaFormat::Mp4 | MediaFormat::Mov | MediaFormat::WebM) => ImportKind::Video,
        _ => ImportKind::Image,
    })
}

/// The length of the video of a probed file, in seconds rounded to the millisecond; `None` when
/// the file has no video stream (cover art does not count) or no positive length.
fn video_length_s(info: &probe::ProbeInfo) -> Option<f32> {
    if !info.has_video {
        return None;
    }
    let seconds = info.meta.duration_s?;
    let rounded = (seconds * 1000.0).round() / 1000.0;
    (rounded.is_finite() && rounded > 0.0).then_some(rounded)
}

/// The violation of a video that cannot be used as the media of `slot`.
fn media_unreadable(slot: BrandingSlot) -> ValidationError {
    match slot {
        BrandingSlot::EndCard => {
            ValidationError::new("branding.endCard.media", "endCard.mediaUnreadable")
        }
        _ => ValidationError::new("branding.intro.media", "intro.mediaUnreadable"),
    }
}

/// The duration of a media file, from ffprobe.
async fn file_duration_s(tools: &FfmpegTools, file: &Path) -> Result<f32, AppError> {
    let info = probe::probe(tools, file).await?;
    info.meta.duration_s.ok_or_else(|| {
        ValidationError::new("branding.audioFiles", "audioFiles.unreadable")
            .with_param("file", file.display())
            .into()
    })
}
