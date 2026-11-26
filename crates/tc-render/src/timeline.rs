//! The timeline of an episode: a plain, IO-free description of what the final video contains and
//! when (all times in seconds, `f64`).
//!
//! [`build_timeline`] turns a series and an episode into a [`Timeline`]: video segments in order
//! (shots, the optional intro and end card), voice / sound-effect / branding-audio events, the
//! background music bed with the ranges where it is muted, the subtitle chunks and the logo
//! overlay. The ffmpeg renderer and the editing UI both consume it; nothing here touches the
//! disk or runs a process.
//!
//! Paths are relative, as stored in the domain: shot videos, voices, sound effects and the music
//! bed are relative to the **episode** folder, branding media (an image or a short video for the
//! intro and the end card), audio and logo are relative to the **series** folder.
//!
//! Rules (data-model.md §5, research.md §R5):
//! - a shot lasts as long as its trimmed final video (active lip-sync clip, else active video),
//!   but never less than `LEAD_IN + voice + TAIL`; a shorter video is extended (`needs_extend_s`);
//! - the voice is placed `LEAD_IN` seconds after the start of its shot; video audio is stripped;
//! - the intro goes after the first shot (or first, per its `position`), the end card goes last;
//!   both are full video segments (an image, or a short video whose own sound is dropped) whose
//!   duration is the branding one, never the clip's, and during which the music is muted;
//! - subtitles are chunks of `maxWordsPerChunk` words, timed from the voice's word timings (or
//!   spread evenly over the voice when there are none or when the user corrected the text).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tc_domain::{
    AssetPath, AudioClip, EditDecisions, Episode, IntroPosition, Line, LogoPosition, MediaRef,
    Series, SfxCueId, Shot, ShotId, TakeId, TakeKind, WordTiming,
};

/// Everything the renderer and the editing UI need to know about the final video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    /// Video segments, back to back, in playback order.
    pub segments: Vec<Segment>,
    /// The voice lines, in playback order.
    pub voice_events: Vec<VoiceEvent>,
    /// Sound effects, sorted by position.
    pub sfx_events: Vec<SfxEvent>,
    /// Audio of the intro and the end card.
    pub branding_audio_events: Vec<BrandingAudioEvent>,
    /// The background music, if the episode has one.
    pub music: Option<MusicBed>,
    /// Subtitle chunks (empty when subtitles are disabled), in playback order.
    pub subtitles: Vec<SubtitleChunk>,
    /// The logo watermark, if the series has one and the episode enables it.
    pub logo: Option<LogoOverlay>,
    /// Length of the final video: the sum of the segment durations.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub total_duration_s: f64,
}

/// One video segment of the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    /// Start in the final video.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub start_s: f64,
    /// Duration in the final video (a shot extended with `needs_extend_s` included).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub duration_s: f64,
    /// What the segment shows.
    pub kind: SegmentKind,
}

impl Segment {
    /// End in the final video (`start_s + duration_s`).
    #[must_use]
    pub fn end_s(&self) -> f64 {
        self.start_s + self.duration_s
    }
}

/// What a [`Segment`] shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum SegmentKind {
    /// A shot of the script.
    Shot {
        /// The shot.
        shot_id: ShotId,
        /// Its final video (episode folder): the active lip-sync clip, else the active video.
        video: PathBuf,
        /// Where the used part of the video starts (the trim `inS`).
        #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
        source_in_s: f64,
        /// Length of the used part of the video (trimmed), before any extension.
        #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
        source_duration_s: f64,
        /// Seconds the last frame must be held to reach the segment duration (0 = none).
        #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
        needs_extend_s: f64,
        /// The sound of the video is dropped: the voice comes from the voice take.
        strip_audio: bool,
    },
    /// The branding intro: an image or a short video, optionally with audio.
    Intro {
        /// The image or video (series folder).
        media: PathBuf,
        /// `media` is a video (MP4, MOV or WebM): it is cut or held to the segment duration and
        /// its own sound is dropped. `false` for a still image.
        video: bool,
        /// The audio excerpt, if any.
        audio: Option<AudioClipRef>,
    },
    /// The branding end card: an image or a short video, optionally with audio.
    EndCard {
        /// The image or video (series folder).
        media: PathBuf,
        /// `media` is a video (see [`SegmentKind::Intro`]); `false` for a still image.
        video: bool,
        /// The audio excerpt, if any.
        audio: Option<AudioClipRef>,
    },
}

impl SegmentKind {
    /// `true` for the intro and the end card.
    #[must_use]
    pub fn is_branding(&self) -> bool {
        !matches!(self, Self::Shot { .. })
    }
}

/// An excerpt of a branding audio file (series folder).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct AudioClipRef {
    /// The audio file.
    pub file: PathBuf,
    /// Start of the excerpt in the file.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub in_s: f64,
    /// End of the excerpt in the file.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub out_s: f64,
    /// Fade-out length.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub fade_out_s: f64,
}

/// A voice line placed on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct VoiceEvent {
    /// The shot the line belongs to.
    pub shot_id: ShotId,
    /// The voice audio (episode folder).
    pub file: PathBuf,
    /// Position in the final video.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub at_s: f64,
    /// Length of the voice.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub duration_s: f64,
    /// Gain in dB (`voiceVolumeDb`).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub gain_db: f64,
}

/// A sound effect placed on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SfxEvent {
    /// The shot the cue belongs to.
    pub shot_id: ShotId,
    /// The cue.
    pub cue_id: SfxCueId,
    /// The sound (episode folder).
    pub file: PathBuf,
    /// Position in the final video (shot start + cue position).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub at_s: f64,
    /// Gain in dB: the cue's own gain plus `sfxVolumeDb`.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub gain_db: f64,
}

/// The audio of the intro or the end card placed on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct BrandingAudioEvent {
    /// The audio file (series folder).
    pub file: PathBuf,
    /// Position in the final video (start of the intro / end card segment).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub at_s: f64,
    /// Start of the excerpt in the file.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub in_s: f64,
    /// Length played: the excerpt, cut to the segment if the segment is shorter.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub duration_s: f64,
    /// Fade-out length.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub fade_out_s: f64,
}

/// The background music.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct MusicBed {
    /// The music file (episode folder).
    pub file: PathBuf,
    /// Gain in dB.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub gain_db: f64,
    /// Lower the music under the voices.
    pub ducking: bool,
    /// Where in the file the music starts.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub start_offset_s: f64,
    /// `(start, end)` ranges of the final video where the music is silent: the branding segments
    /// (touching ranges are merged).
    #[cfg_attr(
        feature = "specta",
        specta(type = Vec<(specta_typescript::Number, specta_typescript::Number)>)
    )]
    pub mute_ranges: Vec<(f64, f64)>,
}

/// A group of subtitle words shown together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SubtitleChunk {
    /// The shot of the line.
    pub shot_id: ShotId,
    /// Start in the final video (start of the first word).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub start_s: f64,
    /// End in the final video (end of the last word).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub end_s: f64,
    /// The words with their own timing (final video clock).
    pub words: Vec<SubtitleWord>,
}

/// One word of a [`SubtitleChunk`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SubtitleWord {
    /// The word, as displayed.
    pub text: String,
    /// Start in the final video.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub start_s: f64,
    /// End in the final video.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub end_s: f64,
}

/// The logo watermark.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LogoOverlay {
    /// The logo image (series folder).
    pub image: PathBuf,
    /// Corner of the frame.
    pub position: LogoPosition,
    /// Opacity, `0..=1`.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub opacity: f64,
    /// Width as a percentage of the frame width.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub width_pct: f64,
    /// `(start, end)` ranges of the final video where the logo shows: the shot segments (the
    /// full-frame intro and end card are left clean).
    #[cfg_attr(
        feature = "specta",
        specta(type = Vec<(specta_typescript::Number, specta_typescript::Number)>)
    )]
    pub visible_ranges: Vec<(f64, f64)>,
}

/// Why a timeline cannot be built.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum TimelineError {
    /// The episode has no script or an empty one.
    #[error("the episode has no shots")]
    NoShots,
    /// The shot has no active final video (lip-sync clip or video).
    #[error("shot {shot_id} has no active final video")]
    MissingVideo {
        /// The shot.
        shot_id: ShotId,
    },
    /// The duration of the final video is unknown (not probed).
    #[error("the final video of shot {shot_id} has no known duration")]
    MissingVideoDuration {
        /// The shot.
        shot_id: ShotId,
    },
    /// The trim leaves nothing of the video.
    #[error("the trim of shot {shot_id} leaves nothing of its video")]
    InvalidTrim {
        /// The shot.
        shot_id: ShotId,
    },
    /// The shot has a line but no active voice take.
    #[error("shot {shot_id} has a line but no active voice take")]
    MissingVoice {
        /// The shot.
        shot_id: ShotId,
    },
    /// The duration of the voice take is unknown (not probed).
    #[error("the voice take of shot {shot_id} has no known duration")]
    MissingVoiceDuration {
        /// The shot.
        shot_id: ShotId,
    },
    /// A media reference points to a take that is not in the episode.
    #[error("a media reference points to take {take_id}, which is not in the episode")]
    UnknownTake {
        /// The take.
        take_id: TakeId,
    },
}

/// Builds the timeline of `episode` (see the module documentation for the rules).
pub fn build_timeline(series: &Series, episode: &Episode) -> Result<Timeline, TimelineError> {
    let shots = episode.shots();
    if shots.is_empty() {
        return Err(TimelineError::NoShots);
    }
    let edit = &episode.edit;
    let branding = series.branding.as_ref();
    let intro = branding
        .and_then(|b| b.intro.as_ref())
        .filter(|_| edit.branding_enabled.intro);
    let end_card = branding
        .and_then(|b| b.end_card.as_ref())
        .filter(|_| edit.branding_enabled.end_card);
    let logo = branding
        .and_then(|b| b.logo.as_ref())
        .filter(|_| edit.branding_enabled.logo);

    let mut items: Vec<Item<'_>> = shots.iter().map(Item::Shot).collect();
    if let Some(intro) = intro {
        let at = match intro.position {
            IntroPosition::Start => 0,
            IntroPosition::AfterFirstShot => 1,
        };
        items.insert(
            at,
            Item::Branding {
                media: &intro.media,
                audio: intro.audio.as_ref(),
                duration_s: secs(intro.duration_s),
                is_intro: true,
            },
        );
    }
    if let Some(end_card) = end_card {
        items.push(Item::Branding {
            media: &end_card.media,
            audio: end_card.audio.as_ref(),
            duration_s: secs(end_card.duration_s),
            is_intro: false,
        });
    }

    let mut out = Timeline {
        segments: Vec::with_capacity(items.len()),
        voice_events: Vec::new(),
        sfx_events: Vec::new(),
        branding_audio_events: Vec::new(),
        music: None,
        subtitles: Vec::new(),
        logo: None,
        total_duration_s: 0.0,
    };
    let mut cursor = 0.0_f64;
    let mut branding_ranges = Vec::new();
    let mut shot_ranges = Vec::new();
    for item in items {
        let start_s = cursor;
        match item {
            Item::Shot(shot) => {
                let planned = plan_shot(shot)?;
                cursor += planned.duration_s;
                out.segments.push(Segment {
                    start_s,
                    duration_s: planned.duration_s,
                    kind: SegmentKind::Shot {
                        shot_id: shot.id,
                        video: planned.video,
                        source_in_s: planned.source_in_s,
                        source_duration_s: planned.source_duration_s,
                        needs_extend_s: planned.needs_extend_s,
                        strip_audio: true,
                    },
                });
                shot_ranges.push((start_s, cursor));
                add_shot_events(
                    &mut out,
                    episode,
                    shot,
                    start_s,
                    planned.duration_s,
                    planned.voice,
                )?;
            }
            Item::Branding {
                media,
                audio,
                duration_s,
                is_intro,
            } => {
                cursor += duration_s;
                let audio_ref = audio.map(audio_clip_ref);
                if let Some(clip) = audio {
                    let in_s = secs(clip.in_s);
                    out.branding_audio_events.push(BrandingAudioEvent {
                        file: clip.file.as_path().to_path_buf(),
                        at_s: start_s,
                        in_s,
                        duration_s: round6(secs(clip.duration_s()).min(duration_s)),
                        fade_out_s: secs(clip.fade_out_s),
                    });
                }
                let video = media.is_video();
                let media = media.as_path().to_path_buf();
                let kind = if is_intro {
                    SegmentKind::Intro {
                        media,
                        video,
                        audio: audio_ref,
                    }
                } else {
                    SegmentKind::EndCard {
                        media,
                        video,
                        audio: audio_ref,
                    }
                };
                out.segments.push(Segment {
                    start_s,
                    duration_s,
                    kind,
                });
                branding_ranges.push((start_s, cursor));
            }
        }
    }
    out.total_duration_s = cursor;
    out.sfx_events.sort_by(|a, b| a.at_s.total_cmp(&b.at_s));

    if let Some(track) = &edit.music {
        out.music = Some(MusicBed {
            file: resolve_media(episode, &track.media)?,
            gain_db: secs(track.volume_db),
            ducking: track.ducking,
            start_offset_s: secs(track.start_offset_s),
            mute_ranges: merge_ranges(branding_ranges),
        });
    }
    if let Some(logo) = logo {
        out.logo = Some(LogoOverlay {
            image: logo.image.as_path().to_path_buf(),
            position: logo.position,
            opacity: secs(logo.opacity),
            width_pct: secs(logo.width_pct),
            visible_ranges: merge_ranges(shot_ranges),
        });
    }
    Ok(out)
}

/// What goes on the timeline, in order.
enum Item<'a> {
    Shot(&'a Shot),
    Branding {
        media: &'a AssetPath,
        audio: Option<&'a AudioClip>,
        duration_s: f64,
        is_intro: bool,
    },
}

/// Durations of a shot worked out from its takes.
struct ShotPlan<'a> {
    video: PathBuf,
    source_in_s: f64,
    source_duration_s: f64,
    needs_extend_s: f64,
    duration_s: f64,
    voice: Option<VoicePlan<'a>>,
}

struct VoicePlan<'a> {
    file: PathBuf,
    duration_s: f64,
    line: &'a Line,
    word_timings: Option<&'a [WordTiming]>,
}

fn plan_shot(shot: &Shot) -> Result<ShotPlan<'_>, TimelineError> {
    let shot_id = shot.id;
    let take = shot
        .active_final_video()
        .ok_or(TimelineError::MissingVideo { shot_id })?;
    let video_duration_s = positive_secs(take.media.duration_s)
        .ok_or(TimelineError::MissingVideoDuration { shot_id })?;

    let source_in_s = secs(shot.trim.in_s).max(0.0);
    let source_end_s = shot
        .trim
        .out_s
        .map_or(video_duration_s, |out| secs(out).min(video_duration_s));
    let source_duration_s = round6(source_end_s - source_in_s);
    if source_duration_s <= 0.0 {
        return Err(TimelineError::InvalidTrim { shot_id });
    }

    let voice = match &shot.line {
        Some(line) => {
            let voice_take = shot
                .active_take(TakeKind::Voice)
                .ok_or(TimelineError::MissingVoice { shot_id })?;
            let duration_s = positive_secs(voice_take.media.duration_s)
                .ok_or(TimelineError::MissingVoiceDuration { shot_id })?;
            Some(VoicePlan {
                file: voice_take.file.as_path().to_path_buf(),
                duration_s,
                line,
                word_timings: voice_take.media.word_timings.as_deref(),
            })
        }
        None => None,
    };

    let required_s = voice
        .as_ref()
        .map(|v| lead_in_s() + v.duration_s + tail_s());
    let (duration_s, needs_extend_s) = match required_s.map(round6) {
        Some(required) if required > source_duration_s => {
            (required, round6(required - source_duration_s))
        }
        _ => (source_duration_s, 0.0),
    };
    Ok(ShotPlan {
        video: take.file.as_path().to_path_buf(),
        source_in_s,
        source_duration_s,
        needs_extend_s,
        duration_s,
        voice,
    })
}

/// Voice, sound-effect and subtitle events of a shot that starts at `start_s` and lasts
/// `duration_s` in the final video.
fn add_shot_events(
    out: &mut Timeline,
    episode: &Episode,
    shot: &Shot,
    start_s: f64,
    duration_s: f64,
    voice: Option<VoicePlan<'_>>,
) -> Result<(), TimelineError> {
    let edit = &episode.edit;

    if let Some(voice) = voice {
        let at_s = round6(start_s + lead_in_s());
        out.voice_events.push(VoiceEvent {
            shot_id: shot.id,
            file: voice.file.clone(),
            at_s,
            duration_s: voice.duration_s,
            gain_db: secs(edit.voice_volume_db),
        });
        if edit.subtitles.enabled {
            let words = subtitle_words(shot.id, &voice, edit, at_s);
            let per_chunk = usize::from(edit.subtitles.max_words_per_chunk).max(1);
            out.subtitles
                .extend(words.chunks(per_chunk).map(|chunk| SubtitleChunk {
                    shot_id: shot.id,
                    start_s: chunk[0].start_s,
                    end_s: chunk[chunk.len() - 1].end_s,
                    words: chunk.to_vec(),
                }));
        }
    }

    for cue in &shot.sfx {
        let at_in_shot = secs(cue.at_s).max(0.0);
        if at_in_shot >= duration_s {
            continue;
        }
        out.sfx_events.push(SfxEvent {
            shot_id: shot.id,
            cue_id: cue.id,
            file: resolve_media(episode, &cue.asset)?,
            at_s: round6(start_s + at_in_shot),
            gain_db: round6(secs(cue.volume_db) + secs(edit.sfx_volume_db)),
        });
    }
    Ok(())
}

/// The words of a line with their timing on the final-video clock (`voice_at_s` is where the
/// voice starts): the corrected text of the shot spread evenly, else the voice's word timings,
/// else the line text spread evenly.
fn subtitle_words(
    shot_id: ShotId,
    voice: &VoicePlan<'_>,
    edit: &EditDecisions,
    voice_at_s: f64,
) -> Vec<SubtitleWord> {
    if let Some(text) = edit.subtitles.overrides.get(&shot_id) {
        return spread(text, voice.duration_s, voice_at_s);
    }
    match voice.word_timings {
        Some(timings) if !timings.is_empty() => timings
            .iter()
            .filter(|t| !t.word.trim().is_empty())
            .map(|t| SubtitleWord {
                text: t.word.trim().to_owned(),
                start_s: round6(voice_at_s + secs(t.start_s)),
                end_s: round6(voice_at_s + secs(t.end_s)),
            })
            .collect(),
        _ => spread(&voice.line.text, voice.duration_s, voice_at_s),
    }
}

/// The words of `text` spread evenly over `duration_s` seconds starting at `at_s`.
#[allow(clippy::cast_precision_loss)]
fn spread(text: &str, duration_s: f64, at_s: f64) -> Vec<SubtitleWord> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let n = words.len() as f64;
    words
        .iter()
        .enumerate()
        .map(|(i, word)| SubtitleWord {
            text: (*word).to_owned(),
            start_s: round6(at_s + duration_s * i as f64 / n),
            end_s: round6(at_s + duration_s * (i + 1) as f64 / n),
        })
        .collect()
}

fn audio_clip_ref(clip: &AudioClip) -> AudioClipRef {
    AudioClipRef {
        file: clip.file.as_path().to_path_buf(),
        in_s: secs(clip.in_s),
        out_s: secs(clip.out_s),
        fade_out_s: secs(clip.fade_out_s),
    }
}

/// The file of a media reference, relative to the episode folder.
fn resolve_media(episode: &Episode, media: &MediaRef) -> Result<PathBuf, TimelineError> {
    match media {
        MediaRef::Asset { path } => Ok(path.as_path().to_path_buf()),
        MediaRef::Take { take_id } => episode
            .find_take(*take_id)
            .map(|(_, take)| take.file.as_path().to_path_buf())
            .ok_or(TimelineError::UnknownTake { take_id: *take_id }),
    }
}

/// Merges ranges that touch or overlap (the input is in playback order).
fn merge_ranges(ranges: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

fn lead_in_s() -> f64 {
    secs(Line::LEAD_IN_S)
}

fn tail_s() -> f64 {
    secs(Line::TAIL_S)
}

/// `f32` seconds from the domain as `f64`, rounded to the microsecond so that `0.35_f32` is
/// `0.35` and sums of such values stay tidy.
fn secs(value: f32) -> f64 {
    round6(f64::from(value))
}

fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// `Some(seconds)` when the duration is known, finite and positive.
fn positive_secs(value: Option<f32>) -> Option<f64> {
    value.map(secs).filter(|d| d.is_finite() && *d > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_domain::{Branding, LanguageTag};
    use tc_domain::{
        CharacterId, EndCard, Framing, Intro, JobId, Logo, MusicTrack, Script, SfxCue, Take,
        TakeOrigin, Trim, UsdMicros,
    };

    // --- fixtures ---------------------------------------------------------------------------

    fn path(s: &str) -> AssetPath {
        AssetPath::new(s).unwrap()
    }

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    fn take(kind: TakeKind, file: &str, duration_s: Option<f32>) -> Take {
        let mut t = Take::new(
            kind,
            path(file),
            TakeOrigin::Generated {
                job_id: JobId::new(),
            },
        );
        t.media.duration_s = duration_s;
        t
    }

    /// A shot whose active video lasts `video_s` seconds, with no line.
    fn shot(video_s: f32) -> Shot {
        let mut s = Shot::new("a scene", Framing::Medium);
        let v = take(
            TakeKind::Video,
            &format!("takes/{}/video.mp4", s.id),
            Some(video_s),
        );
        s.active.video = Some(v.id);
        s.takes.video.push(v);
        s
    }

    /// Gives `shot` a line and an active voice of `voice_s` seconds.
    fn speak(shot: &mut Shot, text: &str, voice_s: f32, timings: Option<Vec<WordTiming>>) {
        shot.line = Some(Line::new(CharacterId::new(), text, "neutral"));
        let mut v = take(
            TakeKind::Voice,
            &format!("takes/{}/voice.mp3", shot.id),
            Some(voice_s),
        );
        v.media.word_timings = timings;
        shot.active.voice = Some(v.id);
        shot.takes.voice.push(v);
    }

    fn timings(words: &[(&str, f32, f32)]) -> Vec<WordTiming> {
        words
            .iter()
            .map(|(w, s, e)| WordTiming {
                word: (*w).to_owned(),
                start_s: *s,
                end_s: *e,
            })
            .collect()
    }

    fn episode_of(series: &Series, shots: Vec<Shot>) -> Episode {
        let mut e = Episode::new(
            series.id,
            "Title",
            "Idea",
            vec![CharacterId::new()],
            UsdMicros::ZERO,
        );
        e.script = Some(Script { shots });
        e
    }

    fn plain_series() -> Series {
        Series::new("Series", LanguageTag::default())
    }

    /// A series with a logo, an intro (3 s, after the first shot) and an end card (2 s).
    fn branded_series() -> Series {
        let mut s = plain_series();
        s.branding = Some(Branding {
            logo: Some(Logo::new(path("branding/logo.png"))),
            intro: Some(Intro::new(path("branding/intro.png"), None)),
            end_card: Some(EndCard::new(path("branding/endcard.png"), None)),
            audio_files: vec![],
        });
        s
    }

    fn intro_mut(series: &mut Series) -> &mut Intro {
        series
            .branding
            .as_mut()
            .unwrap()
            .intro
            .as_mut()
            .expect("intro")
    }

    fn kinds(t: &Timeline) -> Vec<&'static str> {
        t.segments
            .iter()
            .map(|s| match s.kind {
                SegmentKind::Shot { .. } => "shot",
                SegmentKind::Intro { .. } => "intro",
                SegmentKind::EndCard { .. } => "end",
            })
            .collect()
    }

    fn shot_fields(seg: &Segment) -> (&PathBuf, f64, f64, f64) {
        match &seg.kind {
            SegmentKind::Shot {
                video,
                source_in_s,
                source_duration_s,
                needs_extend_s,
                ..
            } => (video, *source_in_s, *source_duration_s, *needs_extend_s),
            other => panic!("not a shot: {other:?}"),
        }
    }

    fn words_of(chunk: &SubtitleChunk) -> Vec<&str> {
        chunk.words.iter().map(|w| w.text.as_str()).collect()
    }

    // --- segments ---------------------------------------------------------------------------

    #[test]
    fn total_duration_is_the_sum_of_the_segments() {
        let series = branded_series();
        let ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(kinds(&t), ["shot", "intro", "shot", "end"]);
        let sum: f64 = t.segments.iter().map(|s| s.duration_s).sum();
        assert_eq!(t.total_duration_s, sum);
        approx(t.total_duration_s, 14.0);
        // Segments are back to back from 0.
        approx(t.segments[0].start_s, 0.0);
        for pair in t.segments.windows(2) {
            approx(pair[0].end_s(), pair[1].start_s);
        }
        approx(t.segments[1].duration_s, 3.0);
        approx(t.segments[3].duration_s, 2.0);
    }

    #[test]
    fn intro_goes_after_the_first_shot_by_default() {
        let series = branded_series();
        let ep = episode_of(&series, vec![shot(4.0), shot(5.0), shot(6.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(kinds(&t), ["shot", "intro", "shot", "shot", "end"]);
        approx(t.segments[1].start_s, 4.0);
    }

    #[test]
    fn intro_can_go_first() {
        let mut series = branded_series();
        intro_mut(&mut series).position = IntroPosition::Start;
        let ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(kinds(&t), ["intro", "shot", "shot", "end"]);
        approx(t.segments[1].start_s, 3.0);
    }

    #[test]
    fn intro_after_the_only_shot_precedes_the_end_card() {
        let series = branded_series();
        let ep = episode_of(&series, vec![shot(4.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(kinds(&t), ["shot", "intro", "end"]);
    }

    #[test]
    fn branding_segments_carry_their_media_and_audio() {
        let mut series = branded_series();
        let clip = AudioClip::new(path("branding/audio-01.mp3"), 1.0, 3.5);
        let branding = series.branding.as_mut().unwrap();
        branding.intro = Some(Intro::new(path("branding/intro.png"), Some(clip)));
        let ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        // The intro lasts as long as its excerpt.
        approx(t.segments[1].duration_s, 2.5);
        let SegmentKind::Intro {
            media,
            video,
            audio,
        } = &t.segments[1].kind
        else {
            panic!("intro expected");
        };
        assert_eq!(media, &PathBuf::from("branding/intro.png"));
        assert!(!video, "a PNG is a still image");
        let audio = audio.as_ref().expect("audio");
        assert_eq!(audio.file, PathBuf::from("branding/audio-01.mp3"));
        approx(audio.in_s, 1.0);
        approx(audio.out_s, 3.5);
        approx(audio.fade_out_s, 0.3);
        let SegmentKind::EndCard {
            media,
            video,
            audio,
        } = &t.segments[3].kind
        else {
            panic!("end card expected");
        };
        assert_eq!(media, &PathBuf::from("branding/endcard.png"));
        assert!(!video, "a PNG is a still image");
        assert!(audio.is_none());
        // The branding audio is placed at the start of its segment.
        assert_eq!(t.branding_audio_events.len(), 1);
        let event = &t.branding_audio_events[0];
        assert_eq!(event.file, PathBuf::from("branding/audio-01.mp3"));
        approx(event.at_s, 4.0);
        approx(event.in_s, 1.0);
        approx(event.duration_s, 2.5);
        approx(event.fade_out_s, 0.3);
    }

    #[test]
    fn a_video_intro_and_end_card_say_they_are_videos() {
        let mut series = branded_series();
        let branding = series.branding.as_mut().unwrap();
        branding.intro = Some(Intro::new(path("branding/intro.mp4"), None));
        branding.end_card = Some(EndCard::new(path("branding/endcard.WebM"), None));
        let ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        // Their duration is the branding one (3 s without audio, 2 s for the end card), never
        // the length of the clip.
        approx(t.segments[1].duration_s, 3.0);
        match &t.segments[1].kind {
            SegmentKind::Intro { media, video, .. } => {
                assert_eq!(media, &PathBuf::from("branding/intro.mp4"));
                assert!(video);
            }
            other => panic!("intro expected: {other:?}"),
        }
        approx(t.segments[3].duration_s, 2.0);
        match &t.segments[3].kind {
            SegmentKind::EndCard { media, video, .. } => {
                assert_eq!(media, &PathBuf::from("branding/endcard.WebM"));
                assert!(video);
            }
            other => panic!("end card expected: {other:?}"),
        }
        // A video adds no audio of its own to the timeline.
        assert!(t.branding_audio_events.is_empty());
    }

    #[test]
    fn a_video_segment_serializes_with_a_media_and_a_video_flag() {
        let mut series = branded_series();
        series.branding.as_mut().unwrap().intro =
            Some(Intro::new(path("branding/intro.mov"), None));
        let ep = episode_of(&series, vec![shot(4.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        let json = serde_json::to_value(&t.segments[1].kind).unwrap();
        assert_eq!(json["kind"], "Intro");
        assert_eq!(json["media"], "branding/intro.mov");
        assert_eq!(json["video"], true);
        assert!(json.get("image").is_none());
    }

    #[test]
    fn branding_audio_is_cut_to_a_shorter_segment() {
        let mut series = branded_series();
        let clip = AudioClip::new(path("branding/audio-01.mp3"), 0.0, 6.0);
        let intro = intro_mut(&mut series);
        intro.audio = Some(clip);
        intro.duration_s = 2.0;
        let ep = episode_of(&series, vec![shot(4.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        approx(t.segments[1].duration_s, 2.0);
        approx(t.branding_audio_events[0].duration_s, 2.0);
    }

    #[test]
    fn branding_disabled_per_episode_removes_it() {
        let series = branded_series();
        let mut ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        ep.edit.branding_enabled.intro = false;
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(kinds(&t), ["shot", "shot", "end"]);
        assert!(t.logo.is_some());

        ep.edit.branding_enabled.end_card = false;
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(kinds(&t), ["shot", "shot"]);

        ep.edit.branding_enabled.logo = false;
        let t = build_timeline(&series, &ep).unwrap();
        assert!(t.logo.is_none());
        approx(t.total_duration_s, 9.0);
    }

    #[test]
    fn a_series_without_branding_gets_plain_shots() {
        let series = plain_series();
        let ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(kinds(&t), ["shot", "shot"]);
        assert!(t.logo.is_none());
        assert!(t.branding_audio_events.is_empty());
        approx(t.total_duration_s, 9.0);
    }

    #[test]
    fn an_episode_without_shots_is_an_error() {
        let series = plain_series();
        let mut ep = episode_of(&series, vec![]);
        assert_eq!(build_timeline(&series, &ep), Err(TimelineError::NoShots));
        ep.script = None;
        assert_eq!(build_timeline(&series, &ep), Err(TimelineError::NoShots));
    }

    // --- shot videos ------------------------------------------------------------------------

    #[test]
    fn a_shot_segment_describes_its_video() {
        let series = plain_series();
        let s = shot(4.5);
        let id = s.id;
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        let SegmentKind::Shot {
            shot_id,
            video,
            source_in_s,
            source_duration_s,
            needs_extend_s,
            strip_audio,
        } = &t.segments[0].kind
        else {
            panic!("shot expected");
        };
        assert_eq!(*shot_id, id);
        assert_eq!(video, &PathBuf::from(format!("takes/{id}/video.mp4")));
        approx(*source_in_s, 0.0);
        approx(*source_duration_s, 4.5);
        approx(*needs_extend_s, 0.0);
        assert!(*strip_audio);
        approx(t.segments[0].duration_s, 4.5);
    }

    #[test]
    fn the_lipsync_clip_wins_over_the_silent_video() {
        let series = plain_series();
        let mut s = shot(4.0);
        let lipsync = take(TakeKind::LipSync, "takes/x/lipsync.mp4", Some(6.0));
        s.active.lipsync = Some(lipsync.id);
        s.takes.lipsync.push(lipsync);
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        let (video, _, source_duration, _) = shot_fields(&t.segments[0]);
        assert_eq!(video, &PathBuf::from("takes/x/lipsync.mp4"));
        approx(source_duration, 6.0);
    }

    #[test]
    fn a_shot_without_final_video_is_an_error() {
        let series = plain_series();
        let ok = shot(4.0);
        let bare = Shot::new("no video", Framing::Wide);
        let id = bare.id;
        let ep = episode_of(&series, vec![ok, bare]);
        assert_eq!(
            build_timeline(&series, &ep),
            Err(TimelineError::MissingVideo { shot_id: id })
        );
    }

    #[test]
    fn a_video_without_duration_is_an_error() {
        let series = plain_series();
        let mut s = shot(4.0);
        s.takes.video[0].media.duration_s = None;
        let id = s.id;
        let ep = episode_of(&series, vec![s]);
        assert_eq!(
            build_timeline(&series, &ep),
            Err(TimelineError::MissingVideoDuration { shot_id: id })
        );
    }

    #[test]
    fn the_trim_is_applied() {
        let series = plain_series();
        let mut s = shot(10.0);
        s.trim = Trim {
            in_s: 2.0,
            out_s: Some(6.5),
        };
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        let (_, source_in, source_duration, extend) = shot_fields(&t.segments[0]);
        approx(source_in, 2.0);
        approx(source_duration, 4.5);
        approx(extend, 0.0);
        approx(t.segments[0].duration_s, 4.5);
    }

    #[test]
    fn a_trim_end_past_the_video_is_clamped() {
        let series = plain_series();
        let mut s = shot(10.0);
        s.trim = Trim {
            in_s: 2.0,
            out_s: Some(20.0),
        };
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        approx(shot_fields(&t.segments[0]).2, 8.0);
    }

    #[test]
    fn a_trim_that_leaves_nothing_is_an_error() {
        let series = plain_series();
        let mut s = shot(4.0);
        s.trim = Trim {
            in_s: 5.0,
            out_s: None,
        };
        let id = s.id;
        let ep = episode_of(&series, vec![s]);
        assert_eq!(
            build_timeline(&series, &ep),
            Err(TimelineError::InvalidTrim { shot_id: id })
        );
    }

    #[test]
    fn a_video_shorter_than_the_voice_is_extended() {
        let series = plain_series();
        let mut s = shot(2.0);
        speak(&mut s, "Bonjour tout le monde", 3.0, None);
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        // 0.25 lead-in + 3.0 voice + 0.35 tail = 3.6
        approx(t.segments[0].duration_s, 3.6);
        let (_, _, source_duration, extend) = shot_fields(&t.segments[0]);
        approx(source_duration, 2.0);
        approx(extend, 1.6);
        approx(t.total_duration_s, 3.6);
    }

    #[test]
    fn extension_follows_the_trim() {
        let series = plain_series();
        let mut s = shot(10.0);
        s.trim = Trim {
            in_s: 2.0,
            out_s: Some(3.0),
        };
        speak(&mut s, "Salut", 2.0, None);
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        approx(t.segments[0].duration_s, 2.6);
        approx(shot_fields(&t.segments[0]).3, 1.6);
    }

    #[test]
    fn a_long_enough_video_is_not_extended() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(&mut s, "Salut", 2.0, None);
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        approx(t.segments[0].duration_s, 6.0);
        approx(shot_fields(&t.segments[0]).3, 0.0);
    }

    #[test]
    fn a_video_exactly_as_long_as_needed_is_not_extended() {
        let series = plain_series();
        let mut s = shot(4.0);
        speak(&mut s, "Salut", 3.4, None);
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        approx(t.segments[0].duration_s, 4.0);
        assert_eq!(shot_fields(&t.segments[0]).3, 0.0);
    }

    // --- voices -----------------------------------------------------------------------------

    #[test]
    fn the_voice_starts_after_the_lead_in_of_its_shot() {
        let series = branded_series();
        let first = shot(4.0);
        let mut second = shot(5.0);
        speak(&mut second, "Salut", 2.0, None);
        let second_id = second.id;
        let mut ep = episode_of(&series, vec![first, second]);
        ep.edit.voice_volume_db = 2.5;
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(t.voice_events.len(), 1);
        let v = &t.voice_events[0];
        assert_eq!(v.shot_id, second_id);
        assert_eq!(
            v.file,
            PathBuf::from(format!("takes/{second_id}/voice.mp3"))
        );
        // The second shot starts after the first shot (4 s) and the intro (3 s).
        approx(v.at_s, 7.0 + 0.25);
        approx(v.duration_s, 2.0);
        approx(v.gain_db, 2.5);
    }

    #[test]
    fn a_line_without_voice_is_an_error() {
        let series = plain_series();
        let mut s = shot(4.0);
        s.line = Some(Line::new(CharacterId::new(), "Salut", "neutral"));
        let id = s.id;
        let ep = episode_of(&series, vec![s]);
        assert_eq!(
            build_timeline(&series, &ep),
            Err(TimelineError::MissingVoice { shot_id: id })
        );
    }

    #[test]
    fn a_voice_without_duration_is_an_error() {
        let series = plain_series();
        let mut s = shot(4.0);
        speak(&mut s, "Salut", 2.0, None);
        s.takes.voice[0].media.duration_s = None;
        let id = s.id;
        let ep = episode_of(&series, vec![s]);
        assert_eq!(
            build_timeline(&series, &ep),
            Err(TimelineError::MissingVoiceDuration { shot_id: id })
        );
    }

    // --- sound effects ----------------------------------------------------------------------

    fn sfx(path_str: &str, at_s: f32, volume_db: f32) -> SfxCue {
        let mut cue = SfxCue::new(
            MediaRef::Asset {
                path: path(path_str),
            },
            at_s,
        );
        cue.volume_db = volume_db;
        cue
    }

    #[test]
    fn sound_effects_are_placed_inside_their_shot() {
        let series = plain_series();
        let first = shot(4.0);
        let mut second = shot(5.0);
        let late = sfx("media/sfx-02.mp3", 1.0, 0.0);
        let early = sfx("media/sfx-01.mp3", 0.5, -3.0);
        let (late_id, early_id) = (late.id, early.id);
        second.sfx = vec![late, early, sfx("media/sfx-03.mp3", 5.0, 0.0)];
        let mut ep = episode_of(&series, vec![first, second]);
        ep.edit.sfx_volume_db = -6.0;
        let t = build_timeline(&series, &ep).unwrap();
        // The cue at 5 s is past the end of the 5 s shot and is dropped; the rest is sorted.
        assert_eq!(t.sfx_events.len(), 2);
        assert_eq!(t.sfx_events[0].cue_id, early_id);
        assert_eq!(t.sfx_events[0].file, PathBuf::from("media/sfx-01.mp3"));
        approx(t.sfx_events[0].at_s, 4.5);
        approx(t.sfx_events[0].gain_db, -9.0);
        assert_eq!(t.sfx_events[1].cue_id, late_id);
        approx(t.sfx_events[1].at_s, 5.0);
        approx(t.sfx_events[1].gain_db, -6.0);
    }

    #[test]
    fn an_unknown_take_reference_is_an_error() {
        let series = plain_series();
        let mut s = shot(4.0);
        let ghost = TakeId::new();
        s.sfx = vec![SfxCue::new(MediaRef::Take { take_id: ghost }, 1.0)];
        let ep = episode_of(&series, vec![s]);
        assert_eq!(
            build_timeline(&series, &ep),
            Err(TimelineError::UnknownTake { take_id: ghost })
        );
    }

    // --- music ------------------------------------------------------------------------------

    fn music(ep: &mut Episode) {
        let mut track = MusicTrack::new(MediaRef::Asset {
            path: path("media/music-01.mp3"),
        });
        track.volume_db = -12.0;
        track.ducking = false;
        track.start_offset_s = 4.0;
        ep.edit.music = Some(track);
    }

    #[test]
    fn no_music_gives_no_bed() {
        let series = plain_series();
        let ep = episode_of(&series, vec![shot(4.0)]);
        assert!(build_timeline(&series, &ep).unwrap().music.is_none());
    }

    #[test]
    fn the_music_bed_copies_the_track_settings() {
        let series = plain_series();
        let mut ep = episode_of(&series, vec![shot(4.0)]);
        music(&mut ep);
        let bed = build_timeline(&series, &ep).unwrap().music.unwrap();
        assert_eq!(bed.file, PathBuf::from("media/music-01.mp3"));
        approx(bed.gain_db, -12.0);
        assert!(!bed.ducking);
        approx(bed.start_offset_s, 4.0);
        assert!(bed.mute_ranges.is_empty());
    }

    #[test]
    fn the_music_is_muted_during_the_branding_segments() {
        let series = branded_series();
        let mut ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        music(&mut ep);
        let t = build_timeline(&series, &ep).unwrap();
        let bed = t.music.unwrap();
        assert_eq!(bed.mute_ranges.len(), 2);
        let branding: Vec<_> = t
            .segments
            .iter()
            .filter(|s| s.kind.is_branding())
            .map(|s| (s.start_s, s.end_s()))
            .collect();
        assert_eq!(bed.mute_ranges, branding);
        approx(bed.mute_ranges[0].0, 4.0);
        approx(bed.mute_ranges[0].1, 7.0);
        approx(bed.mute_ranges[1].0, 12.0);
        approx(bed.mute_ranges[1].1, 14.0);
    }

    #[test]
    fn touching_muted_ranges_are_merged() {
        let series = branded_series();
        let mut ep = episode_of(&series, vec![shot(4.0)]);
        music(&mut ep);
        let bed = build_timeline(&series, &ep).unwrap().music.unwrap();
        // shot (0..4), intro (4..7), end card (7..9)
        assert_eq!(bed.mute_ranges.len(), 1);
        approx(bed.mute_ranges[0].0, 4.0);
        approx(bed.mute_ranges[0].1, 9.0);
    }

    #[test]
    fn the_music_may_reference_a_take() {
        let series = plain_series();
        let mut s = shot(4.0);
        let sound = take(TakeKind::Voice, "takes/x/odd-music.mp3", Some(30.0));
        let track = MusicTrack::new(MediaRef::Take { take_id: sound.id });
        s.takes.voice.push(sound);
        let mut ep = episode_of(&series, vec![s]);
        ep.edit.music = Some(track);
        let bed = build_timeline(&series, &ep).unwrap().music.unwrap();
        assert_eq!(bed.file, PathBuf::from("takes/x/odd-music.mp3"));
    }

    // --- logo -------------------------------------------------------------------------------

    #[test]
    fn the_logo_shows_on_the_shots_only() {
        let mut series = branded_series();
        let logo = series.branding.as_mut().unwrap().logo.as_mut().unwrap();
        logo.position = LogoPosition::TopRight;
        logo.opacity = 0.5;
        logo.width_pct = 12.0;
        let ep = episode_of(&series, vec![shot(4.0), shot(5.0)]);
        let overlay = build_timeline(&series, &ep).unwrap().logo.unwrap();
        assert_eq!(overlay.image, PathBuf::from("branding/logo.png"));
        assert_eq!(overlay.position, LogoPosition::TopRight);
        approx(overlay.opacity, 0.5);
        approx(overlay.width_pct, 12.0);
        assert_eq!(overlay.visible_ranges, vec![(0.0, 4.0), (7.0, 12.0)]);
    }

    #[test]
    fn adjacent_shots_share_one_logo_range() {
        let series = branded_series();
        let mut ep = episode_of(&series, vec![shot(4.0), shot(5.0), shot(6.0)]);
        ep.edit.branding_enabled.intro = false;
        let overlay = build_timeline(&series, &ep).unwrap().logo.unwrap();
        assert_eq!(overlay.visible_ranges, vec![(0.0, 15.0)]);
    }

    // --- subtitles --------------------------------------------------------------------------

    const SEVEN: [(&str, f32, f32); 7] = [
        ("one", 0.0, 0.3),
        ("two", 0.4, 0.7),
        ("three", 0.8, 1.1),
        ("four", 1.2, 1.5),
        ("five", 1.6, 1.9),
        ("six", 2.0, 2.3),
        ("seven", 2.4, 2.7),
    ];

    #[test]
    fn seven_words_in_chunks_of_three_make_three_chunks() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(
            &mut s,
            "one two three four five six seven",
            2.8,
            Some(timings(&SEVEN)),
        );
        let id = s.id;
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(t.subtitles.len(), 3);
        assert_eq!(words_of(&t.subtitles[0]), ["one", "two", "three"]);
        assert_eq!(words_of(&t.subtitles[1]), ["four", "five", "six"]);
        assert_eq!(words_of(&t.subtitles[2]), ["seven"]);
        assert!(t.subtitles.iter().all(|c| c.shot_id == id));
        // Word timings are offset by the voice placement (0.25 s) and chunks span their words.
        approx(t.subtitles[0].start_s, 0.25);
        approx(t.subtitles[0].end_s, 0.25 + 1.1);
        approx(t.subtitles[1].start_s, 0.25 + 1.2);
        approx(t.subtitles[1].end_s, 0.25 + 2.3);
        approx(t.subtitles[2].start_s, 0.25 + 2.4);
        approx(t.subtitles[2].end_s, 0.25 + 2.7);
        approx(t.subtitles[0].words[1].start_s, 0.25 + 0.4);
        approx(t.subtitles[0].words[1].end_s, 0.25 + 0.7);
    }

    #[test]
    fn the_chunk_size_comes_from_the_settings() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(
            &mut s,
            "one two three four five six seven",
            2.8,
            Some(timings(&SEVEN)),
        );
        let mut ep = episode_of(&series, vec![s]);
        ep.edit.subtitles.max_words_per_chunk = 2;
        assert_eq!(build_timeline(&series, &ep).unwrap().subtitles.len(), 4);
        ep.edit.subtitles.max_words_per_chunk = 1;
        assert_eq!(build_timeline(&series, &ep).unwrap().subtitles.len(), 7);
        // 0 is invalid in the domain; it is treated as 1 rather than looping or panicking.
        ep.edit.subtitles.max_words_per_chunk = 0;
        assert_eq!(build_timeline(&series, &ep).unwrap().subtitles.len(), 7);
        ep.edit.subtitles.max_words_per_chunk = 50;
        assert_eq!(build_timeline(&series, &ep).unwrap().subtitles.len(), 1);
    }

    #[test]
    fn subtitles_follow_the_shot_position() {
        let series = branded_series();
        let first = shot(4.0);
        let mut second = shot(6.0);
        speak(
            &mut second,
            "one two three four five six seven",
            2.8,
            Some(timings(&SEVEN)),
        );
        let ep = episode_of(&series, vec![first, second]);
        let t = build_timeline(&series, &ep).unwrap();
        // The second shot starts at 4 + 3 (intro) = 7 s.
        approx(t.subtitles[0].start_s, 7.25);
    }

    #[test]
    fn without_word_timings_words_are_spread_evenly_over_the_voice() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(&mut s, "a b c d", 2.0, None);
        let mut ep = episode_of(&series, vec![s]);
        ep.edit.subtitles.max_words_per_chunk = 2;
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(t.subtitles.len(), 2);
        assert_eq!(words_of(&t.subtitles[0]), ["a", "b"]);
        approx(t.subtitles[0].start_s, 0.25);
        approx(t.subtitles[0].end_s, 1.25);
        approx(t.subtitles[1].start_s, 1.25);
        approx(t.subtitles[1].end_s, 2.25);
        approx(t.subtitles[0].words[1].start_s, 0.75);
        approx(t.subtitles[0].words[1].end_s, 1.25);
    }

    #[test]
    fn empty_word_timings_fall_back_to_the_even_spread() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(&mut s, "a b", 2.0, Some(vec![]));
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(t.subtitles.len(), 1);
        approx(t.subtitles[0].end_s, 2.25);
    }

    #[test]
    fn an_override_replaces_the_text_and_is_spread_evenly() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(
            &mut s,
            "one two three four five six seven",
            2.8,
            Some(timings(&SEVEN)),
        );
        let mut ep = episode_of(&series, vec![s.clone()]);
        ep.edit
            .subtitles
            .overrides
            .insert(s.id, "Hello  brave\nnew world".to_owned());
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(t.subtitles.len(), 2);
        assert_eq!(words_of(&t.subtitles[0]), ["Hello", "brave", "new"]);
        assert_eq!(words_of(&t.subtitles[1]), ["world"]);
        // 4 words over the 2.8 s voice, 0.7 s each, from 0.25 s.
        approx(t.subtitles[0].start_s, 0.25);
        approx(t.subtitles[0].end_s, 0.25 + 2.1);
        approx(t.subtitles[1].start_s, 0.25 + 2.1);
        approx(t.subtitles[1].end_s, 0.25 + 2.8);
    }

    #[test]
    fn a_blank_override_hides_the_subtitles_of_the_shot() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(&mut s, "a b c", 2.0, None);
        let mut other = shot(6.0);
        speak(&mut other, "d e", 1.0, None);
        let mut ep = episode_of(&series, vec![s.clone(), other.clone()]);
        ep.edit.subtitles.overrides.insert(s.id, "   ".to_owned());
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(t.subtitles.len(), 1);
        assert_eq!(t.subtitles[0].shot_id, other.id);
    }

    #[test]
    fn off_screen_lines_still_get_subtitles() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(&mut s, "Qui est là", 1.5, None);
        s.line.as_mut().unwrap().off_screen = true;
        let ep = episode_of(&series, vec![s]);
        let t = build_timeline(&series, &ep).unwrap();
        assert_eq!(t.voice_events.len(), 1);
        assert_eq!(t.subtitles.len(), 1);
        assert_eq!(words_of(&t.subtitles[0]), ["Qui", "est", "là"]);
    }

    #[test]
    fn disabled_subtitles_give_no_chunks() {
        let series = plain_series();
        let mut s = shot(6.0);
        speak(&mut s, "a b c", 2.0, None);
        let mut ep = episode_of(&series, vec![s]);
        ep.edit.subtitles.enabled = false;
        let t = build_timeline(&series, &ep).unwrap();
        assert!(t.subtitles.is_empty());
        assert_eq!(t.voice_events.len(), 1);
    }

    #[test]
    fn shots_without_a_line_have_no_subtitles() {
        let series = plain_series();
        let ep = episode_of(&series, vec![shot(3.0), shot(3.0)]);
        let t = build_timeline(&series, &ep).unwrap();
        assert!(t.subtitles.is_empty());
        assert!(t.voice_events.is_empty());
    }

    #[test]
    fn timeline_json_is_camel_case_and_round_trips() {
        let series = branded_series();
        let mut s = shot(4.0);
        speak(&mut s, "a b c", 2.0, None);
        let mut ep = episode_of(&series, vec![s]);
        music(&mut ep);
        let t = build_timeline(&series, &ep).unwrap();
        let json = serde_json::to_value(&t).unwrap();
        assert!(json["totalDurationS"].is_number());
        assert_eq!(json["segments"][0]["kind"]["kind"], "Shot");
        assert_eq!(json["segments"][0]["kind"]["stripAudio"], true);
        let back: Timeline = serde_json::from_value(json).unwrap();
        assert_eq!(back, t);
    }
}
