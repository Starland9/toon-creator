//! Takes: every generated or imported version of an element of a shot (data-model.md §5 « Take »).
//! Regenerating never erases earlier takes (FR-019).
//!
//! `TakeOrigin` is internally tagged: `{"kind":"Generated","jobId":"…"}`, `{"kind":"Imported"}`,
//! `{"kind":"CacheHit","fromFingerprint":"…"}`.

use serde::{Deserialize, Serialize};

use crate::common::{AssetPath, Capability, Fingerprint, ModelRef, Timestamp, now};
use crate::ids::{JobId, TakeId};
use crate::money::UsdMicros;
use crate::validation::{ValidationError, ValidationResult, check_range, index, join, run};

/// What a take is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum TakeKind {
    /// Speech audio of a line.
    Voice,
    /// Key image of a shot.
    Keyframe,
    /// Silent video clip.
    Video,
    /// Lip-synced clip (video + voice).
    LipSync,
    /// Music.
    Music,
    /// Sound effect.
    Sfx,
}

impl TakeKind {
    /// Every kind.
    pub const ALL: [Self; 6] = [
        Self::Voice,
        Self::Keyframe,
        Self::Video,
        Self::LipSync,
        Self::Music,
        Self::Sfx,
    ];

    /// The capability that produces this kind of take.
    #[must_use]
    pub const fn capability(self) -> Capability {
        match self {
            Self::Voice => Capability::Voice,
            Self::Keyframe => Capability::Image,
            Self::Video => Capability::Video,
            Self::LipSync => Capability::LipSync,
            Self::Music => Capability::Music,
            Self::Sfx => Capability::Sfx,
        }
    }
}

/// How a take came to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum TakeOrigin {
    /// Produced by a generation job.
    Generated {
        /// The job that produced it.
        job_id: JobId,
    },
    /// Imported by the user (cost 0, becomes active). Possible for keyframes (PNG/JPG/WebP) and
    /// videos (MP4/MOV/WebM, ≤ 500 MB), and for imported music and sound effects; never for
    /// voices or lip-sync clips.
    Imported,
    /// Reused from the cache: an identical request had already been paid for (cost 0).
    CacheHit {
        /// Fingerprint of the original request.
        from_fingerprint: Fingerprint,
    },
}

/// Estimated and actual cost of a take; both 0 for imports and cache hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TakeCost {
    /// Estimate shown before the generation.
    pub estimated: UsdMicros,
    /// Actual cost, when the provider reports it.
    #[serde(default)]
    pub actual: Option<UsdMicros>,
}

impl TakeCost {
    /// No cost at all.
    pub const ZERO: Self = Self {
        estimated: UsdMicros::ZERO,
        actual: None,
    };
}

/// One word of a voice take with its timing (grouped from the provider's character alignment).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct WordTiming {
    /// The word.
    pub word: String,
    /// Start, in seconds from the beginning of the audio.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub start_s: f32,
    /// End, in seconds.
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Number))]
    pub end_s: f32,
}

/// Technical metadata of a media file (from ffprobe or the provider). Absent values are omitted
/// from the JSON.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct MediaMeta {
    /// Duration in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<specta_typescript::Number>))]
    pub duration_s: Option<f32>,
    /// Width in pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Height in pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Word timings (voice takes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word_timings: Option<Vec<WordTiming>>,
}

/// One version of an element of a shot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Take {
    /// Identifier.
    pub id: TakeId,
    /// What it is.
    pub kind: TakeKind,
    /// The media file, relative to the episode folder (`takes/<shotId>/<kind>-<takeId>.<ext>`).
    pub file: AssetPath,
    /// How it was obtained.
    pub origin: TakeOrigin,
    /// The model that produced it; absent when imported.
    #[serde(default)]
    pub model: Option<ModelRef>,
    /// Prompt edited by the user for this take.
    #[serde(default)]
    pub prompt_override: Option<String>,
    /// Fingerprint of the request.
    #[serde(default)]
    pub fingerprint: Option<Fingerprint>,
    /// Estimated and actual cost.
    #[serde(default)]
    pub cost: TakeCost,
    /// Technical metadata.
    #[serde(default)]
    pub media: MediaMeta,
    /// Creation time.
    pub created_at: Timestamp,
}

impl Take {
    /// A take with a fresh id, no model, no fingerprint, zero cost and empty metadata.
    #[must_use]
    pub fn new(kind: TakeKind, file: AssetPath, origin: TakeOrigin) -> Self {
        Self {
            id: TakeId::new(),
            kind,
            file,
            origin,
            model: None,
            prompt_override: None,
            fingerprint: None,
            cost: TakeCost::ZERO,
            media: MediaMeta::default(),
            created_at: now(),
        }
    }

    /// Checks the take on its own (origin vs kind, costs, word timings).
    pub fn validate(&self) -> ValidationResult {
        run(|out| self.check("", out))
    }

    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        if matches!(self.origin, TakeOrigin::Imported)
            && matches!(self.kind, TakeKind::Voice | TakeKind::LipSync)
        {
            out.push(ValidationError::new(join(base, "origin"), "origin.invalid"));
        }

        let cost_base = join(base, "cost");
        if self.cost.estimated.is_negative() {
            out.push(ValidationError::new(
                join(&cost_base, "estimated"),
                "estimated.negative",
            ));
        }
        if self.cost.actual.is_some_and(UsdMicros::is_negative) {
            out.push(ValidationError::new(
                join(&cost_base, "actual"),
                "actual.negative",
            ));
        }
        let free_origin = !matches!(self.origin, TakeOrigin::Generated { .. });
        let costs_something =
            self.cost.estimated.micros() > 0 || self.cost.actual.is_some_and(|a| a.micros() > 0);
        if free_origin && costs_something {
            out.push(ValidationError::new(cost_base, "cost.mustBeZero"));
        }

        if let Some(timings) = &self.media.word_timings {
            let list = join(&join(base, "media"), "wordTimings");
            for (i, t) in timings.iter().enumerate() {
                let item = index(&list, i);
                check_range(out, &item, "startS", t.start_s, 0.0, f32::MAX);
                check_range(out, &item, "endS", t.end_s, t.start_s, f32::MAX);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::ProviderId;
    use serde_json::json;

    fn file() -> AssetPath {
        AssetPath::new("takes/s/video-t.mp4").unwrap()
    }

    #[test]
    fn kinds_serialize_as_names_and_map_to_capabilities() {
        assert_eq!(
            serde_json::to_string(&TakeKind::LipSync).unwrap(),
            "\"LipSync\""
        );
        assert_eq!(TakeKind::Keyframe.capability(), Capability::Image);
        assert_eq!(TakeKind::Voice.capability(), Capability::Voice);
        assert_eq!(TakeKind::LipSync.capability(), Capability::LipSync);
        assert_eq!(TakeKind::ALL.len(), 6);
    }

    #[test]
    fn origin_json_shapes() {
        let job = JobId::new();
        assert_eq!(
            serde_json::to_value(TakeOrigin::Generated { job_id: job }).unwrap(),
            json!({"kind": "Generated", "jobId": job.to_string()})
        );
        assert_eq!(
            serde_json::to_value(TakeOrigin::Imported).unwrap(),
            json!({"kind": "Imported"})
        );
        let fp = Fingerprint::from_hex("b".repeat(64)).unwrap();
        let json = serde_json::to_value(TakeOrigin::CacheHit {
            from_fingerprint: fp.clone(),
        })
        .unwrap();
        assert_eq!(
            json,
            json!({"kind": "CacheHit", "fromFingerprint": "b".repeat(64)})
        );
        assert_eq!(
            serde_json::from_value::<TakeOrigin>(json).unwrap(),
            TakeOrigin::CacheHit {
                from_fingerprint: fp
            }
        );
    }

    #[test]
    fn take_json_roundtrip_with_media_meta() {
        let mut take = Take::new(
            TakeKind::Voice,
            AssetPath::new("takes/s/voice-t.mp3").unwrap(),
            TakeOrigin::Generated {
                job_id: JobId::new(),
            },
        );
        take.model = Some(ModelRef::new(ProviderId::new("elevenlabs").unwrap(), "m"));
        take.prompt_override = Some("plus fort".into());
        take.cost = TakeCost {
            estimated: UsdMicros::new(12_000),
            actual: Some(UsdMicros::new(11_000)),
        };
        take.media = MediaMeta {
            duration_s: Some(2.5),
            width: None,
            height: None,
            word_timings: Some(vec![WordTiming {
                word: "Quoi".into(),
                start_s: 0.0,
                end_s: 0.5,
            }]),
        };
        let json = serde_json::to_value(&take).unwrap();
        assert_eq!(json["kind"], "Voice");
        assert_eq!(json["origin"]["kind"], "Generated");
        assert_eq!(json["cost"], json!({"estimated": 12000, "actual": 11000}));
        assert_eq!(json["media"]["durationS"], 2.5);
        assert_eq!(
            json["media"]["wordTimings"][0],
            json!({"word": "Quoi", "startS": 0.0, "endS": 0.5})
        );
        assert!(
            json["media"].get("width").is_none(),
            "absent optional media fields are skipped"
        );
        assert_eq!(serde_json::from_value::<Take>(json).unwrap(), take);
    }

    #[test]
    fn media_meta_defaults_when_missing() {
        let mut json =
            serde_json::to_value(Take::new(TakeKind::Keyframe, file(), TakeOrigin::Imported))
                .unwrap();
        json.as_object_mut().unwrap().remove("media");
        let take: Take = serde_json::from_value(json).unwrap();
        assert_eq!(take.media, MediaMeta::default());
    }

    #[test]
    fn imported_and_cache_hit_takes_cost_nothing() {
        let t = Take::new(TakeKind::Keyframe, file(), TakeOrigin::Imported);
        assert_eq!(t.cost, TakeCost::ZERO);
        assert_eq!(t.validate(), Ok(()));
        let mut paid = t.clone();
        paid.cost.estimated = UsdMicros::new(1);
        let errs = paid.validate().unwrap_err();
        assert_eq!(errs[0].path, "cost");
        assert_eq!(errs[0].code, "cost.mustBeZero");
        let mut hit = Take::new(
            TakeKind::Video,
            file(),
            TakeOrigin::CacheHit {
                from_fingerprint: Fingerprint::from_hex("c".repeat(64)).unwrap(),
            },
        );
        hit.cost.actual = Some(UsdMicros::new(5));
        assert_eq!(hit.validate().unwrap_err()[0].code, "cost.mustBeZero");
    }

    #[test]
    fn costs_are_never_negative() {
        let mut t = Take::new(
            TakeKind::Video,
            file(),
            TakeOrigin::Generated {
                job_id: JobId::new(),
            },
        );
        t.cost = TakeCost {
            estimated: UsdMicros::new(-1),
            actual: Some(UsdMicros::new(-2)),
        };
        let errs = t.validate().unwrap_err();
        let codes: Vec<_> = errs
            .iter()
            .map(|e| (e.path.as_str(), e.code.as_str()))
            .collect();
        assert_eq!(
            codes,
            vec![
                ("cost.estimated", "estimated.negative"),
                ("cost.actual", "actual.negative")
            ]
        );
    }

    #[test]
    fn only_some_kinds_can_be_imported() {
        for kind in [
            TakeKind::Keyframe,
            TakeKind::Video,
            TakeKind::Music,
            TakeKind::Sfx,
        ] {
            assert_eq!(
                Take::new(kind, file(), TakeOrigin::Imported).validate(),
                Ok(()),
                "{kind:?}"
            );
        }
        for kind in [TakeKind::Voice, TakeKind::LipSync] {
            let errs = Take::new(kind, file(), TakeOrigin::Imported)
                .validate()
                .unwrap_err();
            assert_eq!(
                (errs[0].path.as_str(), errs[0].code.as_str()),
                ("origin", "origin.invalid"),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn word_timings_must_be_ordered() {
        let mut t = Take::new(
            TakeKind::Voice,
            file(),
            TakeOrigin::Generated {
                job_id: JobId::new(),
            },
        );
        t.media.word_timings = Some(vec![
            WordTiming {
                word: "ok".into(),
                start_s: 0.0,
                end_s: 0.3,
            },
            WordTiming {
                word: "bad".into(),
                start_s: 0.5,
                end_s: 0.4,
            },
        ]);
        let errs = t.validate().unwrap_err();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].path, "media.wordTimings[1].endS");
        assert_eq!(errs[0].code, "endS.outOfRange");
    }
}
