//! Series, characters, sets (decors), voices, branding and background music
//! (`series.json`, data-model.md §4).
//!
//! All structs serialize with camelCase keys. Tagged enums use an internal `"kind"` tag, e.g.
//!
//! * `VoiceOrigin`: `{"kind":"Library"}`, `{"kind":"Designed","description":"…"}`,
//!   `{"kind":"Cloned","consent":{"personName":"…","confirmedAt":"…","sampleFiles":["…"]}}`
//! * `MusicOrigin`: `{"kind":"Imported","rightsConfirmed":true}`, `{"kind":"Generated","takeId":"…"}`

use serde::{Deserialize, Serialize};

use crate::common::{AssetPath, LanguageTag, ProviderId, SchemaVersion, Timestamp, now};
use crate::ids::{CharacterId, SeriesId, SetId, TakeId};
use crate::money::UsdMicros;
use crate::validation::{
    ValidationError, ValidationResult, check_count, check_positive, check_range, check_text,
    check_unique, index, join, run,
};

const SERIES_NAME_MAX: usize = 80;
const STYLE_PROMPT_MAX: usize = 2000;
const STYLE_IMAGES_MAX: usize = 6;
const BIBLE_MAX: usize = 6000;
const CHARACTER_NAME_MAX: usize = 40;
const CHARACTER_DESCRIPTION_MAX: usize = 1000;
const CHARACTER_IMAGES: std::ops::RangeInclusive<usize> = 1..=8;
const SET_NAME_MAX: usize = 60;
const SET_DESCRIPTION_MAX: usize = 1000;
const SET_IMAGES: std::ops::RangeInclusive<usize> = 1..=6;
const DESIGNED_VOICE_DESCRIPTION_MAX: usize = 1000;
const BACKGROUND_MUSIC_MAX: usize = 5;

// ---------------------------------------------------------------------------------------------
// Series
// ---------------------------------------------------------------------------------------------

/// Visual style of a series: a prompt and up to 6 style reference images (`style/style-NN.<ext>`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct VisualStyle {
    /// Style prompt, at most 2000 characters.
    pub prompt: String,
    /// Style reference images, at most 6.
    pub images: Vec<AssetPath>,
}

impl VisualStyle {
    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_text(out, base, "prompt", &self.prompt, false, STYLE_PROMPT_MAX);
        check_count(out, base, "images", self.images.len(), 0, STYLE_IMAGES_MAX);
    }
}

/// A series (`series.json`): the recurring universe of the channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Series {
    /// On-disk schema version.
    #[serde(default)]
    pub schema_version: SchemaVersion,
    /// Identifier.
    pub id: SeriesId,
    /// Display name, 1–80 characters.
    pub name: String,
    /// Language of the videos.
    #[serde(default)]
    pub language: LanguageTag,
    /// Visual style.
    #[serde(default)]
    pub style: VisualStyle,
    /// Series bible (concept, personalities, register, running gags), at most 6000 characters,
    /// injected in the script prompt.
    #[serde(default)]
    pub bible: String,
    /// Per-episode budget cap overriding the global default.
    #[serde(default)]
    pub default_budget_cap: Option<UsdMicros>,
    /// Recurring characters; names unique (case-insensitive).
    #[serde(default)]
    pub characters: Vec<Character>,
    /// Recurring sets; names unique (case-insensitive).
    #[serde(default)]
    pub sets: Vec<SetLocation>,
    /// Optional channel branding.
    #[serde(default)]
    pub branding: Option<Branding>,
    /// 0–5 instrumental background tracks of the series (`music/music-NN.<ext>`).
    #[serde(default)]
    pub background_music: Vec<BackgroundMusic>,
    /// Creation time.
    pub created_at: Timestamp,
    /// Last modification time.
    pub updated_at: Timestamp,
}

impl Series {
    /// A new, empty series (fresh id, current schema, `created_at == updated_at == now`).
    pub fn new(name: impl Into<String>, language: LanguageTag) -> Self {
        let at = now();
        Self {
            schema_version: SchemaVersion::CURRENT,
            id: SeriesId::new(),
            name: name.into(),
            language,
            style: VisualStyle::default(),
            bible: String::new(),
            default_budget_cap: None,
            characters: Vec::new(),
            sets: Vec::new(),
            branding: None,
            background_music: Vec::new(),
            created_at: at,
            updated_at: at,
        }
    }

    /// Sets `updated_at` to now.
    pub fn touch(&mut self) {
        self.updated_at = now();
    }

    /// The character with this id.
    #[must_use]
    pub fn character(&self, id: CharacterId) -> Option<&Character> {
        self.characters.iter().find(|c| c.id == id)
    }

    /// Mutable access to the character with this id.
    pub fn character_mut(&mut self, id: CharacterId) -> Option<&mut Character> {
        self.characters.iter_mut().find(|c| c.id == id)
    }

    /// The set (decor) with this id.
    #[must_use]
    pub fn set(&self, id: SetId) -> Option<&SetLocation> {
        self.sets.iter().find(|s| s.id == id)
    }

    /// Mutable access to the set with this id.
    pub fn set_mut(&mut self, id: SetId) -> Option<&mut SetLocation> {
        self.sets.iter_mut().find(|s| s.id == id)
    }

    /// Checks every rule of data-model.md §4 and returns **all** violations.
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check(out))
    }

    fn check(&self, out: &mut Vec<ValidationError>) {
        check_text(out, "", "name", &self.name, true, SERIES_NAME_MAX);
        self.style.check("style", out);
        check_text(out, "", "bible", &self.bible, false, BIBLE_MAX);
        if self.default_budget_cap.is_some_and(UsdMicros::is_negative) {
            out.push(ValidationError::new(
                "defaultBudgetCap",
                "defaultBudgetCap.negative",
            ));
        }

        check_unique(
            out,
            "characters",
            "id",
            self.characters.iter().map(|c| Some(c.id)),
        );
        check_unique(
            out,
            "characters",
            "name",
            self.characters.iter().map(|c| name_key(&c.name)),
        );
        for (i, character) in self.characters.iter().enumerate() {
            character.check(&index("characters", i), out);
        }

        check_unique(out, "sets", "id", self.sets.iter().map(|s| Some(s.id)));
        check_unique(
            out,
            "sets",
            "name",
            self.sets.iter().map(|s| name_key(&s.name)),
        );
        for (i, set) in self.sets.iter().enumerate() {
            set.check(&index("sets", i), out);
        }

        if let Some(branding) = &self.branding {
            branding.check("branding", out);
        }

        check_count(
            out,
            "",
            "backgroundMusic",
            self.background_music.len(),
            0,
            BACKGROUND_MUSIC_MAX,
        );
        for (i, track) in self.background_music.iter().enumerate() {
            track.check(&index("backgroundMusic", i), out);
        }
    }
}

/// Case-insensitive uniqueness key of a name; blank names are reported as empty instead.
fn name_key(name: &str) -> Option<String> {
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_lowercase())
}

// ---------------------------------------------------------------------------------------------
// Characters and voices
// ---------------------------------------------------------------------------------------------

/// A recurring character.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Character {
    /// Identifier.
    pub id: CharacterId,
    /// Name, 1–40 characters, unique in the series (case-insensitive).
    pub name: String,
    /// Appearance and personality, at most 1000 characters; injected in prompts.
    #[serde(default)]
    pub description: String,
    /// 1–8 reference images (`characters/<id>/ref-NN.<ext>`).
    #[serde(default)]
    pub reference_images: Vec<AssetPath>,
    /// Voice; required before voice generation (checked by the pipeline, not by `validate`).
    #[serde(default)]
    pub voice: Option<VoiceAssignment>,
}

impl Character {
    /// A new character without images nor voice.
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            id: CharacterId::new(),
            name: name.into(),
            description: description.into(),
            reference_images: Vec::new(),
            voice: None,
        }
    }

    /// Checks the character on its own (paths are relative to the character).
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_text(out, base, "name", &self.name, true, CHARACTER_NAME_MAX);
        check_text(
            out,
            base,
            "description",
            &self.description,
            false,
            CHARACTER_DESCRIPTION_MAX,
        );
        check_count(
            out,
            base,
            "referenceImages",
            self.reference_images.len(),
            *CHARACTER_IMAGES.start(),
            *CHARACTER_IMAGES.end(),
        );
        if let Some(voice) = &self.voice {
            voice.check(&join(base, "voice"), out);
        }
    }
}

/// The voice a character speaks with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct VoiceAssignment {
    /// Provider that serves the voice.
    pub provider: ProviderId,
    /// Voice identifier at the provider.
    pub voice_id: String,
    /// Human-readable voice name.
    pub voice_name: String,
    /// Where the voice comes from.
    pub origin: VoiceOrigin,
    /// Synthesis settings.
    #[serde(default)]
    pub settings: VoiceSettings,
    /// The catalog model (`modelId`, of `provider`) this voice is bound to. `None` means any
    /// voice model of the provider (ElevenLabs). A service with several engines whose voices are
    /// not interchangeable (the local `voix` service: `voxtral` and `ming`) sets it, and the
    /// voice is then only ever sent to that model. Files written before this field existed read
    /// as `None`, and `None` is not written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl VoiceAssignment {
    /// A library voice with default settings.
    pub fn library(
        provider: ProviderId,
        voice_id: impl Into<String>,
        voice_name: impl Into<String>,
    ) -> Self {
        Self {
            provider,
            voice_id: voice_id.into(),
            voice_name: voice_name.into(),
            origin: VoiceOrigin::Library,
            settings: VoiceSettings::default(),
            model: None,
        }
    }

    /// The same voice, bound to the catalog model `model_id` of its provider (see
    /// [`model`](Self::model)).
    #[must_use]
    pub fn with_model(mut self, model_id: impl Into<String>) -> Self {
        self.model = Some(model_id.into());
        self
    }

    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_text(out, base, "voiceId", &self.voice_id, true, usize::MAX);
        if let Some(model) = &self.model {
            check_text(out, base, "model", model, true, usize::MAX);
        }
        self.origin.check(&join(base, "origin"), out);
        self.settings.check(&join(base, "settings"), out);
    }
}

/// Origin of a voice. JSON: `{"kind":"Library"}`, `{"kind":"Designed","description":"…"}`,
/// `{"kind":"Cloned","consent":{…}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum VoiceOrigin {
    /// Picked from the provider's voice library.
    Library,
    /// Designed from a text description (at most 1000 characters).
    Designed {
        /// The description the voice was designed from.
        description: String,
    },
    /// Cloned from samples, with the consent of the person (mandatory).
    Cloned {
        /// Proof of consent and the copied samples.
        consent: CloneConsent,
    },
}

impl VoiceOrigin {
    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        match self {
            Self::Library => {}
            Self::Designed { description } => {
                check_text(
                    out,
                    base,
                    "description",
                    description,
                    true,
                    DESIGNED_VOICE_DESCRIPTION_MAX,
                );
            }
            Self::Cloned { consent } => consent.check(&join(base, "consent"), out),
        }
    }
}

/// Consent recorded before any voice cloning. Samples are copied to
/// `characters/<id>/voice-samples/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct CloneConsent {
    /// Whose voice is cloned.
    pub person_name: String,
    /// When the user confirmed they have this person's consent.
    pub confirmed_at: Timestamp,
    /// The audio samples (at least one).
    pub sample_files: Vec<AssetPath>,
}

impl CloneConsent {
    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_text(out, base, "personName", &self.person_name, true, usize::MAX);
        check_count(
            out,
            base,
            "sampleFiles",
            self.sample_files.len(),
            1,
            usize::MAX,
        );
    }
}

/// Voice synthesis settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceSettings {
    /// Stability, `0..=1`.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub stability: f32,
    /// Similarity boost, `0..=1`.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub similarity: f32,
    /// Style exaggeration, `0..=1`.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub style: f32,
    /// Speaking speed, `0.7..=1.2`.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub speed: f32,
}

impl Default for VoiceSettings {
    /// The provider's usual neutral defaults (stability 0.5, similarity 0.75, style 0, speed 1).
    fn default() -> Self {
        Self {
            stability: 0.5,
            similarity: 0.75,
            style: 0.0,
            speed: 1.0,
        }
    }
}

impl VoiceSettings {
    /// Checks the four bounds.
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_range(out, base, "stability", self.stability, 0.0, 1.0);
        check_range(out, base, "similarity", self.similarity, 0.0, 1.0);
        check_range(out, base, "style", self.style, 0.0, 1.0);
        check_range(out, base, "speed", self.speed, 0.7, 1.2);
    }
}

// ---------------------------------------------------------------------------------------------
// Sets
// ---------------------------------------------------------------------------------------------

/// A recurring set (decor), e.g. « Salon au rideau jaune ».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SetLocation {
    /// Identifier.
    pub id: SetId,
    /// Name, 1–60 characters, unique in the series (case-insensitive).
    pub name: String,
    /// Description, at most 1000 characters.
    #[serde(default)]
    pub description: String,
    /// 1–6 reference images (`sets/<id>/ref-NN.<ext>`).
    #[serde(default)]
    pub reference_images: Vec<AssetPath>,
}

impl SetLocation {
    /// A new set without images.
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            id: SetId::new(),
            name: name.into(),
            description: description.into(),
            reference_images: Vec::new(),
        }
    }

    /// Checks the set on its own.
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_text(out, base, "name", &self.name, true, SET_NAME_MAX);
        check_text(
            out,
            base,
            "description",
            &self.description,
            false,
            SET_DESCRIPTION_MAX,
        );
        check_count(
            out,
            base,
            "referenceImages",
            self.reference_images.len(),
            *SET_IMAGES.start(),
            *SET_IMAGES.end(),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Branding
// ---------------------------------------------------------------------------------------------

/// Channel branding. Intro and end card are full video segments of the timeline: their sound is
/// never mixed under a line and the background music is muted during them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct Branding {
    /// Logo overlay.
    pub logo: Option<Logo>,
    /// Intro segment.
    pub intro: Option<Intro>,
    /// End card segment.
    pub end_card: Option<EndCard>,
    /// Imported branding audio files (`branding/audio-NN.<ext>`), e.g. the channel jingle.
    pub audio_files: Vec<AssetPath>,
}

impl Branding {
    /// Checks the branding on its own.
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        if let Some(logo) = &self.logo {
            logo.check(&join(base, "logo"), out);
        }
        if let Some(intro) = &self.intro {
            intro.check(&join(base, "intro"), out);
        }
        if let Some(end_card) = &self.end_card {
            end_card.check(&join(base, "endCard"), out);
        }
    }
}

/// Corner of the frame a logo is pinned to (inside the TikTok safe zone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum LogoPosition {
    /// Top left (default).
    #[default]
    TopLeft,
    /// Top right.
    TopRight,
    /// Bottom left.
    BottomLeft,
    /// Bottom right.
    BottomRight,
}

/// Logo overlay. Defaults: `TopLeft`, opacity 0.85, 18 % of the frame width.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Logo {
    /// The logo image (`branding/logo.<ext>`).
    pub image: AssetPath,
    /// Corner.
    #[serde(default)]
    pub position: LogoPosition,
    /// Opacity, `0..=1`.
    #[serde(default = "Logo::default_opacity")]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub opacity: f32,
    /// Width as a percentage of the frame width, `(0, 100]`.
    #[serde(default = "Logo::default_width_pct")]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub width_pct: f32,
}

impl Logo {
    /// Default opacity.
    pub const DEFAULT_OPACITY: f32 = 0.85;
    /// Default width, in percent of the frame width.
    pub const DEFAULT_WIDTH_PCT: f32 = 18.0;

    fn default_opacity() -> f32 {
        Self::DEFAULT_OPACITY
    }

    fn default_width_pct() -> f32 {
        Self::DEFAULT_WIDTH_PCT
    }

    /// A logo with the default placement.
    #[must_use]
    pub fn new(image: AssetPath) -> Self {
        Self {
            image,
            position: LogoPosition::default(),
            opacity: Self::DEFAULT_OPACITY,
            width_pct: Self::DEFAULT_WIDTH_PCT,
        }
    }

    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_range(out, base, "opacity", self.opacity, 0.0, 1.0);
        check_positive(out, base, "widthPct", self.width_pct, Some(100.0));
    }
}

/// Where the intro segment is inserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum IntroPosition {
    /// After the first shot, so the hook stays first (default).
    #[default]
    AfterFirstShot,
    /// Before everything.
    Start,
}

/// Intro segment: a still image or a short video, optionally with an audio clip.
// Reading is done by `IntroOnDisk` (it also accepts the legacy `image` key); the `serde`
// attributes here describe the shape for `Serialize` and for the TypeScript bindings.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Intro {
    /// The intro media (`branding/intro.<ext>`): a still image or a short video (its own sound
    /// is never used). Documents written before 2026-11-26 call this field `image`: they still
    /// load, and are written back with `media`.
    pub media: AssetPath,
    /// Optional audio excerpt.
    #[serde(default)]
    pub audio: Option<AudioClip>,
    /// Duration in seconds: the clip length if there is audio, else 3 s.
    #[serde(default = "Intro::default_duration_s")]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub duration_s: f32,
    /// Insertion point.
    #[serde(default)]
    pub position: IntroPosition,
}

impl Intro {
    /// Duration without audio.
    pub const DEFAULT_DURATION_S: f32 = 3.0;

    fn default_duration_s() -> f32 {
        Self::DEFAULT_DURATION_S
    }

    /// An intro whose duration follows the clip (or 3 s without audio).
    #[must_use]
    pub fn new(media: AssetPath, audio: Option<AudioClip>) -> Self {
        let duration_s = audio
            .as_ref()
            .map_or(Self::DEFAULT_DURATION_S, AudioClip::duration_s);
        Self {
            media,
            audio,
            duration_s,
            position: IntroPosition::default(),
        }
    }

    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_positive(out, base, "durationS", self.duration_s, None);
        if let Some(audio) = &self.audio {
            audio.check(&join(base, "audio"), out);
        }
    }
}

/// How an [`Intro`] is read: the media is `media`, or `image` in the documents written before
/// 2026-11-26.
///
/// `#[serde(alias = "image")]` on [`Intro`] itself would do the same, but `specta` turns an
/// alias into a TypeScript union (`{ media } | { image }`) that the interface would have to
/// narrow everywhere; the bindings must say `media`, the only key that is ever written.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IntroOnDisk {
    #[serde(alias = "image")]
    media: AssetPath,
    #[serde(default)]
    audio: Option<AudioClip>,
    #[serde(default = "Intro::default_duration_s")]
    duration_s: f32,
    #[serde(default)]
    position: IntroPosition,
}

impl<'de> Deserialize<'de> for Intro {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let IntroOnDisk {
            media,
            audio,
            duration_s,
            position,
        } = IntroOnDisk::deserialize(deserializer)?;
        Ok(Self {
            media,
            audio,
            duration_s,
            position,
        })
    }
}

/// End card segment: a still image or a short video (fitted to 1080×1920, blurred background if
/// the ratio differs), optionally with an audio clip.
// Reading is done by `EndCardOnDisk` (it also accepts the legacy `image` key); the `serde`
// attributes here describe the shape for `Serialize` and for the TypeScript bindings.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct EndCard {
    /// The end card media (`branding/endcard.<ext>`): a still image or a short video (its own
    /// sound is never used). Documents written before 2026-11-26 call this field `image`: they
    /// still load, and are written back with `media`.
    pub media: AssetPath,
    /// Optional audio excerpt.
    #[serde(default)]
    pub audio: Option<AudioClip>,
    /// Duration in seconds: the clip length if there is audio, else 2 s.
    #[serde(default = "EndCard::default_duration_s")]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub duration_s: f32,
}

impl EndCard {
    /// Duration without audio.
    pub const DEFAULT_DURATION_S: f32 = 2.0;

    fn default_duration_s() -> f32 {
        Self::DEFAULT_DURATION_S
    }

    /// An end card whose duration follows the clip (or 2 s without audio).
    #[must_use]
    pub fn new(media: AssetPath, audio: Option<AudioClip>) -> Self {
        let duration_s = audio
            .as_ref()
            .map_or(Self::DEFAULT_DURATION_S, AudioClip::duration_s);
        Self {
            media,
            audio,
            duration_s,
        }
    }

    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_positive(out, base, "durationS", self.duration_s, None);
        if let Some(audio) = &self.audio {
            audio.check(&join(base, "audio"), out);
        }
    }
}

/// How an [`EndCard`] is read: the media is `media`, or `image` in the documents written before
/// 2026-11-26 (see [`IntroOnDisk`] for why this is not a plain serde alias).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndCardOnDisk {
    #[serde(alias = "image")]
    media: AssetPath,
    #[serde(default)]
    audio: Option<AudioClip>,
    #[serde(default = "EndCard::default_duration_s")]
    duration_s: f32,
}

impl<'de> Deserialize<'de> for EndCard {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let EndCardOnDisk {
            media,
            audio,
            duration_s,
        } = EndCardOnDisk::deserialize(deserializer)?;
        Ok(Self {
            media,
            audio,
            duration_s,
        })
    }
}

/// An excerpt of an imported branding audio file: `0 <= inS < outS <= file duration`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct AudioClip {
    /// The branding audio file (`branding/audio-NN.<ext>`).
    pub file: AssetPath,
    /// Start of the excerpt, in seconds.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub in_s: f32,
    /// End of the excerpt, in seconds.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub out_s: f32,
    /// Fade-out length, in seconds (default 0.3).
    #[serde(default = "AudioClip::default_fade_out_s")]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub fade_out_s: f32,
}

impl AudioClip {
    /// Default fade-out length.
    pub const DEFAULT_FADE_OUT_S: f32 = 0.3;

    fn default_fade_out_s() -> f32 {
        Self::DEFAULT_FADE_OUT_S
    }

    /// An excerpt with the default fade-out.
    #[must_use]
    pub fn new(file: AssetPath, in_s: f32, out_s: f32) -> Self {
        Self {
            file,
            in_s,
            out_s,
            fade_out_s: Self::DEFAULT_FADE_OUT_S,
        }
    }

    /// Length of the excerpt in seconds.
    #[must_use]
    pub fn duration_s(&self) -> f32 {
        self.out_s - self.in_s
    }

    /// Checks `0 <= inS < outS` and `0 <= fadeOutS <= duration` (the file length is unknown here).
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    /// Same as [`validate`](Self::validate), plus `outS <= file_duration_s`.
    pub fn validate_with_file_duration(&self, file_duration_s: f32) -> ValidationResult {
        run(|out| {
            self.check("", out);
            if self.out_s > file_duration_s {
                out.push(
                    ValidationError::new("outS", "outS.exceedsFile")
                        .with_param("fileDurationS", file_duration_s)
                        .with_param("value", self.out_s),
                );
            }
        })
    }

    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_range(out, base, "inS", self.in_s, 0.0, f32::MAX);
        if self.out_s.is_nan() || self.out_s <= self.in_s {
            out.push(
                ValidationError::new(join(base, "outS"), "outS.outOfRange")
                    .with_param("exclusiveMin", self.in_s)
                    .with_param("value", self.out_s),
            );
        } else {
            check_range(
                out,
                base,
                "fadeOutS",
                self.fade_out_s,
                0.0,
                self.duration_s(),
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Background music
// ---------------------------------------------------------------------------------------------

/// A background music track of the series (instrumental).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct BackgroundMusic {
    /// The audio file (`music/music-NN.<ext>`).
    pub file: AssetPath,
    /// Display title.
    pub title: String,
    /// Imported (with rights) or generated.
    pub origin: MusicOrigin,
}

impl BackgroundMusic {
    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        self.origin.check(&join(base, "origin"), out);
    }
}

/// Origin of a music track. JSON: `{"kind":"Imported","rightsConfirmed":true}` or
/// `{"kind":"Generated","takeId":"…"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum MusicOrigin {
    /// Imported by the user, who must have ticked « j'ai les droits ».
    Imported {
        /// Must be `true`.
        rights_confirmed: bool,
    },
    /// Generated by a music model.
    Generated {
        /// The take that produced the file.
        take_id: TakeId,
    },
}

impl MusicOrigin {
    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        if let Self::Imported {
            rights_confirmed: false,
        } = self
        {
            out.push(ValidationError::new(
                join(base, "rightsConfirmed"),
                "rightsConfirmed.required",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn img(n: u32) -> AssetPath {
        AssetPath::new(format!("characters/c/ref-{n:02}.png")).unwrap()
    }

    fn character(name: &str) -> Character {
        let mut c = Character::new(name, "A grumpy guy");
        c.reference_images = vec![img(1)];
        c
    }

    fn set(name: &str) -> SetLocation {
        let mut s = SetLocation::new(name, "Yellow curtain");
        s.reference_images = vec![AssetPath::new("sets/s/ref-01.png").unwrap()];
        s
    }

    fn valid_series() -> Series {
        let mut s = Series::new("Mr Lonely Comedy", LanguageTag::default());
        s.characters = vec![character("Mr Lonely"), character("Pink")];
        s.sets = vec![set("Salon")];
        s
    }

    fn codes(result: ValidationResult) -> Vec<(String, String)> {
        match result {
            Ok(()) => vec![],
            Err(errors) => errors.into_iter().map(|e| (e.path, e.code)).collect(),
        }
    }

    fn has(result: ValidationResult, path: &str, code: &str) -> bool {
        codes(result).contains(&(path.to_owned(), code.to_owned()))
    }

    #[test]
    fn new_series_has_documented_defaults() {
        let s = Series::new("Mr Lonely Comedy", LanguageTag::default());
        assert_eq!(s.schema_version, SchemaVersion::CURRENT);
        assert_eq!(s.language.as_str(), "fr-FR");
        assert_eq!(s.bible, "");
        assert_eq!(s.style, VisualStyle::default());
        assert!(s.characters.is_empty() && s.sets.is_empty());
        assert!(s.branding.is_none() && s.background_music.is_empty());
        assert!(s.default_budget_cap.is_none());
        assert_eq!(s.created_at, s.updated_at);
    }

    #[test]
    fn a_complete_series_is_valid() {
        assert_eq!(valid_series().validate(), Ok(()));
    }

    #[test]
    fn json_is_camel_case_and_roundtrips() {
        let mut s = valid_series();
        s.bible = "Mr Lonely is blasé.".into();
        s.default_budget_cap = Some(UsdMicros::from_dollars(10));
        s.characters[0].voice = Some(VoiceAssignment::library(
            ProviderId::new("elevenlabs").unwrap(),
            "v1",
            "Roger",
        ));
        let json = serde_json::to_value(&s).unwrap();
        for key in [
            "schemaVersion",
            "id",
            "name",
            "language",
            "style",
            "bible",
            "defaultBudgetCap",
            "characters",
            "sets",
            "branding",
            "backgroundMusic",
            "createdAt",
            "updatedAt",
        ] {
            assert!(json.get(key).is_some(), "missing key {key}");
        }
        assert_eq!(
            json["characters"][0]["referenceImages"][0],
            "characters/c/ref-01.png"
        );
        assert_eq!(json["characters"][0]["voice"]["voiceId"], "v1");
        assert_eq!(
            json["characters"][0]["voice"]["origin"],
            json!({"kind": "Library"})
        );
        let back: Series = serde_json::from_value(json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn older_files_without_later_fields_still_load() {
        let s = valid_series();
        let mut json = serde_json::to_value(&s).unwrap();
        let obj = json.as_object_mut().unwrap();
        for key in [
            "bible",
            "sets",
            "branding",
            "backgroundMusic",
            "defaultBudgetCap",
        ] {
            obj.remove(key);
        }
        let back: Series = serde_json::from_value(json).unwrap();
        assert_eq!(back.bible, "");
        assert!(
            back.sets.is_empty() && back.branding.is_none() && back.background_music.is_empty()
        );
    }

    #[test]
    fn series_name_is_1_to_80_chars() {
        let mut s = valid_series();
        s.name = "   ".into();
        assert!(has(s.validate(), "name", "name.empty"));
        s.name = "x".repeat(80);
        assert_eq!(s.validate(), Ok(()));
        s.name = "é".repeat(81);
        assert!(has(s.validate(), "name", "name.tooLong"));
    }

    #[test]
    fn style_and_bible_bounds() {
        let mut s = valid_series();
        s.style.prompt = "p".repeat(2000);
        s.bible = "b".repeat(6000);
        s.style.images = (1..=6).map(img).collect();
        assert_eq!(s.validate(), Ok(()));
        s.style.prompt.push('p');
        s.bible.push('b');
        s.style.images.push(img(7));
        let r = s.validate();
        assert!(has(r.clone(), "style.prompt", "prompt.tooLong"));
        assert!(has(r.clone(), "bible", "bible.tooLong"));
        assert!(has(r, "style.images", "images.tooMany"));
    }

    #[test]
    fn default_budget_cap_cannot_be_negative() {
        let mut s = valid_series();
        s.default_budget_cap = Some(UsdMicros::new(-1));
        assert!(has(
            s.validate(),
            "defaultBudgetCap",
            "defaultBudgetCap.negative"
        ));
        s.default_budget_cap = Some(UsdMicros::ZERO);
        assert_eq!(s.validate(), Ok(()));
    }

    #[test]
    fn character_names_are_unique_case_insensitively() {
        let mut s = valid_series();
        s.characters.push(character("  mr LONELY "));
        let r = s.validate();
        assert_eq!(
            codes(r),
            vec![("characters[2].name".to_owned(), "name.duplicate".to_owned())]
        );
    }

    #[test]
    fn character_bounds() {
        let mut s = valid_series();
        s.characters[1].name = String::new();
        s.characters[0].name = "n".repeat(41);
        s.characters[0].description = "d".repeat(1001);
        let r = s.validate();
        assert!(has(r.clone(), "characters[1].name", "name.empty"));
        assert!(has(r.clone(), "characters[0].name", "name.tooLong"));
        assert!(has(r, "characters[0].description", "description.tooLong"));
    }

    #[test]
    fn character_reference_images_are_1_to_8() {
        let mut s = valid_series();
        s.characters[0].reference_images.clear();
        assert!(has(
            s.validate(),
            "characters[0].referenceImages",
            "referenceImages.tooFew"
        ));
        s.characters[0].reference_images = (1..=8).map(img).collect();
        assert_eq!(s.validate(), Ok(()));
        s.characters[0].reference_images.push(img(9));
        assert!(has(
            s.validate(),
            "characters[0].referenceImages",
            "referenceImages.tooMany"
        ));
    }

    #[test]
    fn character_ids_must_be_unique() {
        let mut s = valid_series();
        s.characters[1].id = s.characters[0].id;
        assert!(has(s.validate(), "characters[1].id", "id.duplicate"));
    }

    #[test]
    fn set_rules() {
        let mut s = valid_series();
        s.sets.push(set("SALON"));
        s.sets[0].description = "d".repeat(1001);
        s.sets[0].name = "n".repeat(61);
        s.sets[0].reference_images = (1..=7)
            .map(|n| AssetPath::new(format!("sets/s/ref-{n:02}.png")).unwrap())
            .collect();
        s.sets[1].reference_images.clear();
        let r = s.validate();
        assert!(has(r.clone(), "sets[0].name", "name.tooLong"));
        assert!(has(r.clone(), "sets[0].description", "description.tooLong"));
        assert!(has(
            r.clone(),
            "sets[0].referenceImages",
            "referenceImages.tooMany"
        ));
        assert!(has(r, "sets[1].referenceImages", "referenceImages.tooFew"));

        let mut s = valid_series();
        s.sets.push(set("salon"));
        assert!(has(s.validate(), "sets[1].name", "name.duplicate"));
    }

    #[test]
    fn voice_settings_bounds() {
        let mut s = valid_series();
        let mut v = VoiceAssignment::library(ProviderId::new("elevenlabs").unwrap(), "v", "Roger");
        v.settings = VoiceSettings {
            stability: 1.01,
            similarity: -0.1,
            style: f32::NAN,
            speed: 1.3,
        };
        s.characters[0].voice = Some(v);
        let r = s.validate();
        for field in ["stability", "similarity", "style", "speed"] {
            assert!(
                has(
                    r.clone(),
                    &format!("characters[0].voice.settings.{field}"),
                    &format!("{field}.outOfRange")
                ),
                "{field}"
            );
        }
        let edge = VoiceSettings {
            stability: 0.0,
            similarity: 1.0,
            style: 0.0,
            speed: 0.7,
        };
        assert_eq!(edge.validate(), Ok(()));
        assert_eq!(VoiceSettings { speed: 1.2, ..edge }.validate(), Ok(()));
    }

    #[test]
    fn voice_settings_default_to_neutral_values() {
        let d = VoiceSettings::default();
        assert_eq!(d.validate(), Ok(()));
        assert_eq!(d.speed, 1.0);
    }

    #[test]
    fn voice_origin_json_shapes() {
        assert_eq!(
            serde_json::to_value(VoiceOrigin::Library).unwrap(),
            json!({"kind": "Library"})
        );
        assert_eq!(
            serde_json::to_value(VoiceOrigin::Designed {
                description: "deep".into()
            })
            .unwrap(),
            json!({"kind": "Designed", "description": "deep"})
        );
        let consent = CloneConsent {
            person_name: "Jane".into(),
            confirmed_at: "2026-11-25T22:00:00Z".parse().unwrap(),
            sample_files: vec![AssetPath::new("characters/c/voice-samples/s1.mp3").unwrap()],
        };
        let json = serde_json::to_value(VoiceOrigin::Cloned {
            consent: consent.clone(),
        })
        .unwrap();
        assert_eq!(
            json,
            json!({"kind": "Cloned", "consent": {
                "personName": "Jane",
                "confirmedAt": "2026-11-25T22:00:00Z",
                "sampleFiles": ["characters/c/voice-samples/s1.mp3"]
            }})
        );
        assert_eq!(
            serde_json::from_value::<VoiceOrigin>(json).unwrap(),
            VoiceOrigin::Cloned { consent }
        );
    }

    #[test]
    fn a_voice_without_a_model_reads_as_any_model_and_is_written_unchanged() {
        // A file written before the field existed (and ElevenLabs voices today).
        let old = json!({
            "provider": "elevenlabs",
            "voiceId": "voice-123",
            "voiceName": "Roger",
            "origin": {"kind": "Library"},
            "settings": {"stability": 0.5, "similarity": 0.75, "style": 0.0, "speed": 1.0}
        });
        let voice: VoiceAssignment = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(voice.model, None);
        assert_eq!(serde_json::to_value(&voice).unwrap(), old);

        let library = VoiceAssignment::library(ProviderId::new("elevenlabs").unwrap(), "v", "R");
        assert_eq!(library.model, None);
        assert!(
            serde_json::to_value(&library)
                .unwrap()
                .get("model")
                .is_none()
        );
    }

    #[test]
    fn a_voice_bound_to_a_model_round_trips() {
        let provider = ProviderId::new("voix").unwrap();
        let voice = VoiceAssignment::library(provider, "voxtral:fr_female", "Voxtral")
            .with_model("voxtral");
        assert_eq!(voice.model.as_deref(), Some("voxtral"));
        let json = serde_json::to_value(&voice).unwrap();
        assert_eq!(json["model"], "voxtral");
        assert_eq!(
            serde_json::from_value::<VoiceAssignment>(json).unwrap(),
            voice
        );
    }

    #[test]
    fn a_voice_model_cannot_be_empty() {
        let provider = ProviderId::new("voix").unwrap();
        for bad in ["", "   "] {
            let mut s = valid_series();
            s.characters[0].voice = Some(
                VoiceAssignment::library(provider.clone(), "ming:style:x", "Ming").with_model(bad),
            );
            assert!(
                has(s.validate(), "characters[0].voice.model", "model.empty"),
                "{bad:?}"
            );
        }
        let mut s = valid_series();
        s.characters[0].voice =
            Some(VoiceAssignment::library(provider, "ming:style:x", "Ming").with_model("ming"));
        assert_eq!(s.validate(), Ok(()));
    }

    #[test]
    fn designed_and_cloned_voices_are_validated() {
        let mut s = valid_series();
        let provider = ProviderId::new("elevenlabs").unwrap();
        let mut designed = VoiceAssignment::library(provider.clone(), "v", "Roger");
        designed.origin = VoiceOrigin::Designed {
            description: "d".repeat(1001),
        };
        s.characters[0].voice = Some(designed);
        let mut cloned = VoiceAssignment::library(provider, "v", "Roger");
        cloned.origin = VoiceOrigin::Cloned {
            consent: CloneConsent {
                person_name: " ".into(),
                confirmed_at: now(),
                sample_files: vec![],
            },
        };
        s.characters[1].voice = Some(cloned);
        let r = s.validate();
        assert!(has(
            r.clone(),
            "characters[0].voice.origin.description",
            "description.tooLong"
        ));
        assert!(has(
            r.clone(),
            "characters[1].voice.origin.consent.personName",
            "personName.empty"
        ));
        assert!(has(
            r,
            "characters[1].voice.origin.consent.sampleFiles",
            "sampleFiles.tooFew"
        ));
    }

    #[test]
    fn audio_clip_rules() {
        let file = AssetPath::new("branding/audio-01.mp3").unwrap();
        let ok = AudioClip::new(file.clone(), 1.0, 4.0);
        assert_eq!(ok.fade_out_s, 0.3);
        assert_eq!(ok.duration_s(), 3.0);
        assert_eq!(ok.validate(), Ok(()));
        assert_eq!(AudioClip::new(file.clone(), 0.0, 0.5).validate(), Ok(()));

        for (in_s, out_s) in [(-0.1, 1.0), (2.0, 2.0), (3.0, 2.0), (f32::NAN, 1.0)] {
            assert!(
                AudioClip::new(file.clone(), in_s, out_s)
                    .validate()
                    .is_err(),
                "{in_s}..{out_s}"
            );
        }
        let r = AudioClip::new(file.clone(), 2.0, 2.0).validate();
        assert!(has(r, "outS", "outS.outOfRange"));
        let mut c = AudioClip::new(file.clone(), 0.0, 1.0);
        c.fade_out_s = 1.5;
        assert!(has(c.validate(), "fadeOutS", "fadeOutS.outOfRange"));
        c.fade_out_s = -0.1;
        assert!(has(c.validate(), "fadeOutS", "fadeOutS.outOfRange"));

        let clip = AudioClip::new(file, 1.0, 4.0);
        assert_eq!(clip.validate_with_file_duration(4.0), Ok(()));
        assert!(has(
            clip.validate_with_file_duration(3.9),
            "outS",
            "outS.exceedsFile"
        ));
    }

    #[test]
    fn branding_defaults_apply_to_partial_json() {
        let logo: Logo = serde_json::from_value(json!({"image": "branding/logo.png"})).unwrap();
        assert_eq!(logo.position, LogoPosition::TopLeft);
        assert_eq!(logo.opacity, 0.85);
        assert_eq!(logo.width_pct, 18.0);
        assert_eq!(
            logo,
            Logo::new(AssetPath::new("branding/logo.png").unwrap())
        );

        let intro: Intro = serde_json::from_value(json!({"image": "branding/intro.png"})).unwrap();
        assert_eq!(intro.duration_s, 3.0);
        assert_eq!(intro.position, IntroPosition::AfterFirstShot);
        assert!(intro.audio.is_none());

        let end: EndCard =
            serde_json::from_value(json!({"image": "branding/endcard.png"})).unwrap();
        assert_eq!(end.duration_s, 2.0);

        let clip = AudioClip::new(AssetPath::new("branding/audio-01.mp3").unwrap(), 1.0, 3.5);
        let intro = Intro::new(
            AssetPath::new("branding/intro.png").unwrap(),
            Some(clip.clone()),
        );
        assert_eq!(
            intro.duration_s, 2.5,
            "defaults to the clip length when there is an audio clip"
        );
        let end = EndCard::new(AssetPath::new("branding/endcard.png").unwrap(), Some(clip));
        assert_eq!(end.duration_s, 2.5);
    }

    #[test]
    fn branding_json_names() {
        let branding = Branding {
            logo: Some(Logo::new(AssetPath::new("branding/logo.png").unwrap())),
            intro: Some(Intro::new(
                AssetPath::new("branding/intro.png").unwrap(),
                None,
            )),
            end_card: Some(EndCard::new(
                AssetPath::new("branding/endcard.png").unwrap(),
                None,
            )),
            audio_files: vec![AssetPath::new("branding/audio-01.mp3").unwrap()],
        };
        let json = serde_json::to_value(&branding).unwrap();
        assert_eq!(json["logo"]["position"], "TopLeft");
        assert_eq!(json["logo"]["widthPct"], 18.0);
        assert_eq!(json["intro"]["position"], "AfterFirstShot");
        assert_eq!(json["intro"]["durationS"], 3.0);
        assert_eq!(json["endCard"]["durationS"], 2.0);
        assert_eq!(json["audioFiles"][0], "branding/audio-01.mp3");
        assert_eq!(serde_json::from_value::<Branding>(json).unwrap(), branding);
    }

    #[test]
    fn intro_and_end_card_read_the_legacy_image_key() {
        // Before 2026-11-26 the media of the intro and of the end card was called `image`.
        let intro: Intro = serde_json::from_value(json!({"image": "branding/intro.png"})).unwrap();
        assert_eq!(intro.media.as_str(), "branding/intro.png");
        let end: EndCard =
            serde_json::from_value(json!({"image": "branding/endcard.jpg"})).unwrap();
        assert_eq!(end.media.as_str(), "branding/endcard.jpg");

        let branding: Branding = serde_json::from_value(json!({
            "intro": {"image": "branding/intro.png", "durationS": 2.5},
            "endCard": {"image": "branding/endcard.png"},
        }))
        .unwrap();
        assert_eq!(branding.intro.unwrap().media.as_str(), "branding/intro.png");
        assert_eq!(
            branding.end_card.unwrap().media.as_str(),
            "branding/endcard.png"
        );

        // The new key reads too.
        let intro: Intro = serde_json::from_value(json!({"media": "branding/intro.mp4"})).unwrap();
        assert_eq!(intro.media.as_str(), "branding/intro.mp4");
    }

    #[test]
    fn intro_and_end_card_are_written_with_media_never_image() {
        let branding = Branding {
            logo: Some(Logo::new(AssetPath::new("branding/logo.png").unwrap())),
            intro: Some(Intro::new(
                AssetPath::new("branding/intro.mp4").unwrap(),
                None,
            )),
            end_card: Some(EndCard::new(
                AssetPath::new("branding/endcard.png").unwrap(),
                None,
            )),
            audio_files: vec![],
        };
        let json = serde_json::to_value(&branding).unwrap();
        assert_eq!(json["intro"]["media"], "branding/intro.mp4");
        assert_eq!(json["endCard"]["media"], "branding/endcard.png");
        assert!(json["intro"].get("image").is_none(), "{json}");
        assert!(json["endCard"].get("image").is_none(), "{json}");
        assert_eq!(
            json["logo"]["image"], "branding/logo.png",
            "the logo keeps `image`"
        );
        assert!(json["logo"].get("media").is_none(), "{json}");

        // A legacy document is rewritten with the new key (read `image`, write `media`).
        let legacy = json!({
            "intro": {"image": "branding/intro.png", "audio": null, "durationS": 3.0,
                      "position": "AfterFirstShot"},
            "endCard": {"image": "branding/endcard.png", "audio": null, "durationS": 2.0},
            "audioFiles": [],
        });
        let read: Branding = serde_json::from_value(legacy).unwrap();
        let rewritten = serde_json::to_value(&read).unwrap();
        assert_eq!(rewritten["intro"]["media"], "branding/intro.png");
        assert_eq!(rewritten["endCard"]["media"], "branding/endcard.png");
        assert!(rewritten["intro"].get("image").is_none(), "{rewritten}");
        assert!(rewritten["endCard"].get("image").is_none(), "{rewritten}");
        assert_eq!(serde_json::from_value::<Branding>(rewritten).unwrap(), read);
    }

    #[test]
    fn branding_rules() {
        let image = AssetPath::new("branding/logo.png").unwrap();
        let mut logo = Logo::new(image.clone());
        logo.opacity = 1.2;
        logo.width_pct = 0.0;
        let bad_clip = AudioClip::new(AssetPath::new("branding/audio-01.mp3").unwrap(), 3.0, 1.0);
        let mut intro = Intro::new(image.clone(), Some(bad_clip.clone()));
        intro.duration_s = 0.0;
        let mut end = EndCard::new(image, Some(bad_clip));
        end.duration_s = -1.0;
        let mut s = valid_series();
        s.branding = Some(Branding {
            logo: Some(logo),
            intro: Some(intro),
            end_card: Some(end),
            audio_files: vec![],
        });
        let r = s.validate();
        assert!(has(
            r.clone(),
            "branding.logo.opacity",
            "opacity.outOfRange"
        ));
        assert!(has(
            r.clone(),
            "branding.logo.widthPct",
            "widthPct.outOfRange"
        ));
        assert!(has(
            r.clone(),
            "branding.intro.durationS",
            "durationS.outOfRange"
        ));
        assert!(has(
            r.clone(),
            "branding.intro.audio.outS",
            "outS.outOfRange"
        ));
        assert!(has(
            r.clone(),
            "branding.endCard.durationS",
            "durationS.outOfRange"
        ));
        assert!(has(r, "branding.endCard.audio.outS", "outS.outOfRange"));
    }

    #[test]
    fn background_music_rules() {
        let take = TakeId::new();
        let track = |n: u32, origin: MusicOrigin| BackgroundMusic {
            file: AssetPath::new(format!("music/music-{n:02}.mp3")).unwrap(),
            title: format!("Track {n}"),
            origin,
        };
        let mut s = valid_series();
        s.background_music = (1..=5)
            .map(|n| {
                track(
                    n,
                    MusicOrigin::Imported {
                        rights_confirmed: true,
                    },
                )
            })
            .collect();
        s.background_music[4].origin = MusicOrigin::Generated { take_id: take };
        assert_eq!(s.validate(), Ok(()));

        s.background_music.push(track(
            6,
            MusicOrigin::Imported {
                rights_confirmed: true,
            },
        ));
        assert!(has(
            s.validate(),
            "backgroundMusic",
            "backgroundMusic.tooMany"
        ));
        s.background_music.pop();
        s.background_music[1].origin = MusicOrigin::Imported {
            rights_confirmed: false,
        };
        assert!(has(
            s.validate(),
            "backgroundMusic[1].origin.rightsConfirmed",
            "rightsConfirmed.required"
        ));

        assert_eq!(
            serde_json::to_value(MusicOrigin::Imported {
                rights_confirmed: true
            })
            .unwrap(),
            json!({"kind": "Imported", "rightsConfirmed": true})
        );
        assert_eq!(
            serde_json::to_value(MusicOrigin::Generated { take_id: take }).unwrap(),
            json!({"kind": "Generated", "takeId": take.to_string()})
        );
    }

    #[test]
    fn all_violations_are_collected() {
        let mut s = valid_series();
        s.name = String::new();
        s.bible = "b".repeat(6001);
        s.characters[0].name = String::new();
        s.characters[1].reference_images.clear();
        s.sets[0].name = String::new();
        let r = codes(s.validate());
        assert_eq!(r.len(), 5, "{r:?}");
    }

    #[test]
    fn lookups() {
        let s = valid_series();
        let id = s.characters[1].id;
        assert_eq!(s.character(id).map(|c| c.name.as_str()), Some("Pink"));
        assert!(s.character(CharacterId::new()).is_none());
        let set_id = s.sets[0].id;
        assert_eq!(s.set(set_id).map(|x| x.name.as_str()), Some("Salon"));
        let mut s = s;
        s.character_mut(id).unwrap().name = "Rose".into();
        assert_eq!(s.characters[1].name, "Rose");
    }

    #[test]
    fn touch_moves_updated_at_only() {
        let mut s = valid_series();
        let created = s.created_at;
        s.updated_at = created - chrono::Duration::days(1);
        s.touch();
        assert!(s.updated_at >= created);
        assert_eq!(s.created_at, created);
    }
}
