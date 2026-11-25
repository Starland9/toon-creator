//! Editing decisions of an episode: music, volumes, subtitles, loudness, branding toggles and
//! cover (data-model.md §5 « EditDecisions »), plus media references and sound-effect cues.
//!
//! `MediaRef` is internally tagged: `{"kind":"Take","takeId":"…"}` or
//! `{"kind":"Asset","path":"media/music-01.mp3"}`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::common::AssetPath;
use crate::ids::{SfxCueId, ShotId, TakeId};
use crate::series::Series;
use crate::validation::{ValidationError, ValidationResult, check_range, check_text, join, run};

const COVER_TITLE_MAX: usize = 60;

/// Reference to a media: a take of the episode or a file of the episode folder (`media/…`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum MediaRef {
    /// A take, by id.
    Take {
        /// The take.
        take_id: TakeId,
    },
    /// A file, by relative path. An imported file requires « j'ai les droits » at import time.
    Asset {
        /// The file.
        path: AssetPath,
    },
}

/// Background music of the episode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct MusicTrack {
    /// The audio.
    pub media: MediaRef,
    /// Volume in dB (default -14).
    #[serde(default = "MusicTrack::default_volume_db")]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub volume_db: f32,
    /// Lower the music under voices (default true).
    #[serde(default = "MusicTrack::default_ducking")]
    pub ducking: bool,
    /// Where in the audio the music starts, in seconds (default 0).
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub start_offset_s: f32,
}

impl MusicTrack {
    /// Default volume.
    pub const DEFAULT_VOLUME_DB: f32 = -14.0;

    fn default_volume_db() -> f32 {
        Self::DEFAULT_VOLUME_DB
    }

    fn default_ducking() -> bool {
        true
    }

    /// A track with the default volume, ducking on, no offset.
    #[must_use]
    pub fn new(media: MediaRef) -> Self {
        Self {
            media,
            volume_db: Self::DEFAULT_VOLUME_DB,
            ducking: true,
            start_offset_s: 0.0,
        }
    }

    fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_range(
            out,
            base,
            "startOffsetS",
            self.start_offset_s,
            0.0,
            f32::MAX,
        );
    }
}

/// A sound effect placed on a shot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SfxCue {
    /// Identifier.
    pub id: SfxCueId,
    /// The sound.
    pub asset: MediaRef,
    /// Position inside the shot, in seconds.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub at_s: f32,
    /// Gain in dB relative to the global effects volume.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub volume_db: f32,
}

impl SfxCue {
    /// A cue at `at_s` seconds with 0 dB gain.
    #[must_use]
    pub fn new(asset: MediaRef, at_s: f32) -> Self {
        Self {
            id: SfxCueId::new(),
            asset,
            at_s,
            volume_db: 0.0,
        }
    }

    /// Checks the cue on its own.
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        check_range(out, base, "atS", self.at_s, 0.0, f32::MAX);
    }
}

/// Subtitle look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum SubtitlePreset {
    /// Big bold TikTok-style captions (default; more presets may be added later).
    #[default]
    TikTokBold,
}

/// Subtitle settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleSettings {
    /// Burn subtitles in (default true).
    pub enabled: bool,
    /// Look.
    pub preset: SubtitlePreset,
    /// Words shown at once (default 3, at least 1).
    pub max_words_per_chunk: u8,
    /// Manually corrected subtitle text, by shot.
    pub overrides: BTreeMap<ShotId, String>,
}

impl Default for SubtitleSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            preset: SubtitlePreset::default(),
            max_words_per_chunk: 3,
            overrides: BTreeMap::new(),
        }
    }
}

/// Which branding elements of the series are applied to this episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct BrandingEnabled {
    /// Logo overlay.
    pub logo: bool,
    /// Intro segment.
    pub intro: bool,
    /// End card segment.
    pub end_card: bool,
}

impl Default for BrandingEnabled {
    fn default() -> Self {
        Self {
            logo: true,
            intro: true,
            end_card: true,
        }
    }
}

/// Cover image choice; `None` = first shot and the episode title.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct CoverSettings {
    /// Shot whose key image is the cover.
    pub shot_id: Option<ShotId>,
    /// Cover title, at most 60 characters.
    pub title: Option<String>,
}

/// Everything the user decides while editing (`episode.json › edit`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct EditDecisions {
    /// Background music; `None` = no music.
    pub music: Option<MusicTrack>,
    /// Voice gain in dB (default 0).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub voice_volume_db: f32,
    /// Sound-effects gain in dB (default -6).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub sfx_volume_db: f32,
    /// Subtitles.
    pub subtitles: SubtitleSettings,
    /// Loudness target in LUFS (default -14).
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub loudness_target_lufs: f32,
    /// Branding toggles.
    pub branding_enabled: BrandingEnabled,
    /// Cover.
    pub cover: CoverSettings,
}

impl Default for EditDecisions {
    fn default() -> Self {
        Self {
            music: None,
            voice_volume_db: 0.0,
            sfx_volume_db: -6.0,
            subtitles: SubtitleSettings::default(),
            loudness_target_lufs: -14.0,
            branding_enabled: BrandingEnabled::default(),
            cover: CoverSettings::default(),
        }
    }
}

impl EditDecisions {
    /// Defaults for a new episode of `series`: each branding element is enabled when the series
    /// has it. (Background music is attached by the pipeline, which knows the usage history.)
    #[must_use]
    pub fn for_series(series: &Series) -> Self {
        let branding = series.branding.as_ref();
        Self {
            branding_enabled: BrandingEnabled {
                logo: branding.is_some_and(|b| b.logo.is_some()),
                intro: branding.is_some_and(|b| b.intro.is_some()),
                end_card: branding.is_some_and(|b| b.end_card.is_some()),
            },
            ..Self::default()
        }
    }

    /// Checks the decisions on their own.
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        if let Some(music) = &self.music {
            music.check(&join(base, "music"), out);
        }
        if self.subtitles.max_words_per_chunk == 0 {
            out.push(
                ValidationError::new(
                    join(&join(base, "subtitles"), "maxWordsPerChunk"),
                    "maxWordsPerChunk.outOfRange",
                )
                .with_param("min", 1),
            );
        }
        if let Some(title) = &self.cover.title {
            check_text(
                out,
                &join(base, "cover"),
                "title",
                title,
                false,
                COVER_TITLE_MAX,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::LanguageTag;
    use crate::series::{Branding, EndCard, Logo};
    use serde_json::json;

    #[test]
    fn defaults_match_the_data_model() {
        let e = EditDecisions::default();
        assert!(e.music.is_none());
        assert_eq!(e.voice_volume_db, 0.0);
        assert_eq!(e.sfx_volume_db, -6.0);
        assert!(e.subtitles.enabled);
        assert_eq!(e.subtitles.preset, SubtitlePreset::TikTokBold);
        assert_eq!(e.subtitles.max_words_per_chunk, 3);
        assert!(e.subtitles.overrides.is_empty());
        assert_eq!(e.loudness_target_lufs, -14.0);
        assert_eq!(
            e.branding_enabled,
            BrandingEnabled {
                logo: true,
                intro: true,
                end_card: true
            }
        );
        assert_eq!(
            e.cover,
            CoverSettings {
                shot_id: None,
                title: None
            }
        );
        assert_eq!(e.validate(), Ok(()));
    }

    #[test]
    fn default_json_shape() {
        assert_eq!(
            serde_json::to_value(EditDecisions::default()).unwrap(),
            json!({
                "music": null,
                "voiceVolumeDb": 0.0,
                "sfxVolumeDb": -6.0,
                "subtitles": {"enabled": true, "preset": "TikTokBold", "maxWordsPerChunk": 3, "overrides": {}},
                "loudnessTargetLufs": -14.0,
                "brandingEnabled": {"logo": true, "intro": true, "endCard": true},
                "cover": {"shotId": null, "title": null}
            })
        );
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let e: EditDecisions = serde_json::from_value(json!({"music": null})).unwrap();
        assert_eq!(e, EditDecisions::default());
        let t: MusicTrack =
            serde_json::from_value(json!({"media": {"kind": "Asset", "path": "media/m.mp3"}}))
                .unwrap();
        assert_eq!(t.volume_db, -14.0);
        assert!(t.ducking);
        assert_eq!(t.start_offset_s, 0.0);
    }

    #[test]
    fn media_ref_json_shapes() {
        let take = TakeId::new();
        let by_take = MediaRef::Take { take_id: take };
        let json = serde_json::to_value(&by_take).unwrap();
        assert_eq!(json, json!({"kind": "Take", "takeId": take.to_string()}));
        assert_eq!(serde_json::from_value::<MediaRef>(json).unwrap(), by_take);
        let by_asset = MediaRef::Asset {
            path: AssetPath::new("media/music-01.mp3").unwrap(),
        };
        assert_eq!(
            serde_json::to_value(&by_asset).unwrap(),
            json!({"kind": "Asset", "path": "media/music-01.mp3"})
        );
        assert!(
            serde_json::from_value::<MediaRef>(json!({"kind": "Asset", "path": "../x"})).is_err()
        );
    }

    #[test]
    fn for_series_enables_what_the_series_has() {
        let mut series = Series::new("S", LanguageTag::default());
        assert_eq!(
            EditDecisions::for_series(&series).branding_enabled,
            BrandingEnabled {
                logo: false,
                intro: false,
                end_card: false
            }
        );
        series.branding = Some(Branding {
            logo: Some(Logo::new(AssetPath::new("branding/logo.png").unwrap())),
            intro: None,
            end_card: Some(EndCard::new(
                AssetPath::new("branding/endcard.png").unwrap(),
                None,
            )),
            audio_files: vec![],
        });
        assert_eq!(
            EditDecisions::for_series(&series).branding_enabled,
            BrandingEnabled {
                logo: true,
                intro: false,
                end_card: true
            }
        );
    }

    #[test]
    fn rules() {
        let mut e = EditDecisions::default();
        e.cover.title = Some("t".repeat(60));
        assert_eq!(e.validate(), Ok(()));
        e.cover.title = Some("é".repeat(61));
        e.subtitles.max_words_per_chunk = 0;
        e.music = Some(MusicTrack {
            media: MediaRef::Asset {
                path: AssetPath::new("media/m.mp3").unwrap(),
            },
            volume_db: -14.0,
            ducking: true,
            start_offset_s: -1.0,
        });
        let errs = e.validate().unwrap_err();
        let got: Vec<_> = errs
            .iter()
            .map(|e| (e.path.as_str(), e.code.as_str()))
            .collect();
        assert!(got.contains(&("cover.title", "title.tooLong")), "{got:?}");
        assert!(
            got.contains(&("subtitles.maxWordsPerChunk", "maxWordsPerChunk.outOfRange")),
            "{got:?}"
        );
        assert!(
            got.contains(&("music.startOffsetS", "startOffsetS.outOfRange")),
            "{got:?}"
        );
        assert_eq!(got.len(), 3);
    }

    #[test]
    fn sfx_cue_json_and_rules() {
        let cue = SfxCue::new(
            MediaRef::Asset {
                path: AssetPath::new("media/sfx-01.mp3").unwrap(),
            },
            1.5,
        );
        assert_eq!(cue.volume_db, 0.0);
        let json = serde_json::to_value(&cue).unwrap();
        assert_eq!(json["atS"], 1.5);
        assert_eq!(json["volumeDb"], 0.0);
        assert_eq!(json["asset"]["kind"], "Asset");
        assert_eq!(serde_json::from_value::<SfxCue>(json).unwrap(), cue);
        let mut bad = cue;
        bad.at_s = -0.5;
        let errs = bad.validate().unwrap_err();
        assert_eq!(
            (errs[0].path.as_str(), errs[0].code.as_str()),
            ("atS", "atS.outOfRange")
        );
    }
}
