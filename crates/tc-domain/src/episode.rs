//! Episodes, scripts, shots and lines (`episode.json`, data-model.md §5).
//!
//! The vector order of `Script.shots` is the order of the episode; shot ids stay stable when
//! shots are reordered. Take lists and `active` / `stale` flags are keyed by the four
//! shot-bound kinds: `voice`, `keyframe`, `video`, `lipsync`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::common::{Capability, ModelRef, SchemaVersion, Timestamp, now};
use crate::edit::{EditDecisions, SfxCue};
use crate::ids::{CharacterId, EpisodeId, SeriesId, SetId, ShotId, TakeId};
use crate::money::UsdMicros;
use crate::series::Series;
use crate::stage::{EpisodeStage, StageAction, StageError};
use crate::take::{Take, TakeKind};
use crate::validation::{
    ValidationError, ValidationResult, check_count, check_positive, check_range, check_text,
    check_unique, index, join, run,
};

const TITLE_MAX: usize = 100;
const IDEA_MAX: usize = 4000;
const SUMMARY_MAX: usize = 300;
const CAPTION_MAX: usize = 2200;
const HASHTAGS_MAX: usize = 10;
const VISUAL_DESCRIPTION_MAX: usize = 1500;
const LINE_TEXT_MAX: usize = 400;
const TARGET_MIN_S: u16 = 10;
const TARGET_MAX_S: u16 = 180;

/// The four kinds of take that belong to a shot, with their JSON field name.
const SHOT_KINDS: [(TakeKind, &str); 4] = [
    (TakeKind::Voice, "voice"),
    (TakeKind::Keyframe, "keyframe"),
    (TakeKind::Video, "video"),
    (TakeKind::LipSync, "lipsync"),
];

// ---------------------------------------------------------------------------------------------
// Episode
// ---------------------------------------------------------------------------------------------

/// Target duration of the final video, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TargetDuration {
    /// Minimum, at least 10.
    pub min_s: u16,
    /// Maximum, at most 180, not below the minimum.
    pub max_s: u16,
}

impl Default for TargetDuration {
    /// 60–90 seconds.
    fn default() -> Self {
        Self {
            min_s: 60,
            max_s: 90,
        }
    }
}

impl TargetDuration {
    fn check(self, base: &str, out: &mut Vec<ValidationError>) {
        let bounds = (f32::from(TARGET_MIN_S), f32::from(TARGET_MAX_S));
        check_range(out, base, "minS", f32::from(self.min_s), bounds.0, bounds.1);
        let max_in_range = (TARGET_MIN_S..=TARGET_MAX_S).contains(&self.max_s);
        check_range(out, base, "maxS", f32::from(self.max_s), bounds.0, bounds.1);
        if max_in_range && self.max_s < self.min_s {
            out.push(
                ValidationError::new(join(base, "maxS"), "maxS.belowMin")
                    .with_param("min", self.min_s)
                    .with_param("value", self.max_s),
            );
        }
    }
}

/// TikTok publication text. `aiLabelReminder` is a constant reminder to tick the platform's
/// « AI-generated content » label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct Publication {
    /// Caption, at most 2200 characters.
    pub caption: String,
    /// At most 10 hashtags, each `#` followed by letters, digits or `_`.
    pub hashtags: Vec<String>,
    /// Reminder to label the video as AI-generated (always shown).
    pub ai_label_reminder: bool,
}

impl Default for Publication {
    fn default() -> Self {
        Self {
            caption: String::new(),
            hashtags: Vec::new(),
            ai_label_reminder: true,
        }
    }
}

impl Publication {
    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_text(out, base, "caption", &self.caption, false, CAPTION_MAX);
        check_count(out, base, "hashtags", self.hashtags.len(), 0, HASHTAGS_MAX);
        let list = join(base, "hashtags");
        for (i, tag) in self.hashtags.iter().enumerate() {
            if !is_valid_hashtag(tag) {
                out.push(ValidationError::new(index(&list, i), "hashtags.invalid"));
            }
        }
    }
}

/// `^#[\p{L}\p{N}_]+$`
fn is_valid_hashtag(tag: &str) -> bool {
    tag.strip_prefix('#').is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

/// An episode (`episode.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Episode {
    /// On-disk schema version.
    #[serde(default)]
    pub schema_version: SchemaVersion,
    /// Identifier.
    pub id: EpisodeId,
    /// The series it belongs to.
    pub series_id: SeriesId,
    /// Title, 1–100 characters.
    pub title: String,
    /// The idea, 1–4000 characters.
    pub idea: String,
    /// Tone (« comique absurde »).
    #[serde(default)]
    pub tone: String,
    /// One-sentence summary, at most 300 characters; generated with the script, editable; feeds
    /// the series' lightweight memory.
    #[serde(default)]
    pub summary: String,
    /// Target duration.
    #[serde(default)]
    pub target_duration: TargetDuration,
    /// Characters of the episode: at least one, all in the series.
    pub cast: Vec<CharacterId>,
    /// Pipeline stage.
    #[serde(default)]
    pub stage: EpisodeStage,
    /// Spending cap for this episode (copied from the default at creation).
    pub budget_cap: UsdMicros,
    /// Per-step model overrides for this episode.
    #[serde(default)]
    pub stage_models: BTreeMap<Capability, ModelRef>,
    /// The script, once generated.
    #[serde(default)]
    pub script: Option<Script>,
    /// Publication text.
    #[serde(default)]
    pub publication: Publication,
    /// Editing decisions.
    #[serde(default)]
    pub edit: EditDecisions,
    /// Creation time.
    pub created_at: Timestamp,
    /// Last modification time.
    pub updated_at: Timestamp,
}

impl Episode {
    /// A new episode at stage `Idea` with default duration, publication and editing decisions.
    pub fn new(
        series_id: SeriesId,
        title: impl Into<String>,
        idea: impl Into<String>,
        cast: Vec<CharacterId>,
        budget_cap: UsdMicros,
    ) -> Self {
        let at = now();
        Self {
            schema_version: SchemaVersion::CURRENT,
            id: EpisodeId::new(),
            series_id,
            title: title.into(),
            idea: idea.into(),
            tone: String::new(),
            summary: String::new(),
            target_duration: TargetDuration::default(),
            cast,
            stage: EpisodeStage::Idea,
            budget_cap,
            stage_models: BTreeMap::new(),
            script: None,
            publication: Publication::default(),
            edit: EditDecisions::default(),
            created_at: at,
            updated_at: at,
        }
    }

    /// Sets `updated_at` to now.
    pub fn touch(&mut self) {
        self.updated_at = now();
    }

    /// Moves the episode along its state machine (and touches it); unchanged on error.
    pub fn apply(&mut self, action: StageAction) -> Result<(), StageError> {
        self.stage = self.stage.transition(action)?;
        self.touch();
        Ok(())
    }

    /// Whether a generation of `capability` may start at the current stage.
    #[must_use]
    pub fn allows(&self, capability: Capability) -> bool {
        self.stage.allows(capability)
    }

    /// The shots in episode order (empty without a script).
    #[must_use]
    pub fn shots(&self) -> &[Shot] {
        self.script.as_ref().map_or(&[], |s| s.shots.as_slice())
    }

    /// The shot with this id.
    #[must_use]
    pub fn shot(&self, id: ShotId) -> Option<&Shot> {
        self.shots().iter().find(|s| s.id == id)
    }

    /// Mutable access to the shot with this id.
    pub fn shot_mut(&mut self, id: ShotId) -> Option<&mut Shot> {
        self.script.as_mut()?.shots.iter_mut().find(|s| s.id == id)
    }

    /// The take with this id, with the shot it belongs to.
    #[must_use]
    pub fn find_take(&self, id: TakeId) -> Option<(&Shot, &Take)> {
        self.shots().iter().find_map(|shot| {
            SHOT_KINDS
                .iter()
                .flat_map(|(kind, _)| shot.takes_of(*kind))
                .find(|t| t.id == id)
                .map(|t| (shot, t))
        })
    }

    /// `true` when there is at least one shot and every shot has its final active video
    /// (lip-sync clip if a line is spoken on screen, plain video otherwise): the condition to
    /// reach `Assembly`.
    #[must_use]
    pub fn all_final_videos_ready(&self) -> bool {
        let shots = self.shots();
        !shots.is_empty() && shots.iter().all(Shot::final_video_ready)
    }

    /// Checks every intrinsic rule of data-model.md §5 and returns **all** violations. Rules that
    /// need the series (cast and sets exist) are in
    /// [`validate_against_series`](Self::validate_against_series).
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check(out))
    }

    /// [`validate`](Self::validate) plus the references to the series: same series id, every
    /// cast member is a character of the series, every shot's set exists.
    pub fn validate_against_series(&self, series: &Series) -> ValidationResult {
        run(|out| {
            self.check(out);
            if self.series_id != series.id {
                out.push(ValidationError::new("seriesId", "seriesId.mismatch"));
            }
            for (i, id) in self.cast.iter().enumerate() {
                if series.character(*id).is_none() {
                    out.push(ValidationError::new(index("cast", i), "cast.unknown"));
                }
            }
            for (i, shot) in self.shots().iter().enumerate() {
                if shot.set_id.is_some_and(|set| series.set(set).is_none()) {
                    out.push(ValidationError::new(
                        join(&index("script.shots", i), "setId"),
                        "setId.unknown",
                    ));
                }
            }
        })
    }

    fn check(&self, out: &mut Vec<ValidationError>) {
        check_text(out, "", "title", &self.title, true, TITLE_MAX);
        check_text(out, "", "idea", &self.idea, true, IDEA_MAX);
        check_text(out, "", "summary", &self.summary, false, SUMMARY_MAX);
        self.target_duration.check("targetDuration", out);
        check_count(out, "", "cast", self.cast.len(), 1, usize::MAX);
        let mut seen = HashSet::new();
        for (i, id) in self.cast.iter().enumerate() {
            if !seen.insert(*id) {
                out.push(ValidationError::new(index("cast", i), "cast.duplicate"));
            }
        }
        if self.budget_cap.is_negative() {
            out.push(ValidationError::new("budgetCap", "budgetCap.negative"));
        }
        for (capability, model) in &self.stage_models {
            model.check(&format!("stageModels.{capability}"), out);
        }
        if let Some(script) = &self.script {
            check_unique(
                out,
                "script.shots",
                "id",
                script.shots.iter().map(|s| Some(s.id)),
            );
            for (i, shot) in script.shots.iter().enumerate() {
                shot.check(&index("script.shots", i), &self.cast, out);
            }
        }
        self.publication.check("publication", out);
        self.edit.check("edit", out);
    }
}

// ---------------------------------------------------------------------------------------------
// Script, shots, lines
// ---------------------------------------------------------------------------------------------

/// The script: shots in episode order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Script {
    /// The shots.
    pub shots: Vec<Shot>,
}

/// Camera framing of a shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Framing {
    /// Wide shot.
    Wide,
    /// Medium shot.
    Medium,
    /// Close-up.
    CloseUp,
    /// Over-the-shoulder.
    OverShoulder,
    /// Insert (detail).
    Insert,
}

/// A line of dialogue (at most one per shot).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Line {
    /// Who speaks (a cast member).
    pub speaker: CharacterId,
    /// What is said, 1–400 characters.
    pub text: String,
    /// Emotion (« blasé »), sent to the voice and video prompts.
    pub emotion: String,
    /// `true` when the speaker is not visible: no lip-sync, and the speaker need not be in
    /// `charactersPresent`.
    pub off_screen: bool,
}

impl Line {
    /// Speech rate used to estimate durations before the voice exists.
    pub const CHARS_PER_SECOND: f32 = 15.0;
    /// Fixed overhead added to the estimate, in seconds.
    pub const SPEECH_OVERHEAD_S: f32 = 0.6;
    /// Silence before the voice starts in the final shot, in seconds.
    pub const LEAD_IN_S: f32 = 0.25;
    /// Silence after the voice ends in the final shot, in seconds.
    pub const TAIL_S: f32 = 0.35;

    /// An on-screen line.
    pub fn new(speaker: CharacterId, text: impl Into<String>, emotion: impl Into<String>) -> Self {
        Self {
            speaker,
            text: text.into(),
            emotion: emotion.into(),
            off_screen: false,
        }
    }

    /// Estimated spoken duration: `chars / 15 + 0.6` seconds (used for `plannedDurationS` until
    /// the real voice exists).
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn estimated_duration_s(&self) -> f32 {
        self.text.chars().count() as f32 / Self::CHARS_PER_SECOND + Self::SPEECH_OVERHEAD_S
    }

    fn check(
        &self,
        base: &str,
        present: &[CharacterId],
        cast: &[CharacterId],
        out: &mut Vec<ValidationError>,
    ) {
        check_text(out, base, "text", &self.text, true, LINE_TEXT_MAX);
        if !cast.is_empty() && !cast.contains(&self.speaker) {
            out.push(ValidationError::new(
                join(base, "speaker"),
                "speaker.notInCast",
            ));
        } else if !self.off_screen && !present.contains(&self.speaker) {
            out.push(ValidationError::new(
                join(base, "speaker"),
                "speaker.notPresent",
            ));
        }
    }
}

/// All takes of a shot, by kind (complete history).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct ShotTakes {
    /// Voice takes.
    pub voice: Vec<Take>,
    /// Key image takes.
    pub keyframe: Vec<Take>,
    /// Silent video takes.
    pub video: Vec<Take>,
    /// Lip-sync takes.
    pub lipsync: Vec<Take>,
}

impl ShotTakes {
    /// The takes of `kind` (empty for `Music` / `Sfx`, which are not shot-bound).
    #[must_use]
    pub fn list(&self, kind: TakeKind) -> &[Take] {
        match kind {
            TakeKind::Voice => &self.voice,
            TakeKind::Keyframe => &self.keyframe,
            TakeKind::Video => &self.video,
            TakeKind::LipSync => &self.lipsync,
            TakeKind::Music | TakeKind::Sfx => &[],
        }
    }

    /// Mutable list of the takes of `kind`; `None` for `Music` / `Sfx`.
    pub fn list_mut(&mut self, kind: TakeKind) -> Option<&mut Vec<Take>> {
        match kind {
            TakeKind::Voice => Some(&mut self.voice),
            TakeKind::Keyframe => Some(&mut self.keyframe),
            TakeKind::Video => Some(&mut self.video),
            TakeKind::LipSync => Some(&mut self.lipsync),
            TakeKind::Music | TakeKind::Sfx => None,
        }
    }
}

/// The take currently used for each element of a shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct ActiveTakes {
    /// Active voice.
    pub voice: Option<TakeId>,
    /// Active key image.
    pub keyframe: Option<TakeId>,
    /// Active silent video.
    pub video: Option<TakeId>,
    /// Active lip-sync clip.
    pub lipsync: Option<TakeId>,
}

impl ActiveTakes {
    /// The active take id of `kind` (`None` for `Music` / `Sfx`).
    #[must_use]
    pub fn get(&self, kind: TakeKind) -> Option<TakeId> {
        match kind {
            TakeKind::Voice => self.voice,
            TakeKind::Keyframe => self.keyframe,
            TakeKind::Video => self.video,
            TakeKind::LipSync => self.lipsync,
            TakeKind::Music | TakeKind::Sfx => None,
        }
    }

    /// Sets the active take of `kind` (ignored for `Music` / `Sfx`).
    pub fn set(&mut self, kind: TakeKind, id: Option<TakeId>) {
        match kind {
            TakeKind::Voice => self.voice = id,
            TakeKind::Keyframe => self.keyframe = id,
            TakeKind::Video => self.video = id,
            TakeKind::LipSync => self.lipsync = id,
            TakeKind::Music | TakeKind::Sfx => {}
        }
    }
}

/// « To regenerate » flags: set when something an element depends on was modified (FR-020);
/// nothing is regenerated automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct StaleFlags {
    /// The voice is out of date.
    pub voice: bool,
    /// The key image is out of date.
    pub keyframe: bool,
    /// The video is out of date.
    pub video: bool,
    /// The lip-sync clip is out of date.
    pub lipsync: bool,
}

impl StaleFlags {
    /// The flag of `kind` (`false` for `Music` / `Sfx`).
    #[must_use]
    pub fn get(&self, kind: TakeKind) -> bool {
        match kind {
            TakeKind::Voice => self.voice,
            TakeKind::Keyframe => self.keyframe,
            TakeKind::Video => self.video,
            TakeKind::LipSync => self.lipsync,
            TakeKind::Music | TakeKind::Sfx => false,
        }
    }

    /// Sets the flag of `kind` (ignored for `Music` / `Sfx`).
    pub fn set(&mut self, kind: TakeKind, stale: bool) {
        match kind {
            TakeKind::Voice => self.voice = stale,
            TakeKind::Keyframe => self.keyframe = stale,
            TakeKind::Video => self.video = stale,
            TakeKind::LipSync => self.lipsync = stale,
            TakeKind::Music | TakeKind::Sfx => {}
        }
    }
}

/// Trim of the final clip of a shot.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct Trim {
    /// Start, in seconds (default 0).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub in_s: f32,
    /// End, in seconds; `None` = until the end of the clip.
    #[cfg_attr(feature = "specta", specta(type = Option<specta_typescript::Number>))]
    pub out_s: Option<f32>,
}

impl Trim {
    fn check(self, base: &str, out: &mut Vec<ValidationError>) {
        check_range(out, base, "inS", self.in_s, 0.0, f32::MAX);
        if let Some(end) = self.out_s
            && (end.is_nan() || end <= self.in_s)
        {
            out.push(
                ValidationError::new(join(base, "outS"), "outS.outOfRange")
                    .with_param("exclusiveMin", self.in_s)
                    .with_param("value", end),
            );
        }
    }
}

/// One shot of the script.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Shot {
    /// Stable identifier (unchanged by reordering).
    pub id: ShotId,
    /// What is seen, 1–1500 characters.
    pub visual_description: String,
    /// Framing.
    pub framing: Framing,
    /// Camera motion (« léger travelling avant »).
    #[serde(default)]
    pub camera_motion: Option<String>,
    /// Set (decor) of the shot; its images are references for the key image.
    #[serde(default)]
    pub set_id: Option<SetId>,
    /// Characters on screen, a subset of the episode cast.
    #[serde(default)]
    pub characters_present: Vec<CharacterId>,
    /// The line spoken in this shot, if any.
    #[serde(default)]
    pub line: Option<Line>,
    /// Planned duration in seconds: estimated at script time, then the voice duration plus
    /// margins; 3 s for a shot without a line.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub planned_duration_s: f32,
    /// Every take, by kind.
    #[serde(default)]
    pub takes: ShotTakes,
    /// The take in use, by kind.
    #[serde(default)]
    pub active: ActiveTakes,
    /// « To regenerate » flags.
    #[serde(default)]
    pub stale: StaleFlags,
    /// Trim of the final clip.
    #[serde(default)]
    pub trim: Trim,
    /// Sound-effect cues.
    #[serde(default)]
    pub sfx: Vec<SfxCue>,
}

impl Shot {
    /// Planned duration of a shot without a line.
    pub const DEFAULT_SILENT_DURATION_S: f32 = 3.0;

    /// A shot with no characters, line or takes, and the default silent duration.
    pub fn new(visual_description: impl Into<String>, framing: Framing) -> Self {
        Self {
            id: ShotId::new(),
            visual_description: visual_description.into(),
            framing,
            camera_motion: None,
            set_id: None,
            characters_present: Vec::new(),
            line: None,
            planned_duration_s: Self::DEFAULT_SILENT_DURATION_S,
            takes: ShotTakes::default(),
            active: ActiveTakes::default(),
            stale: StaleFlags::default(),
            trim: Trim::default(),
            sfx: Vec::new(),
        }
    }

    /// A line is spoken by someone who is on screen: the clip must be lip-synced.
    #[must_use]
    pub fn needs_lipsync(&self) -> bool {
        self.line.as_ref().is_some_and(|l| !l.off_screen)
    }

    /// The takes of `kind` (empty for `Music` / `Sfx`).
    #[must_use]
    pub fn takes_of(&self, kind: TakeKind) -> &[Take] {
        self.takes.list(kind)
    }

    /// The active take of `kind`, if its id points to an existing take.
    #[must_use]
    pub fn active_take(&self, kind: TakeKind) -> Option<&Take> {
        let id = self.active.get(kind)?;
        self.takes_of(kind).iter().find(|t| t.id == id)
    }

    /// The video to use in the montage: the active lip-sync clip if there is one, else the
    /// active silent video.
    #[must_use]
    pub fn active_final_video(&self) -> Option<&Take> {
        self.active_take(TakeKind::LipSync)
            .or_else(|| self.active_take(TakeKind::Video))
    }

    /// `true` when the shot has everything it needs to be assembled: an active lip-sync clip if
    /// a line is spoken on screen, an active video otherwise.
    #[must_use]
    pub fn final_video_ready(&self) -> bool {
        let kind = if self.needs_lipsync() {
            TakeKind::LipSync
        } else {
            TakeKind::Video
        };
        self.active_take(kind).is_some()
    }

    fn check(&self, base: &str, cast: &[CharacterId], out: &mut Vec<ValidationError>) {
        check_text(
            out,
            base,
            "visualDescription",
            &self.visual_description,
            true,
            VISUAL_DESCRIPTION_MAX,
        );
        check_positive(out, base, "plannedDurationS", self.planned_duration_s, None);

        if !cast.is_empty() {
            let list = join(base, "charactersPresent");
            for (i, id) in self.characters_present.iter().enumerate() {
                if !cast.contains(id) {
                    out.push(ValidationError::new(
                        index(&list, i),
                        "charactersPresent.notInCast",
                    ));
                }
            }
        }
        if let Some(line) = &self.line {
            line.check(&join(base, "line"), &self.characters_present, cast, out);
        }

        let takes_base = join(base, "takes");
        let active_base = join(base, "active");
        for (kind, name) in SHOT_KINDS {
            let list = join(&takes_base, name);
            let takes = self.takes_of(kind);
            check_unique(out, &list, "id", takes.iter().map(|t| Some(t.id)));
            for (i, take) in takes.iter().enumerate() {
                let item = index(&list, i);
                if take.kind != kind {
                    out.push(ValidationError::new(join(&item, "kind"), "kind.mismatch"));
                }
                take.check(&item, out);
            }
            if self.active.get(kind).is_some() && self.active_take(kind).is_none() {
                out.push(ValidationError::new(
                    join(&active_base, name),
                    format!("{name}.unknown"),
                ));
            }
        }

        self.trim.check(&join(base, "trim"), out);

        let sfx_base = join(base, "sfx");
        check_unique(out, &sfx_base, "id", self.sfx.iter().map(|c| Some(c.id)));
        for (i, cue) in self.sfx.iter().enumerate() {
            cue.check(&index(&sfx_base, i), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{AssetPath, LanguageTag, ModelRef, ProviderId};
    use crate::edit::MediaRef;
    use crate::ids::JobId;
    use crate::series::{Character, SetLocation};
    use crate::take::TakeOrigin;
    use serde_json::json;

    fn cast() -> (CharacterId, CharacterId) {
        (CharacterId::new(), CharacterId::new())
    }

    /// An episode with two cast members and one shot where `a` speaks on screen.
    fn episode() -> (Episode, CharacterId, CharacterId) {
        let (a, b) = cast();
        let mut ep = Episode::new(
            SeriesId::new(),
            "Le téléphone rose",
            "Une idée",
            vec![a, b],
            UsdMicros::from_dollars(25),
        );
        let mut shot = Shot::new("Mr Lonely devant le rideau.", Framing::Medium);
        shot.characters_present = vec![a];
        shot.line = Some(Line::new(a, "Quoi ?", "blasé"));
        ep.script = Some(Script { shots: vec![shot] });
        (ep, a, b)
    }

    fn take(kind: TakeKind) -> Take {
        Take::new(
            kind,
            AssetPath::new(format!("takes/s/{kind:?}-{}.bin", TakeId::new())).unwrap(),
            TakeOrigin::Generated {
                job_id: JobId::new(),
            },
        )
    }

    fn codes(result: ValidationResult) -> Vec<(String, String)> {
        result
            .err()
            .unwrap_or_default()
            .into_iter()
            .map(|e| (e.path, e.code))
            .collect()
    }

    fn has(result: ValidationResult, path: &str, code: &str) -> bool {
        codes(result).contains(&(path.to_owned(), code.to_owned()))
    }

    #[test]
    fn new_episode_has_documented_defaults() {
        let (ep, a, b) = episode();
        assert_eq!(ep.schema_version, SchemaVersion::CURRENT);
        assert_eq!(ep.stage, EpisodeStage::Idea);
        assert_eq!(ep.tone, "");
        assert_eq!(ep.summary, "");
        assert_eq!(
            ep.target_duration,
            TargetDuration {
                min_s: 60,
                max_s: 90
            }
        );
        assert_eq!(ep.cast, vec![a, b]);
        assert_eq!(ep.budget_cap, UsdMicros::new(25_000_000));
        assert!(ep.stage_models.is_empty());
        assert_eq!(
            ep.publication,
            Publication {
                caption: String::new(),
                hashtags: vec![],
                ai_label_reminder: true
            }
        );
        assert_eq!(ep.edit, EditDecisions::default());
        assert_eq!(ep.created_at, ep.updated_at);
        assert_eq!(ep.validate(), Ok(()));
    }

    #[test]
    fn json_keys_are_camel_case() {
        let (mut ep, ..) = episode();
        ep.summary = "Résumé".into();
        let json = serde_json::to_value(&ep).unwrap();
        for key in [
            "schemaVersion",
            "id",
            "seriesId",
            "title",
            "idea",
            "tone",
            "summary",
            "targetDuration",
            "cast",
            "stage",
            "budgetCap",
            "stageModels",
            "script",
            "publication",
            "edit",
            "createdAt",
            "updatedAt",
        ] {
            assert!(json.get(key).is_some(), "missing {key}");
        }
        let shot = &json["script"]["shots"][0];
        for key in [
            "id",
            "visualDescription",
            "framing",
            "cameraMotion",
            "setId",
            "charactersPresent",
            "line",
            "plannedDurationS",
            "takes",
            "active",
            "stale",
            "trim",
            "sfx",
        ] {
            assert!(shot.get(key).is_some(), "missing shot.{key}");
        }
        assert_eq!(shot["framing"], "Medium");
        assert_eq!(shot["line"]["offScreen"], false);
        assert_eq!(
            shot["takes"],
            json!({"voice": [], "keyframe": [], "video": [], "lipsync": []})
        );
        assert_eq!(
            shot["active"],
            json!({"voice": null, "keyframe": null, "video": null, "lipsync": null})
        );
        assert_eq!(
            shot["stale"],
            json!({"voice": false, "keyframe": false, "video": false, "lipsync": false})
        );
        assert_eq!(shot["trim"], json!({"inS": 0.0, "outS": null}));
        assert_eq!(json["stage"], "Idea");
        assert_eq!(json["publication"]["aiLabelReminder"], true);
        assert_eq!(serde_json::from_value::<Episode>(json).unwrap(), ep);
    }

    #[test]
    fn framing_variants_serialize_as_names() {
        for (f, name) in [
            (Framing::Wide, "Wide"),
            (Framing::Medium, "Medium"),
            (Framing::CloseUp, "CloseUp"),
            (Framing::OverShoulder, "OverShoulder"),
            (Framing::Insert, "Insert"),
        ] {
            assert_eq!(serde_json::to_string(&f).unwrap(), format!("\"{name}\""));
        }
    }

    #[test]
    fn episode_field_bounds() {
        let (mut ep, ..) = episode();
        ep.title = "t".repeat(100);
        ep.idea = "i".repeat(4000);
        ep.summary = "s".repeat(300);
        ep.publication.caption = "c".repeat(2200);
        ep.publication.hashtags = (0..10).map(|i| format!("#tag{i}")).collect();
        assert_eq!(ep.validate(), Ok(()));
        ep.title.push('t');
        ep.idea.push('i');
        ep.summary.push('s');
        ep.publication.caption.push('c');
        ep.publication.hashtags.push("#eleven".into());
        let r = ep.validate();
        assert!(has(r.clone(), "title", "title.tooLong"));
        assert!(has(r.clone(), "idea", "idea.tooLong"));
        assert!(has(r.clone(), "summary", "summary.tooLong"));
        assert!(has(r.clone(), "publication.caption", "caption.tooLong"));
        assert!(has(r, "publication.hashtags", "hashtags.tooMany"));
    }

    #[test]
    fn title_and_idea_are_required() {
        let (mut ep, ..) = episode();
        ep.title = " ".into();
        ep.idea = String::new();
        let r = ep.validate();
        assert!(has(r.clone(), "title", "title.empty"));
        assert!(has(r, "idea", "idea.empty"));
    }

    #[test]
    fn hashtags_must_start_with_hash_followed_by_letters_digits_or_underscore() {
        let (mut ep, ..) = episode();
        ep.publication.hashtags = vec!["#humour".into(), "#été_2026".into(), "#ok".into()];
        assert_eq!(ep.validate(), Ok(()));
        ep.publication.hashtags = vec![
            "humour".into(),
            "#".into(),
            "#two words".into(),
            "#a-b".into(),
            "# x".into(),
        ];
        let r = codes(ep.validate());
        assert_eq!(r.len(), 5, "{r:?}");
        assert!(r.contains(&(
            "publication.hashtags[0]".to_owned(),
            "hashtags.invalid".to_owned()
        )));
    }

    #[test]
    fn target_duration_bounds() {
        let (mut ep, ..) = episode();
        ep.target_duration = TargetDuration {
            min_s: 10,
            max_s: 180,
        };
        assert_eq!(ep.validate(), Ok(()));
        ep.target_duration = TargetDuration {
            min_s: 9,
            max_s: 181,
        };
        let r = ep.validate();
        assert!(has(r.clone(), "targetDuration.minS", "minS.outOfRange"));
        assert!(has(r, "targetDuration.maxS", "maxS.outOfRange"));
        ep.target_duration = TargetDuration {
            min_s: 90,
            max_s: 60,
        };
        assert!(has(ep.validate(), "targetDuration.maxS", "maxS.belowMin"));
        ep.target_duration = TargetDuration {
            min_s: 60,
            max_s: 60,
        };
        assert_eq!(ep.validate(), Ok(()));
    }

    #[test]
    fn cast_budget_and_stage_models() {
        let (mut ep, a, _) = episode();
        ep.cast.clear();
        assert!(has(ep.validate(), "cast", "cast.tooFew"));
        ep.cast = vec![a, a];
        assert!(has(ep.validate(), "cast[1]", "cast.duplicate"));
        ep.cast = vec![a];
        ep.budget_cap = UsdMicros::new(-1);
        assert!(has(ep.validate(), "budgetCap", "budgetCap.negative"));
        ep.budget_cap = UsdMicros::ZERO;
        ep.stage_models.insert(
            Capability::Video,
            ModelRef::new(ProviderId::new("fal").unwrap(), ""),
        );
        let r = ep.validate();
        assert!(has(r.clone(), "stageModels.Video.model", "model.empty"));
        assert!(
            !has(r, "budgetCap", "budgetCap.negative"),
            "zero cap is allowed"
        );
    }

    #[test]
    fn shot_rules() {
        let (mut ep, a, b) = episode();
        let outsider = CharacterId::new();
        {
            let shot = &mut ep.script.as_mut().unwrap().shots[0];
            shot.visual_description = String::new();
            shot.planned_duration_s = 0.0;
            shot.characters_present = vec![b, outsider];
            shot.line = Some(Line::new(a, "x".repeat(401), "blasé"));
        }
        let r = ep.validate();
        assert!(has(
            r.clone(),
            "script.shots[0].visualDescription",
            "visualDescription.empty"
        ));
        assert!(has(
            r.clone(),
            "script.shots[0].plannedDurationS",
            "plannedDurationS.outOfRange"
        ));
        assert!(has(
            r.clone(),
            "script.shots[0].charactersPresent[1]",
            "charactersPresent.notInCast"
        ));
        assert!(has(r.clone(), "script.shots[0].line.text", "text.tooLong"));
        assert!(has(r, "script.shots[0].line.speaker", "speaker.notPresent"));

        let (mut ep, ..) = episode();
        ep.script.as_mut().unwrap().shots[0].visual_description = "v".repeat(1501);
        assert!(has(
            ep.validate(),
            "script.shots[0].visualDescription",
            "visualDescription.tooLong"
        ));
    }

    #[test]
    fn line_rules() {
        let (mut ep, a, b) = episode();
        let shot = &mut ep.script.as_mut().unwrap().shots[0];
        shot.line = Some(Line::new(a, "x".repeat(400), "blasé"));
        assert_eq!(ep.validate(), Ok(()));
        ep.script.as_mut().unwrap().shots[0]
            .line
            .as_mut()
            .unwrap()
            .text = "  ".into();
        assert!(has(
            ep.validate(),
            "script.shots[0].line.text",
            "text.empty"
        ));

        // an off-screen speaker need not be present, but must be in the cast
        let shot = &mut ep.script.as_mut().unwrap().shots[0];
        shot.line = Some(Line {
            speaker: b,
            text: "Hé".into(),
            emotion: "x".into(),
            off_screen: true,
        });
        assert_eq!(ep.validate(), Ok(()));
        let stranger = CharacterId::new();
        let shot = &mut ep.script.as_mut().unwrap().shots[0];
        shot.line = Some(Line {
            speaker: stranger,
            text: "Hé".into(),
            emotion: "x".into(),
            off_screen: true,
        });
        assert!(has(
            ep.validate(),
            "script.shots[0].line.speaker",
            "speaker.notInCast"
        ));
    }

    #[test]
    fn duplicate_shot_ids_are_reported() {
        let (mut ep, ..) = episode();
        let dup = ep.script.as_ref().unwrap().shots[0].clone();
        ep.script.as_mut().unwrap().shots.push(dup);
        assert!(has(ep.validate(), "script.shots[1].id", "id.duplicate"));
    }

    #[test]
    fn trim_and_sfx_rules() {
        let (mut ep, ..) = episode();
        {
            let shot = &mut ep.script.as_mut().unwrap().shots[0];
            shot.trim = Trim {
                in_s: -1.0,
                out_s: Some(0.5),
            };
            shot.sfx = vec![SfxCue::new(
                MediaRef::Asset {
                    path: AssetPath::new("media/s.mp3").unwrap(),
                },
                -2.0,
            )];
        }
        let r = ep.validate();
        assert!(has(r.clone(), "script.shots[0].trim.inS", "inS.outOfRange"));
        assert!(has(
            r.clone(),
            "script.shots[0].sfx[0].atS",
            "atS.outOfRange"
        ));
        ep.script.as_mut().unwrap().shots[0].trim = Trim {
            in_s: 1.0,
            out_s: Some(1.0),
        };
        assert!(has(
            ep.validate(),
            "script.shots[0].trim.outS",
            "outS.outOfRange"
        ));
        ep.script.as_mut().unwrap().shots[0].trim = Trim {
            in_s: 1.0,
            out_s: Some(2.0),
        };
        ep.script.as_mut().unwrap().shots[0].sfx.clear();
        assert_eq!(ep.validate(), Ok(()));
    }

    #[test]
    fn takes_must_be_in_the_right_list_and_active_must_exist() {
        let (mut ep, ..) = episode();
        let v = take(TakeKind::Voice);
        let wrong = take(TakeKind::Video);
        {
            let shot = &mut ep.script.as_mut().unwrap().shots[0];
            shot.takes.voice = vec![v.clone(), wrong.clone()];
            shot.active.voice = Some(v.id);
        }
        assert!(has(
            ep.validate(),
            "script.shots[0].takes.voice[1].kind",
            "kind.mismatch"
        ));
        {
            let shot = &mut ep.script.as_mut().unwrap().shots[0];
            shot.takes.voice = vec![v];
            shot.active.keyframe = Some(TakeId::new());
        }
        assert!(has(
            ep.validate(),
            "script.shots[0].active.keyframe",
            "keyframe.unknown"
        ));
        let shot = &mut ep.script.as_mut().unwrap().shots[0];
        shot.active.keyframe = None;
        assert_eq!(ep.validate(), Ok(()));
    }

    #[test]
    fn a_faulty_take_is_reported_with_its_path() {
        let (mut ep, ..) = episode();
        let mut t = take(TakeKind::Voice);
        t.cost.estimated = UsdMicros::new(-5);
        ep.script.as_mut().unwrap().shots[0].takes.voice = vec![t];
        assert!(has(
            ep.validate(),
            "script.shots[0].takes.voice[0].cost.estimated",
            "estimated.negative"
        ));
    }

    #[test]
    fn cover_title_is_validated_through_the_episode() {
        let (mut ep, ..) = episode();
        ep.edit.cover.title = Some("t".repeat(61));
        assert!(has(ep.validate(), "edit.cover.title", "title.tooLong"));
    }

    #[test]
    fn validate_against_series_checks_references() {
        let (mut ep, a, _) = episode();
        let mut series = Series::new("S", LanguageTag::default());
        let mut ca = Character::new("A", "");
        ca.id = a;
        ca.reference_images = vec![AssetPath::new("characters/a/ref-01.png").unwrap()];
        series.characters = vec![ca];
        let mut decor = SetLocation::new("Salon", "");
        decor.reference_images = vec![AssetPath::new("sets/s/ref-01.png").unwrap()];
        series.sets = vec![decor.clone()];
        ep.series_id = series.id;
        ep.script.as_mut().unwrap().shots[0].set_id = Some(decor.id);
        // `cast` still holds a second member the series does not know
        let r = ep.validate_against_series(&series);
        assert_eq!(
            codes(r),
            vec![("cast[1]".to_owned(), "cast.unknown".to_owned())]
        );

        ep.cast = vec![a];
        assert_eq!(ep.validate_against_series(&series), Ok(()));

        ep.script.as_mut().unwrap().shots[0].set_id = Some(SetId::new());
        ep.series_id = SeriesId::new();
        let r = ep.validate_against_series(&series);
        assert!(has(r.clone(), "script.shots[0].setId", "setId.unknown"));
        assert!(has(r, "seriesId", "seriesId.mismatch"));
    }

    #[test]
    fn all_violations_are_collected_at_once() {
        let (mut ep, ..) = episode();
        ep.title = String::new();
        ep.idea = String::new();
        ep.cast.clear();
        ep.budget_cap = UsdMicros::new(-1);
        assert_eq!(codes(ep.validate()).len(), 4);
    }

    // ---- shot helpers --------------------------------------------------------------------

    #[test]
    fn needs_lipsync_only_for_on_screen_lines() {
        let a = CharacterId::new();
        let mut shot = Shot::new("x", Framing::Wide);
        assert!(!shot.needs_lipsync());
        shot.line = Some(Line::new(a, "Salut", "joyeux"));
        assert!(shot.needs_lipsync());
        shot.line.as_mut().unwrap().off_screen = true;
        assert!(!shot.needs_lipsync());
    }

    #[test]
    fn active_final_video_prefers_lipsync() {
        let mut shot = Shot::new("x", Framing::Wide);
        assert!(shot.active_final_video().is_none());
        let video = take(TakeKind::Video);
        let lipsync = take(TakeKind::LipSync);
        shot.takes.video = vec![video.clone()];
        shot.takes.lipsync = vec![lipsync.clone()];
        shot.active.video = Some(video.id);
        assert_eq!(shot.active_final_video().map(|t| t.id), Some(video.id));
        shot.active.lipsync = Some(lipsync.id);
        assert_eq!(shot.active_final_video().map(|t| t.id), Some(lipsync.id));
        // an active id that points to nothing is not a take
        shot.active.lipsync = Some(TakeId::new());
        assert_eq!(shot.active_final_video().map(|t| t.id), Some(video.id));
    }

    #[test]
    fn final_video_ready_follows_the_lipsync_rule() {
        let a = CharacterId::new();
        let video = take(TakeKind::Video);
        let lipsync = take(TakeKind::LipSync);

        let mut silent = Shot::new("x", Framing::Wide);
        assert!(!silent.final_video_ready());
        silent.takes.video = vec![video.clone()];
        silent.active.video = Some(video.id);
        assert!(silent.final_video_ready());

        let mut talking = Shot::new("x", Framing::Wide);
        talking.line = Some(Line::new(a, "Salut", "joyeux"));
        talking.takes.video = vec![video.clone()];
        talking.active.video = Some(video.id);
        assert!(
            !talking.final_video_ready(),
            "a plain clip is not final when a line is on screen"
        );
        talking.takes.lipsync = vec![lipsync.clone()];
        talking.active.lipsync = Some(lipsync.id);
        assert!(talking.final_video_ready());
        talking.line.as_mut().unwrap().off_screen = true;
        talking.active.lipsync = None;
        assert!(
            talking.final_video_ready(),
            "off-screen lines need no lip-sync"
        );
    }

    #[test]
    fn per_kind_accessors() {
        let mut shot = Shot::new("x", Framing::Wide);
        let k = take(TakeKind::Keyframe);
        shot.takes
            .list_mut(TakeKind::Keyframe)
            .unwrap()
            .push(k.clone());
        shot.active.set(TakeKind::Keyframe, Some(k.id));
        assert_eq!(shot.takes_of(TakeKind::Keyframe).len(), 1);
        assert_eq!(
            shot.active_take(TakeKind::Keyframe).map(|t| t.id),
            Some(k.id)
        );
        assert_eq!(shot.active.get(TakeKind::Keyframe), Some(k.id));
        assert!(shot.takes.list_mut(TakeKind::Music).is_none());
        assert!(shot.takes_of(TakeKind::Music).is_empty());
        assert!(shot.active_take(TakeKind::Sfx).is_none());
        assert_eq!(shot.active.get(TakeKind::Sfx), None);

        assert!(!shot.stale.get(TakeKind::Video));
        shot.stale.set(TakeKind::Video, true);
        assert!(shot.stale.get(TakeKind::Video));
        assert!(!shot.stale.get(TakeKind::Music));
        shot.stale.set(TakeKind::Music, true);
        assert!(
            !shot.stale.get(TakeKind::Music),
            "kinds without a slot are ignored"
        );
    }

    #[test]
    fn line_duration_estimate_is_15_chars_per_second_plus_overhead() {
        let l = Line::new(CharacterId::new(), "x".repeat(30), "e");
        assert!((l.estimated_duration_s() - 2.6).abs() < 1e-6);
        assert_eq!(Shot::DEFAULT_SILENT_DURATION_S, 3.0);
        assert_eq!(Shot::new("x", Framing::Wide).planned_duration_s, 3.0);
    }

    // ---- episode helpers -------------------------------------------------------------------

    #[test]
    fn shot_lookup_and_mutation() {
        let (mut ep, ..) = episode();
        let id = ep.shots()[0].id;
        assert!(ep.shot(id).is_some());
        assert!(ep.shot(ShotId::new()).is_none());
        ep.shot_mut(id).unwrap().camera_motion = Some("travelling".into());
        assert_eq!(
            ep.shot(id).unwrap().camera_motion.as_deref(),
            Some("travelling")
        );
        assert!(ep.shot_mut(ShotId::new()).is_none());
        let mut empty = ep.clone();
        empty.script = None;
        assert!(empty.shots().is_empty());
        assert!(empty.shot(id).is_none());
    }

    #[test]
    fn find_take_searches_every_shot() {
        let (mut ep, ..) = episode();
        let mut second = Shot::new("y", Framing::Insert);
        let t = take(TakeKind::Keyframe);
        second.takes.keyframe = vec![t.clone()];
        let second_id = second.id;
        ep.script.as_mut().unwrap().shots.push(second);
        let (shot, found) = ep.find_take(t.id).unwrap();
        assert_eq!(shot.id, second_id);
        assert_eq!(found.id, t.id);
        assert!(ep.find_take(TakeId::new()).is_none());
    }

    #[test]
    fn all_final_videos_ready_needs_every_shot() {
        let (mut ep, ..) = episode();
        assert!(!ep.all_final_videos_ready());
        let lipsync = take(TakeKind::LipSync);
        let shot = &mut ep.script.as_mut().unwrap().shots[0];
        shot.takes.lipsync = vec![lipsync.clone()];
        shot.active.lipsync = Some(lipsync.id);
        assert!(ep.all_final_videos_ready());
        ep.script
            .as_mut()
            .unwrap()
            .shots
            .push(Shot::new("silent", Framing::Wide));
        assert!(!ep.all_final_videos_ready());
        ep.script = None;
        assert!(!ep.all_final_videos_ready(), "no script, nothing ready");
        ep.script = Some(Script { shots: vec![] });
        assert!(!ep.all_final_videos_ready(), "no shots, nothing ready");
    }

    #[test]
    fn apply_moves_the_stage_and_touches() {
        let (mut ep, ..) = episode();
        let before = ep.updated_at;
        ep.updated_at = before - chrono::Duration::hours(1);
        ep.apply(StageAction::ScriptReady).unwrap();
        assert_eq!(ep.stage, EpisodeStage::ScriptDraft);
        assert!(ep.updated_at >= before);
        let err = ep.apply(StageAction::Export).unwrap_err();
        assert_eq!(
            err,
            StageError::InvalidTransition {
                from: EpisodeStage::ScriptDraft,
                action: StageAction::Export
            }
        );
        assert_eq!(
            ep.stage,
            EpisodeStage::ScriptDraft,
            "a refused action changes nothing"
        );
        assert!(ep.allows(Capability::Text));
        assert!(!ep.allows(Capability::Voice));
    }
}
