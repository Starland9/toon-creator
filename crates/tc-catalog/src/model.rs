//! Types of the model catalog, mirroring `specs/001-ai-cartoon-studio/contracts/catalog.schema.json`
//! (camelCase JSON, unknown fields rejected like `additionalProperties: false`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_domain::{Capability, ModelRef, ProviderId, UsdMicros};

/// Default `limits.maxWaitS` (seconds to wait for a job before giving up).
pub const DEFAULT_MAX_WAIT_S: u32 = 1200;

/// Default `PerMillionTokens.estimatedOutputTokens`.
pub const DEFAULT_ESTIMATED_OUTPUT_TOKENS: u32 = 4000;

/// One model offered by one provider, with its prices and how to call it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelSpec {
    /// The provider that serves the model.
    pub provider: ProviderId,
    /// Identifier of the model at the provider (e.g. a fal endpoint). May contain slashes.
    pub model_id: String,
    /// The pipeline step this model can perform.
    pub capability: Capability,
    /// Name shown to the user.
    pub display_name: String,
    /// Free-form remark shown next to the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// How the model is billed.
    pub pricing: Pricing,
    /// Technical limits of the model.
    #[serde(default)]
    pub limits: ModelLimits,
    /// Parameters sent as is to the model (always a JSON object).
    #[serde(default = "empty_object")]
    #[cfg_attr(feature = "specta", specta(type = specta_typescript::Unknown))]
    pub defaults: Value,
    /// Generic parameter name -> name at the model. A `:int` / `:string` suffix forces the type
    /// of `durationS`; a `null` value means the parameter is not supported by the model.
    #[serde(default)]
    pub param_map: BTreeMap<String, Option<String>>,
    /// JSON path of the media in the provider's result (e.g. `images[0].url`, `video.url`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    /// The model produces sound with no way to avoid it: the track is removed when editing.
    #[serde(default)]
    pub strip_audio: bool,
    /// Withdrawn model: still resolvable for old projects, but not to be offered any more.
    #[serde(default)]
    pub deprecated: bool,
    /// Licence of what the model produces. Absent: the conditions of the service apply, and
    /// nothing is flagged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<ModelLicense>,
}

/// Licence of a model's outputs (FR-041).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelLicense {
    /// Name shown to the user (`"CC BY-NC 4.0"`, `"MIT"`...).
    pub name: String,
    /// What the model produces may be used commercially. `false` is flagged in the model and
    /// voice choices, and confirmed at export.
    pub commercial_use: bool,
}

fn empty_object() -> Value {
    Value::Object(serde_json::Map::new())
}

impl ModelSpec {
    /// The `{ provider, model }` reference to this model.
    #[must_use]
    pub fn model_ref(&self) -> ModelRef {
        ModelRef::new(self.provider.clone(), self.model_id.clone())
    }

    /// `provider/modelId`, the form used by the catalog's `defaults` and in messages.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}/{}", self.provider, self.model_id)
    }

    /// Semantic checks that the JSON schema cannot express: non-negative prices, a usable
    /// `PerSecond` rate, consistent duration limits, `defaults` being an object, a named licence.
    ///
    /// # Errors
    /// The first problem found.
    pub fn validate(&self) -> Result<(), ModelSpecError> {
        if self.model_id.trim().is_empty() {
            return Err(ModelSpecError::Empty("modelId"));
        }
        if !self.defaults.is_object() {
            return Err(ModelSpecError::DefaultsNotObject);
        }
        if self
            .output_path
            .as_deref()
            .is_some_and(|p| p.trim().is_empty())
        {
            return Err(ModelSpecError::Empty("outputPath"));
        }
        if self
            .license
            .as_ref()
            .is_some_and(|license| license.name.trim().is_empty())
        {
            return Err(ModelSpecError::Empty("license.name"));
        }
        self.pricing.validate()?;
        self.limits.validate()
    }

    /// Whether the outputs may be used commercially: `true` when the model declares no licence
    /// (the conditions of the service then apply).
    #[must_use]
    pub fn commercial_use_allowed(&self) -> bool {
        self.license
            .as_ref()
            .is_none_or(|license| license.commercial_use)
    }
}

/// Technical limits of a model. Every field is optional in the file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct ModelLimits {
    /// Shortest accepted duration, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<specta_typescript::Number>))]
    pub min_duration_s: Option<f64>,
    /// Longest accepted duration, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<specta_typescript::Number>))]
    pub max_duration_s: Option<f64>,
    /// Duration granularity; `1` = whole seconds only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(type = Option<specta_typescript::Number>))]
    pub duration_step_s: Option<f64>,
    /// Maximum number of reference images.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_ref_images: Option<u32>,
    /// Maximum number of characters of text (voice models).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<u32>,
    /// Accepted resolutions (`"720p"`, `"1080p"`...).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resolutions: Vec<String>,
    /// How long to wait for a job, in seconds.
    pub max_wait_s: u32,
}

impl Default for ModelLimits {
    fn default() -> Self {
        Self {
            min_duration_s: None,
            max_duration_s: None,
            duration_step_s: None,
            max_ref_images: None,
            max_chars: None,
            resolutions: Vec::new(),
            max_wait_s: DEFAULT_MAX_WAIT_S,
        }
    }
}

impl ModelLimits {
    fn validate(&self) -> Result<(), ModelSpecError> {
        for (field, value) in [
            ("limits.minDurationS", self.min_duration_s),
            ("limits.maxDurationS", self.max_duration_s),
        ] {
            if let Some(v) = value {
                check_non_negative(field, v)?;
            }
        }
        if let Some(step) = self.duration_step_s
            && !(step.is_finite() && step > 0.0)
        {
            return Err(ModelSpecError::BadNumber {
                field: "limits.durationStepS",
                expected: "a finite number > 0",
            });
        }
        if let (Some(min), Some(max)) = (self.min_duration_s, self.max_duration_s)
            && min > max
        {
            return Err(ModelSpecError::DurationRange);
        }
        Ok(())
    }
}

/// How a model is billed. Tagged by `kind` in JSON. All prices are in micro-dollars.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Pricing {
    /// Billed per generated second, flat or per resolution tier.
    PerSecond {
        /// Flat rate, used when no resolution tier applies.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usd_micros_per_second: Option<UsdMicros>,
        /// Rate per second by resolution (`"720p"` -> price).
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        by_resolution: BTreeMap<String, UsdMicros>,
        /// Shortest billed duration: shorter clips are billed as this many seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "specta", specta(type = Option<specta_typescript::Number>))]
        min_billed_seconds: Option<f64>,
    },
    /// Billed per minute of media.
    PerMinute {
        /// Price of one minute.
        usd_micros_per_minute: UsdMicros,
        /// Every started minute is billed in full.
        #[serde(default)]
        round_up_to_minute: bool,
    },
    /// Billed per generated image.
    PerImage {
        /// Price of one image.
        usd_micros_per_image: UsdMicros,
        /// Extra price per reference image sent, for each generated image.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usd_micros_per_reference_image: Option<UsdMicros>,
    },
    /// Billed per thousand characters of text.
    PerThousandChars {
        /// Price of 1 000 characters.
        #[serde(rename = "usdMicrosPer1kChars")]
        usd_micros_per_1k_chars: UsdMicros,
    },
    /// Billed per million tokens, input and output separately.
    PerMillionTokens {
        /// Price of one million input tokens.
        #[serde(rename = "inputUsdMicrosPerMTok")]
        input_usd_micros_per_m_tok: UsdMicros,
        /// Price of one million output tokens.
        #[serde(rename = "outputUsdMicrosPerMTok")]
        output_usd_micros_per_m_tok: UsdMicros,
        /// Output size assumed when the caller gives none.
        #[serde(default = "default_estimated_output_tokens")]
        estimated_output_tokens: u32,
    },
    /// Flat price per request, with an optional duration included and a price per extra second.
    PerRequest {
        /// Price of one request.
        usd_micros: UsdMicros,
        /// Seconds of media included in the flat price.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "specta", specta(type = Option<specta_typescript::Number>))]
        included_seconds: Option<f64>,
        /// Price of each second beyond the included ones.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usd_micros_per_extra_second: Option<UsdMicros>,
    },
}

fn default_estimated_output_tokens() -> u32 {
    DEFAULT_ESTIMATED_OUTPUT_TOKENS
}

impl Pricing {
    fn validate(&self) -> Result<(), ModelSpecError> {
        match self {
            Self::PerSecond {
                usd_micros_per_second,
                by_resolution,
                min_billed_seconds,
            } => {
                if usd_micros_per_second.is_none() && by_resolution.is_empty() {
                    return Err(ModelSpecError::MissingRate);
                }
                check_price("usdMicrosPerSecond", *usd_micros_per_second)?;
                for (resolution, price) in by_resolution {
                    if price.is_negative() {
                        return Err(ModelSpecError::NegativePrice(format!(
                            "byResolution.{resolution}"
                        )));
                    }
                }
                if let Some(v) = min_billed_seconds {
                    check_non_negative("minBilledSeconds", *v)?;
                }
            }
            Self::PerMinute {
                usd_micros_per_minute,
                ..
            } => check_price("usdMicrosPerMinute", Some(*usd_micros_per_minute))?,
            Self::PerImage {
                usd_micros_per_image,
                usd_micros_per_reference_image,
            } => {
                check_price("usdMicrosPerImage", Some(*usd_micros_per_image))?;
                check_price(
                    "usdMicrosPerReferenceImage",
                    *usd_micros_per_reference_image,
                )?;
            }
            Self::PerThousandChars {
                usd_micros_per_1k_chars,
            } => check_price("usdMicrosPer1kChars", Some(*usd_micros_per_1k_chars))?,
            Self::PerMillionTokens {
                input_usd_micros_per_m_tok,
                output_usd_micros_per_m_tok,
                ..
            } => {
                check_price("inputUsdMicrosPerMTok", Some(*input_usd_micros_per_m_tok))?;
                check_price("outputUsdMicrosPerMTok", Some(*output_usd_micros_per_m_tok))?;
            }
            Self::PerRequest {
                usd_micros,
                included_seconds,
                usd_micros_per_extra_second,
            } => {
                check_price("usdMicros", Some(*usd_micros))?;
                check_price("usdMicrosPerExtraSecond", *usd_micros_per_extra_second)?;
                if let Some(v) = included_seconds {
                    check_non_negative("includedSeconds", *v)?;
                }
            }
        }
        Ok(())
    }
}

fn check_price(field: &str, price: Option<UsdMicros>) -> Result<(), ModelSpecError> {
    match price {
        Some(p) if p.is_negative() => Err(ModelSpecError::NegativePrice(field.to_owned())),
        _ => Ok(()),
    }
}

fn check_non_negative(field: &'static str, value: f64) -> Result<(), ModelSpecError> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(ModelSpecError::BadNumber {
            field,
            expected: "a finite number >= 0",
        })
    }
}

/// A semantic problem found by [`ModelSpec::validate`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelSpecError {
    /// A text field that must not be blank.
    #[error("{0} must not be empty")]
    Empty(&'static str),
    /// A negative price.
    #[error("price {0} is negative")]
    NegativePrice(String),
    /// A duration-like number that is negative, infinite or NaN.
    #[error("{field} must be {expected}")]
    BadNumber {
        /// The offending field.
        field: &'static str,
        /// What the field should be.
        expected: &'static str,
    },
    /// `PerSecond` with neither a flat rate nor a resolution table.
    #[error("PerSecond pricing needs usdMicrosPerSecond or byResolution")]
    MissingRate,
    /// `minDurationS` greater than `maxDurationS`.
    #[error("limits.minDurationS is greater than limits.maxDurationS")]
    DurationRange,
    /// `defaults` is not a JSON object.
    #[error("defaults must be a JSON object")]
    DefaultsNotObject,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec_json(pricing: &Value) -> Value {
        json!({
            "provider": "fal",
            "modelId": "acme/video",
            "capability": "Video",
            "displayName": "Acme",
            "pricing": pricing,
        })
    }

    fn parse(pricing: &Value) -> Result<ModelSpec, serde_json::Error> {
        serde_json::from_value(spec_json(pricing))
    }

    #[test]
    fn all_six_pricing_variants_deserialize_by_kind() {
        let cases = [
            json!({"kind": "PerSecond", "usdMicrosPerSecond": 14000, "minBilledSeconds": 5}),
            json!({"kind": "PerSecond", "byResolution": {"720p": 157000, "1080p": 235000}}),
            json!({"kind": "PerMinute", "usdMicrosPerMinute": 150000, "roundUpToMinute": true}),
            json!({"kind": "PerImage", "usdMicrosPerImage": 30000, "usdMicrosPerReferenceImage": 12000}),
            json!({"kind": "PerThousandChars", "usdMicrosPer1kChars": 80000}),
            json!({"kind": "PerMillionTokens", "inputUsdMicrosPerMTok": 2000000, "outputUsdMicrosPerMTok": 10000000}),
            json!({"kind": "PerRequest", "usdMicros": 200000, "includedSeconds": 40, "usdMicrosPerExtraSecond": 5000}),
        ];
        for case in cases {
            let spec = parse(&case).unwrap_or_else(|e| panic!("{case}: {e}"));
            spec.validate().unwrap_or_else(|e| panic!("{case}: {e}"));
            // Round trip: what we write is what the schema accepts.
            let back: ModelSpec =
                serde_json::from_value(serde_json::to_value(&spec).unwrap()).unwrap();
            assert_eq!(back, spec, "{case}");
        }
    }

    #[test]
    fn pricing_fields_land_in_the_right_places() {
        let spec = parse(
            &json!({"kind": "PerSecond", "byResolution": {"720p": 157000}, "minBilledSeconds": 5}),
        )
        .unwrap();
        let Pricing::PerSecond {
            usd_micros_per_second,
            by_resolution,
            min_billed_seconds,
        } = spec.pricing
        else {
            panic!("expected PerSecond");
        };
        assert_eq!(usd_micros_per_second, None);
        assert_eq!(by_resolution["720p"], UsdMicros::new(157_000));
        assert_eq!(min_billed_seconds, Some(5.0));

        let Pricing::PerMillionTokens {
            input_usd_micros_per_m_tok,
            output_usd_micros_per_m_tok,
            estimated_output_tokens,
        } = parse(&json!({"kind": "PerMillionTokens", "inputUsdMicrosPerMTok": 1, "outputUsdMicrosPerMTok": 2}))
            .unwrap()
            .pricing
        else {
            panic!("expected PerMillionTokens");
        };
        assert_eq!(input_usd_micros_per_m_tok, UsdMicros::new(1));
        assert_eq!(output_usd_micros_per_m_tok, UsdMicros::new(2));
        assert_eq!(estimated_output_tokens, DEFAULT_ESTIMATED_OUTPUT_TOKENS);
    }

    #[test]
    fn schema_violations_are_rejected() {
        let bad = [
            // unknown kind, missing required field, unknown field, wrong type
            json!({"kind": "PerParsec", "usdMicros": 1}),
            json!({"kind": "PerMinute"}),
            json!({"kind": "PerMinute", "usdMicrosPerMinute": 1, "extra": true}),
            json!({"kind": "PerImage", "usdMicrosPerImage": 1.5}),
            json!({"usdMicros": 1}),
            // a field of another variant
            json!({"kind": "PerRequest", "usdMicros": 1, "usdMicrosPerSecond": 1}),
        ];
        for case in bad {
            assert!(parse(&case).is_err(), "{case} should be rejected");
        }
        let mut with_unknown = spec_json(&json!({"kind": "PerRequest", "usdMicros": 1}));
        with_unknown["surprise"] = json!(1);
        assert!(serde_json::from_value::<ModelSpec>(with_unknown).is_err());
        let mut bad_provider = spec_json(&json!({"kind": "PerRequest", "usdMicros": 1}));
        bad_provider["provider"] = json!("Fal AI");
        assert!(serde_json::from_value::<ModelSpec>(bad_provider).is_err());
        let mut bad_capability = spec_json(&json!({"kind": "PerRequest", "usdMicros": 1}));
        bad_capability["capability"] = json!("Telepathy");
        assert!(serde_json::from_value::<ModelSpec>(bad_capability).is_err());
    }

    #[test]
    fn optional_parts_get_their_defaults() {
        let spec = parse(&json!({"kind": "PerRequest", "usdMicros": 1})).unwrap();
        assert_eq!(spec.limits, ModelLimits::default());
        assert_eq!(spec.limits.max_wait_s, 1200);
        assert_eq!(spec.defaults, json!({}));
        assert!(spec.param_map.is_empty());
        assert_eq!(spec.output_path, None);
        assert!(!spec.strip_audio);
        assert!(!spec.deprecated);
        assert_eq!(spec.key(), "fal/acme/video");
        assert_eq!(spec.model_ref().model, "acme/video");
    }

    #[test]
    fn license_is_read_and_survives_a_round_trip() {
        let mut v = spec_json(&json!({"kind": "PerThousandChars", "usdMicrosPer1kChars": 0}));
        v["license"] = json!({"name": "CC BY-NC 4.0", "commercialUse": false});
        let spec: ModelSpec = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(
            spec.license,
            Some(ModelLicense {
                name: "CC BY-NC 4.0".to_owned(),
                commercial_use: false,
            })
        );
        spec.validate().unwrap();
        // What we write is what the schema accepts: same camelCase keys, nothing added.
        assert_eq!(
            serde_json::to_value(&spec).unwrap()["license"],
            v["license"]
        );
        let back: ModelSpec = serde_json::from_value(serde_json::to_value(&spec).unwrap()).unwrap();
        assert_eq!(back, spec);
    }

    #[test]
    fn a_missing_license_is_not_written_back_and_allows_commercial_use() {
        let spec = parse(&json!({"kind": "PerRequest", "usdMicros": 1})).unwrap();
        assert_eq!(spec.license, None);
        assert!(spec.commercial_use_allowed());
        assert!(
            serde_json::to_value(&spec)
                .unwrap()
                .get("license")
                .is_none()
        );
    }

    #[test]
    fn commercial_use_follows_the_license_flag() {
        let with = |commercial_use: bool| {
            let mut v = spec_json(&json!({"kind": "PerRequest", "usdMicros": 1}));
            v["license"] = json!({"name": "Some licence", "commercialUse": commercial_use});
            serde_json::from_value::<ModelSpec>(v).unwrap()
        };
        assert!(with(true).commercial_use_allowed());
        assert!(!with(false).commercial_use_allowed());
    }

    #[test]
    fn a_malformed_license_is_rejected_and_a_blank_name_is_invalid() {
        let parse_license = |license: Value| {
            let mut v = spec_json(&json!({"kind": "PerRequest", "usdMicros": 1}));
            v["license"] = license;
            serde_json::from_value::<ModelSpec>(v)
        };
        for bad in [
            json!({"name": "MIT"}),
            json!({"commercialUse": true}),
            json!({"name": "MIT", "commercialUse": "yes"}),
            json!({"name": "MIT", "commercialUse": true, "url": "https://example.com"}),
            json!("MIT"),
        ] {
            assert!(
                parse_license(bad.clone()).is_err(),
                "{bad} should be rejected"
            );
        }
        for blank in ["", "   "] {
            let spec = parse_license(json!({"name": blank, "commercialUse": true})).unwrap();
            assert_eq!(spec.validate(), Err(ModelSpecError::Empty("license.name")));
        }
    }

    #[test]
    fn param_map_keeps_null_as_unsupported() {
        let mut v = spec_json(&json!({"kind": "PerRequest", "usdMicros": 1}));
        v["paramMap"] = json!({"prompt": "prompt", "audioOff": null, "durationS": "duration:int"});
        let spec: ModelSpec = serde_json::from_value(v).unwrap();
        assert_eq!(spec.param_map["prompt"].as_deref(), Some("prompt"));
        assert_eq!(spec.param_map["audioOff"], None);
        assert!(spec.param_map.contains_key("audioOff"));
        assert_eq!(spec.param_map["durationS"].as_deref(), Some("duration:int"));
    }

    #[test]
    fn validate_catches_what_the_schema_cannot() {
        let check = |mutate: &dyn Fn(&mut Value)| {
            let mut v = spec_json(&json!({"kind": "PerSecond", "usdMicrosPerSecond": 10}));
            mutate(&mut v);
            serde_json::from_value::<ModelSpec>(v).unwrap().validate()
        };
        assert_eq!(check(&|_| {}), Ok(()));
        assert!(matches!(
            check(&|v| v["pricing"]["usdMicrosPerSecond"] = json!(-1)),
            Err(ModelSpecError::NegativePrice(_))
        ));
        assert!(matches!(
            check(&|v| v["pricing"] = json!({"kind": "PerSecond", "byResolution": {"720p": -5}})),
            Err(ModelSpecError::NegativePrice(f)) if f.contains("720p")
        ));
        assert_eq!(
            check(&|v| v["pricing"] = json!({"kind": "PerSecond"})),
            Err(ModelSpecError::MissingRate)
        );
        assert!(matches!(
            check(&|v| v["pricing"]["minBilledSeconds"] = json!(-2)),
            Err(ModelSpecError::BadNumber { .. })
        ));
        assert_eq!(
            check(&|v| v["modelId"] = json!("  ")),
            Err(ModelSpecError::Empty("modelId"))
        );
        assert_eq!(
            check(&|v| v["defaults"] = json!([1, 2])),
            Err(ModelSpecError::DefaultsNotObject)
        );
        assert_eq!(
            check(&|v| v["limits"] = json!({"minDurationS": 10, "maxDurationS": 5})),
            Err(ModelSpecError::DurationRange)
        );
        assert!(matches!(
            check(&|v| v["limits"] = json!({"durationStepS": 0})),
            Err(ModelSpecError::BadNumber { .. })
        ));
        assert_eq!(
            check(&|v| v["outputPath"] = json!("")),
            Err(ModelSpecError::Empty("outputPath"))
        );
        for pricing in [
            json!({"kind": "PerMinute", "usdMicrosPerMinute": -1}),
            json!({"kind": "PerImage", "usdMicrosPerImage": 1, "usdMicrosPerReferenceImage": -1}),
            json!({"kind": "PerThousandChars", "usdMicrosPer1kChars": -1}),
            json!({"kind": "PerMillionTokens", "inputUsdMicrosPerMTok": 1, "outputUsdMicrosPerMTok": -1}),
            json!({"kind": "PerRequest", "usdMicros": 1, "includedSeconds": -1}),
            json!({"kind": "PerRequest", "usdMicros": 1, "usdMicrosPerExtraSecond": -1}),
        ] {
            assert!(
                check(&|v| v["pricing"] = pricing.clone()).is_err(),
                "{pricing} should be invalid"
            );
        }
    }
}
