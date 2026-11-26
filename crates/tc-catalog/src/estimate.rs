//! Cost estimation: a pure function from a model's `Pricing` and the size of the request to an
//! amount in micro-dollars, always rounded **up** (an estimate must never be too low).

use std::collections::BTreeMap;

use serde_json::Value;
use tc_domain::UsdMicros;

use crate::model::{ModelSpec, Pricing};

/// The size of one request, as far as pricing is concerned. Fill only what the capability
/// needs; the other fields stay at their default (zero / `None`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EstimateInput {
    /// Duration of the generated or processed media, in seconds.
    pub seconds: Option<f64>,
    /// Requested resolution (`"720p"`), for models priced by resolution.
    pub resolution: Option<String>,
    /// Number of generated images.
    pub images: u32,
    /// Number of reference images sent with each generated image.
    pub reference_images: u32,
    /// Number of characters of text to speak.
    pub chars: u32,
    /// Prompt size, in tokens.
    pub input_tokens: u32,
    /// Expected answer size, in tokens; `None` = the model's `estimatedOutputTokens`.
    pub output_tokens: Option<u32>,
}

impl EstimateInput {
    /// A duration only (audio, music, sound effect, lip-sync).
    #[must_use]
    pub fn for_seconds(seconds: f64) -> Self {
        Self {
            seconds: Some(seconds),
            ..Self::default()
        }
    }

    /// A video clip of `seconds` at `resolution`.
    #[must_use]
    pub fn for_video(seconds: f64, resolution: impl Into<String>) -> Self {
        Self::for_seconds(seconds).with_resolution(resolution)
    }

    /// `images` generated images, each sent with `reference_images` reference images.
    #[must_use]
    pub fn for_images(images: u32, reference_images: u32) -> Self {
        Self {
            images,
            reference_images,
            ..Self::default()
        }
    }

    /// A text of `chars` characters to speak.
    #[must_use]
    pub fn for_chars(chars: u32) -> Self {
        Self {
            chars,
            ..Self::default()
        }
    }

    /// A prompt of `input_tokens` tokens; `output_tokens` = `None` uses the model's default
    /// expected answer size.
    #[must_use]
    pub fn for_tokens(input_tokens: u32, output_tokens: Option<u32>) -> Self {
        Self {
            input_tokens,
            output_tokens,
            ..Self::default()
        }
    }

    /// Sets the requested resolution.
    #[must_use]
    pub fn with_resolution(mut self, resolution: impl Into<String>) -> Self {
        self.resolution = Some(resolution.into());
        self
    }
}

/// Estimated cost of a request to `spec`, rounded up to the next micro-dollar.
///
/// Never fails: missing inputs count as zero, an unknown resolution is billed at the highest
/// tier, and rates that would make no sense (negative) count as zero. Money is computed in
/// integers; durations are converted to whole microseconds once, so `1.1 s` costs exactly
/// `1.1 x rate`, not one float-noise micro-dollar more.
#[must_use]
pub fn estimate(spec: &ModelSpec, input: &EstimateInput) -> UsdMicros {
    let cost = match &spec.pricing {
        Pricing::PerSecond {
            usd_micros_per_second,
            by_resolution,
            min_billed_seconds,
        } => {
            let rate = per_second_rate(spec, input, *usd_micros_per_second, by_resolution);
            let mut billed = billable_duration(spec, input);
            if let Some(min) = min_billed_seconds {
                billed = billed.max(seconds_to_micros(*min));
            }
            ceil_div(rate * billed, MICROS_PER_SECOND)
        }
        Pricing::PerMinute {
            usd_micros_per_minute,
            round_up_to_minute,
        } => {
            let mut billed = billable_duration(spec, input);
            if *round_up_to_minute {
                billed = ceil_div(billed, MICROS_PER_MINUTE) * MICROS_PER_MINUTE;
            }
            ceil_div(rate(*usd_micros_per_minute) * billed, MICROS_PER_MINUTE)
        }
        Pricing::PerImage {
            usd_micros_per_image,
            usd_micros_per_reference_image,
        } => {
            let images = i128::from(input.images);
            let per_reference = usd_micros_per_reference_image.map_or(0, rate);
            images * rate(*usd_micros_per_image)
                + images * i128::from(input.reference_images) * per_reference
        }
        Pricing::PerThousandChars {
            usd_micros_per_1k_chars,
        } => ceil_div(
            i128::from(input.chars) * rate(*usd_micros_per_1k_chars),
            1_000,
        ),
        Pricing::PerMillionTokens {
            input_usd_micros_per_m_tok,
            output_usd_micros_per_m_tok,
            estimated_output_tokens,
        } => {
            let output_tokens = input.output_tokens.unwrap_or(*estimated_output_tokens);
            ceil_div(
                i128::from(input.input_tokens) * rate(*input_usd_micros_per_m_tok)
                    + i128::from(output_tokens) * rate(*output_usd_micros_per_m_tok),
                1_000_000,
            )
        }
        Pricing::PerRequest {
            usd_micros,
            included_seconds,
            usd_micros_per_extra_second,
        } => {
            let extra = usd_micros_per_extra_second.map_or(0, |per_second| {
                let included = included_seconds.map_or(0, seconds_to_micros);
                let extra = (billable_duration(spec, input) - included).max(0);
                ceil_div(rate(per_second) * extra, MICROS_PER_SECOND)
            });
            rate(*usd_micros) + extra
        }
    };
    UsdMicros::new(i64::try_from(cost).unwrap_or(i64::MAX))
}

const MICROS_PER_SECOND: i128 = 1_000_000;
const MICROS_PER_MINUTE: i128 = 60 * MICROS_PER_SECOND;

/// Longest duration taken into account (about 31 000 years): keeps the arithmetic far from
/// overflow while still giving an enormous (budget-blocking) cost to absurd inputs.
const MAX_MICROS: f64 = 1e18;

/// A price as a non-negative integer.
fn rate(price: UsdMicros) -> i128 {
    i128::from(price.micros().max(0))
}

/// `ceil(numerator / denominator)` for a non-negative numerator.
fn ceil_div(numerator: i128, denominator: i128) -> i128 {
    (numerator.max(0) + denominator - 1) / denominator
}

/// Seconds -> whole microseconds, rounded up, ignoring float noise (`1.1 * 1e6` is
/// `1100000.0000000002`). NaN and negatives are zero; infinity saturates.
fn seconds_to_micros(seconds: f64) -> i128 {
    if seconds.is_nan() || seconds <= 0.0 {
        return 0;
    }
    let micros = (seconds * 1e6).min(MAX_MICROS);
    let nearest = micros.round();
    let rounded = if (micros - nearest).abs() <= micros * 1e-9 {
        nearest
    } else {
        micros.ceil()
    };
    // In range by the `min` above, and non-negative.
    #[allow(clippy::cast_possible_truncation)]
    {
        rounded as i128
    }
}

/// The duration actually billed for the request, in microseconds: the requested one, rounded up
/// to whole seconds when the model only works in whole seconds (`durationStepS: 1`).
fn billable_duration(spec: &ModelSpec, input: &EstimateInput) -> i128 {
    let micros = seconds_to_micros(input.seconds.unwrap_or(0.0));
    if spec.limits.duration_step_s == Some(1.0) {
        ceil_div(micros, MICROS_PER_SECOND) * MICROS_PER_SECOND
    } else {
        micros
    }
}

/// Price of one second: the tier of the requested resolution (or of the model's default
/// resolution when none is requested), else the flat rate, else the most expensive tier.
fn per_second_rate(
    spec: &ModelSpec,
    input: &EstimateInput,
    flat: Option<UsdMicros>,
    by_resolution: &BTreeMap<String, UsdMicros>,
) -> i128 {
    let resolution = input
        .resolution
        .as_deref()
        .or_else(|| spec.defaults.get("resolution").and_then(Value::as_str));
    resolution
        .and_then(|r| by_resolution.get(r))
        .copied()
        .or(flat)
        .or_else(|| by_resolution.values().max().copied())
        .map_or(0, rate)
}

#[cfg(test)]
mod tests {
    use tc_domain::{ModelRef, ProviderId};

    use super::*;
    use crate::Catalog;

    fn model(key: &str) -> ModelSpec {
        let (provider, model_id) = key.split_once('/').unwrap();
        let (catalog, warnings) = Catalog::load(Catalog::embedded(), None);
        assert!(warnings.is_empty(), "{warnings:#?}");
        catalog
            .get(&ModelRef::new(ProviderId::new(provider).unwrap(), model_id))
            .unwrap_or_else(|| panic!("{key} is not in catalog/models.json"))
            .clone()
    }

    fn synthetic(pricing: &serde_json::Value) -> ModelSpec {
        serde_json::from_value(serde_json::json!({
            "provider": "test", "modelId": "synthetic", "capability": "Video",
            "displayName": "synthetic", "pricing": pricing,
        }))
        .unwrap()
    }

    fn secs(s: f64) -> EstimateInput {
        EstimateInput {
            seconds: Some(s),
            ..EstimateInput::default()
        }
    }

    fn video(s: f64, resolution: &str) -> EstimateInput {
        EstimateInput {
            resolution: Some(resolution.to_owned()),
            ..secs(s)
        }
    }

    fn images(images: u32, reference_images: u32) -> EstimateInput {
        EstimateInput {
            images,
            reference_images,
            ..EstimateInput::default()
        }
    }

    fn chars(chars: u32) -> EstimateInput {
        EstimateInput {
            chars,
            ..EstimateInput::default()
        }
    }

    fn tokens(input_tokens: u32, output_tokens: Option<u32>) -> EstimateInput {
        EstimateInput {
            input_tokens,
            output_tokens,
            ..EstimateInput::default()
        }
    }

    /// (model, input, expected micro-dollars, why)
    fn table() -> Vec<(&'static str, EstimateInput, i64, &'static str)> {
        vec![
            // PerSecond by resolution
            (
                "fal/kling/v4/image-to-video",
                video(6.0, "720p"),
                942_000,
                "Kling 4.0 720p 6 s",
            ),
            (
                "fal/kling/v4/image-to-video",
                video(6.0, "1080p"),
                1_410_000,
                "Kling 4.0 1080p 6 s",
            ),
            (
                "fal/kling/v4/image-to-video",
                secs(6.0),
                942_000,
                "no resolution: the model default (720p)",
            ),
            (
                "fal/kling/v4/image-to-video",
                video(6.0, "4k"),
                1_410_000,
                "unknown resolution: highest tier",
            ),
            (
                "fal/kling/v4/image-to-video",
                video(5.2, "720p"),
                942_000,
                "whole seconds only: 5.2 s billed as 6 s",
            ),
            (
                "fal/kling/v4/image-to-video",
                video(0.0, "720p"),
                0,
                "nothing to generate",
            ),
            (
                "fal/alibaba/wan-3.0/image-to-video",
                video(5.0, "480p"),
                250_000,
                "Wan 3.0 480p",
            ),
            (
                "fal/alibaba/wan-3.0/image-to-video",
                video(5.0, "1080p"),
                1_000_000,
                "Wan 3.0 1080p",
            ),
            (
                "fal/bytedance/seedance-2.5/image-to-video",
                video(4.0, "480p"),
                882_000,
                "Seedance 480p 4 s",
            ),
            (
                "fal/bytedance/seedance-2.5/image-to-video",
                video(5.0, "1080p"),
                5_820_000,
                "Seedance 1080p 5 s",
            ),
            // PerSecond flat
            (
                "fal/kling/v4/flash/image-to-video",
                video(4.0, "720p"),
                376_000,
                "Kling Flash flat rate",
            ),
            (
                "fal/kling/v4/flash/image-to-video",
                video(4.0, "1080p"),
                376_000,
                "flat rate ignores resolution",
            ),
            (
                "elevenlabs/eleven_text_to_sound_v3",
                secs(2.5),
                5_000,
                "Sfx 2.5 s",
            ),
            (
                "elevenlabs/eleven_text_to_sound_v3",
                secs(1.1),
                2_200,
                "float noise (1.1 s) adds no micro-dollar",
            ),
            (
                "elevenlabs/eleven_text_to_sound_v3",
                secs(0.0003),
                1,
                "a started micro-dollar is billed",
            ),
            // PerSecond with minBilledSeconds
            (
                "fal/fal-ai/kling-video/lipsync/audio-to-video",
                secs(3.0),
                70_000,
                "lipsync 3 s billed as 5 s",
            ),
            (
                "fal/fal-ai/kling-video/lipsync/audio-to-video",
                secs(5.0),
                70_000,
                "lipsync exactly 5 s",
            ),
            (
                "fal/fal-ai/kling-video/lipsync/audio-to-video",
                secs(8.0),
                112_000,
                "lipsync 8 s",
            ),
            (
                "fal/fal-ai/kling-video/lipsync/audio-to-video",
                secs(7.3),
                102_200,
                "lipsync 7.3 s is not rounded to whole seconds",
            ),
            // PerMinute
            (
                "elevenlabs/music_v2_5",
                secs(90.0),
                225_000,
                "Eleven music 90 s",
            ),
            (
                "elevenlabs/music_v2_5",
                secs(7.0),
                17_500,
                "Eleven music 7 s",
            ),
            (
                "fal/fal-ai/sync-lipsync/v2/pro",
                secs(30.0),
                2_500_000,
                "Sync lipsync 30 s",
            ),
            (
                "fal/fal-ai/sync-lipsync/v2/pro",
                secs(61.0),
                5_083_334,
                "Sync lipsync 61 s rounds up",
            ),
            // PerRequest
            (
                "fal/fal-ai/latentsync",
                secs(50.0),
                250_000,
                "LatentSync 50 s (10 extra seconds)",
            ),
            (
                "fal/fal-ai/latentsync",
                secs(40.0),
                200_000,
                "LatentSync exactly the included 40 s",
            ),
            (
                "fal/fal-ai/latentsync",
                secs(10.0),
                200_000,
                "LatentSync below the included seconds",
            ),
            (
                "fal/fal-ai/latentsync",
                secs(40.5),
                202_500,
                "LatentSync half an extra second",
            ),
            (
                "fal/fal-ai/stable-audio-3/medium/text-to-audio",
                secs(120.0),
                37_600,
                "flat price per request",
            ),
            (
                "fal/fal-ai/stable-audio-3/small/sfx/text-to-audio",
                EstimateInput::default(),
                20_600,
                "flat, no duration",
            ),
            // PerImage
            (
                "fal/fal-ai/nano-banana-pro/edit",
                images(1, 0),
                150_000,
                "nano-banana-pro edit 1 image",
            ),
            (
                "fal/fal-ai/nano-banana-pro/edit",
                images(1, 5),
                150_000,
                "reference images are free here",
            ),
            (
                "fal/fal-ai/nano-banana-pro/edit",
                images(3, 2),
                450_000,
                "3 images",
            ),
            (
                "fal/bytedance/seedream/v5.5/edit",
                images(1, 0),
                30_000,
                "Seedream, no reference",
            ),
            (
                "fal/bytedance/seedream/v5.5/edit",
                images(1, 3),
                66_000,
                "Seedream 1 image + 3 references",
            ),
            (
                "fal/bytedance/seedream/v5.5/edit",
                images(2, 3),
                132_000,
                "references are billed per generated image",
            ),
            (
                "fal/bytedance/seedream/v5.5/edit",
                images(0, 3),
                0,
                "no image, no cost",
            ),
            // PerThousandChars
            (
                "elevenlabs/eleven_multilingual_v2",
                chars(1_234),
                98_720,
                "multilingual_v2 1 234 chars",
            ),
            (
                "elevenlabs/eleven_flash_v2_5",
                chars(1_234),
                49_360,
                "flash 1 234 chars",
            ),
            (
                "elevenlabs/eleven_multilingual_v2",
                chars(1),
                80,
                "one character",
            ),
            ("elevenlabs/eleven_multilingual_v2", chars(0), 0, "no text"),
            (
                "elevenlabs/eleven_multilingual_v2",
                chars(10_000),
                800_000,
                "the character limit",
            ),
            // PerThousandChars at 0 $: the local voice service
            ("voix/voxtral", chars(1_234), 0, "Voxtral is free"),
            ("voix/ming", chars(1_234), 0, "Ming is free"),
            // PerMillionTokens
            (
                "openrouter/anthropic/claude-sonnet-5",
                tokens(3_000, None),
                46_000,
                "Sonnet 5, default output (4 000 tokens)",
            ),
            (
                "openrouter/anthropic/claude-sonnet-5",
                tokens(3_000, Some(1_000)),
                16_000,
                "Sonnet 5, 1 000 output tokens",
            ),
            (
                "openrouter/anthropic/claude-haiku-5.5",
                tokens(1_000, None),
                2_100,
                "Haiku 5.5, default output",
            ),
            (
                "openrouter/mistralai/mistral-large-4-0",
                tokens(1, Some(0)),
                1,
                "0.7 micro-dollar rounds up to 1",
            ),
            (
                "openrouter/anthropic/claude-sonnet-5",
                tokens(0, Some(0)),
                0,
                "no tokens",
            ),
        ]
    }

    #[test]
    fn estimates_match_the_catalog_prices() {
        let mut failures = Vec::new();
        for (key, input, expected, why) in table() {
            let got = estimate(&model(key), &input);
            if got != UsdMicros::new(expected) {
                failures.push(format!(
                    "{why}: {key} {input:?} -> {got:?}, expected {expected}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn the_local_voices_cost_nothing_whatever_the_text_length() {
        for key in ["voix/voxtral", "voix/ming"] {
            let spec = model(key);
            for chars_count in [0, 1, 999, 1_000, 1_001, 10_000, 1_000_000, u32::MAX] {
                assert_eq!(
                    estimate(&spec, &chars(chars_count)),
                    UsdMicros::new(0),
                    "{key} with {chars_count} chars"
                );
            }
        }
    }

    #[test]
    fn per_second_without_a_matching_tier_falls_back_to_the_flat_rate_then_the_highest_tier() {
        let both = synthetic(&serde_json::json!({
            "kind": "PerSecond", "usdMicrosPerSecond": 50, "byResolution": {"720p": 100, "1080p": 300}
        }));
        assert_eq!(estimate(&both, &video(2.0, "720p")), UsdMicros::new(200));
        assert_eq!(
            estimate(&both, &video(2.0, "480p")),
            UsdMicros::new(100),
            "flat rate"
        );
        assert_eq!(
            estimate(&both, &secs(2.0)),
            UsdMicros::new(100),
            "flat rate"
        );

        let tiers = synthetic(&serde_json::json!({
            "kind": "PerSecond", "byResolution": {"720p": 100, "1080p": 300}
        }));
        assert_eq!(
            estimate(&tiers, &video(2.0, "480p")),
            UsdMicros::new(600),
            "highest tier"
        );
        assert_eq!(
            estimate(&tiers, &secs(2.0)),
            UsdMicros::new(600),
            "highest tier"
        );
    }

    #[test]
    fn seconds_are_rounded_up_only_when_the_model_works_in_whole_seconds() {
        let whole = synthetic(&serde_json::json!({
            "kind": "PerSecond", "usdMicrosPerSecond": 1000, "minBilledSeconds": 3
        }));
        let mut spec = whole.clone();
        spec.limits.duration_step_s = Some(1.0);
        assert_eq!(estimate(&spec, &secs(4.01)), UsdMicros::new(5_000));
        assert_eq!(
            estimate(&spec, &secs(1.0)),
            UsdMicros::new(3_000),
            "min billed"
        );
        assert_eq!(estimate(&whole, &secs(4.01)), UsdMicros::new(4_010));
    }

    #[test]
    fn per_minute_can_bill_every_started_minute() {
        let exact =
            synthetic(&serde_json::json!({"kind": "PerMinute", "usdMicrosPerMinute": 60_000}));
        let rounded = synthetic(&serde_json::json!({
            "kind": "PerMinute", "usdMicrosPerMinute": 60_000, "roundUpToMinute": true
        }));
        assert_eq!(estimate(&exact, &secs(90.0)), UsdMicros::new(90_000));
        assert_eq!(estimate(&rounded, &secs(90.0)), UsdMicros::new(120_000));
        assert_eq!(estimate(&rounded, &secs(60.0)), UsdMicros::new(60_000));
        assert_eq!(estimate(&rounded, &secs(0.5)), UsdMicros::new(60_000));
        assert_eq!(estimate(&rounded, &secs(0.0)), UsdMicros::ZERO);
    }

    #[test]
    fn per_request_extra_seconds_need_an_included_allowance_only_when_given() {
        let no_extra = synthetic(&serde_json::json!({
            "kind": "PerRequest", "usdMicros": 1_000, "includedSeconds": 10
        }));
        assert_eq!(estimate(&no_extra, &secs(100.0)), UsdMicros::new(1_000));
        let all_extra = synthetic(&serde_json::json!({
            "kind": "PerRequest", "usdMicros": 1_000, "usdMicrosPerExtraSecond": 10
        }));
        assert_eq!(estimate(&all_extra, &secs(30.0)), UsdMicros::new(1_300));
    }

    #[test]
    fn estimates_never_panic_or_go_negative_on_odd_input() {
        let spec = model("fal/kling/v4/image-to-video");
        for seconds in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -3.0, 1e300] {
            let cost = estimate(&spec, &secs(seconds));
            assert!(!cost.is_negative(), "{seconds}: {cost:?}");
        }
        let huge = EstimateInput {
            chars: u32::MAX,
            input_tokens: u32::MAX,
            output_tokens: Some(u32::MAX),
            images: u32::MAX,
            reference_images: u32::MAX,
            ..EstimateInput::default()
        };
        for key in [
            "elevenlabs/eleven_multilingual_v2",
            "openrouter/anthropic/claude-sonnet-5",
            "fal/bytedance/seedream/v5.5/edit",
        ] {
            assert!(!estimate(&model(key), &huge).is_negative(), "{key}");
        }
    }

    #[test]
    fn constructors_fill_only_what_the_capability_needs() {
        assert_eq!(EstimateInput::for_seconds(2.5), secs(2.5));
        assert_eq!(EstimateInput::for_video(6.0, "720p"), video(6.0, "720p"));
        assert_eq!(EstimateInput::for_images(2, 3), images(2, 3));
        assert_eq!(EstimateInput::for_chars(10), chars(10));
        assert_eq!(EstimateInput::for_tokens(5, None), tokens(5, None));
        assert_eq!(
            EstimateInput::for_seconds(1.0).with_resolution("1080p"),
            video(1.0, "1080p")
        );
    }
}
