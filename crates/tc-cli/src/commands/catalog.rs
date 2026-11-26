//! `toon catalog check` and `toon catalog list`: the model catalog (embedded + the override of
//! the workspace), without opening the engine.

use std::path::Path;

use serde_json::{Value, json};
use tc_catalog::{Catalog, CatalogSource, CatalogWarning, ModelSpec, Pricing};
use tc_domain::Capability;

use crate::error::{CliError, EXIT_BUSINESS, EXIT_OK};
use crate::output::{Outcome, table, usd};
use crate::session::{catalog_override_path, workspace_dir};

/// `toon catalog check [FILE]`: validates a catalog file (or, without one, the embedded catalog
/// and the override of the workspace) and lists the entries that would be ignored. Exit `2`
/// when the file has a problem.
pub fn check(workspace: Option<&Path>, file: Option<&Path>) -> Result<Outcome, CliError> {
    let (checked, catalog, warnings) = match file {
        Some(file) => {
            if !file.is_file() {
                return Err(CliError::Usage(format!("{} is not a file", file.display())));
            }
            let (catalog, warnings) = Catalog::load(Catalog::embedded(), Some(file));
            (Some(file.to_owned()), catalog, warnings)
        }
        None => {
            let dir = workspace_dir(workspace)?;
            let (catalog, warnings) = Catalog::load_embedded(Some(&catalog_override_path(&dir)));
            (None, catalog, warnings)
        }
    };
    // With a file, only its own problems fail the check: the embedded catalog is ours.
    let failing = warnings
        .iter()
        .filter(|warning| file.is_none() || warning.source == CatalogSource::Override)
        .count();
    let ok = failing == 0;

    let mut text = match &checked {
        Some(file) => format!("catalog file: {}\n", file.display()),
        None => "embedded catalog and override of the workspace\n".to_owned(),
    };
    text.push_str(&format!("{} models usable\n", catalog.models().len()));
    if warnings.is_empty() {
        text.push_str("no problem found\n");
    } else {
        text.push_str(&format!(
            "{} entry(ies) ignored or adjusted:\n",
            warnings.len()
        ));
        for warning in &warnings {
            text.push_str(&format!("  {warning}\n"));
        }
    }
    let json = json!({
        "ok": ok,
        "file": checked.as_ref().map(|file| file.display().to_string()),
        "models": catalog.models().len(),
        "warnings": warnings_json(&warnings),
    });
    let code = if ok { EXIT_OK } else { EXIT_BUSINESS };
    Ok(Outcome::with_code(code, json, text))
}

/// `toon catalog list [--capability CAP]`: the models and their prices. A bad entry of the
/// override is a warning on stderr, never a failure.
pub fn list(workspace: Option<&Path>, capability: Option<Capability>) -> Result<Outcome, CliError> {
    let dir = workspace_dir(workspace)?;
    let (catalog, warnings) = Catalog::load_embedded(Some(&catalog_override_path(&dir)));
    for warning in &warnings {
        crate::output::progress(&format!("warning: {warning}"));
    }

    let models: Vec<&ModelSpec> = catalog
        .models()
        .iter()
        .filter(|model| capability.is_none_or(|wanted| model.capability == wanted))
        .collect();
    let is_default = |model: &ModelSpec| {
        catalog
            .default_for(model.capability)
            .is_some_and(|default| default.model_ref() == model.model_ref())
    };

    let mut rows = vec![vec![
        "PROVIDER".to_owned(),
        "MODEL".to_owned(),
        "CAPABILITY".to_owned(),
        "PRICE".to_owned(),
        "NOTES".to_owned(),
    ]];
    let mut listed = Vec::new();
    for model in models {
        let default = is_default(model);
        let price = price_label(&model.pricing);
        let notes = [
            default.then_some("default"),
            model.deprecated.then_some("deprecated"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        rows.push(vec![
            model.provider.to_string(),
            model.model_id.clone(),
            model.capability.to_string(),
            price.clone(),
            notes,
        ]);
        listed.push(json!({
            "provider": model.provider.as_str(),
            "model": model.model_id,
            "capability": model.capability,
            "displayName": model.display_name,
            "price": price,
            "pricing": model.pricing,
            "default": default,
            "deprecated": model.deprecated,
        }));
    }
    let json = json!({
        "updatedAt": catalog.updated_at(),
        "models": listed,
        "warnings": warnings_json(&warnings),
    });
    Ok(Outcome::ok(json, table(&rows)))
}

fn warnings_json(warnings: &[CatalogWarning]) -> Vec<Value> {
    warnings
        .iter()
        .map(|warning| {
            json!({
                "source": warning.source,
                "entry": warning.entry,
                "message": warning.message,
            })
        })
        .collect()
}

/// How a model is billed, in one phrase (`$0.08/s`, `$0.002/image`...).
fn price_label(pricing: &Pricing) -> String {
    match pricing {
        Pricing::PerSecond {
            usd_micros_per_second,
            by_resolution,
            min_billed_seconds,
        } => {
            let mut rates: Vec<String> = by_resolution
                .iter()
                .map(|(resolution, price)| format!("{resolution} {}/s", usd(*price)))
                .collect();
            if let Some(flat) = usd_micros_per_second {
                rates.insert(0, format!("{}/s", usd(*flat)));
            }
            let mut label = rates.join(", ");
            if let Some(minimum) = min_billed_seconds {
                label.push_str(&format!(" (min {minimum} s)"));
            }
            label
        }
        Pricing::PerMinute {
            usd_micros_per_minute,
            round_up_to_minute,
        } => format!(
            "{}/min{}",
            usd(*usd_micros_per_minute),
            if *round_up_to_minute {
                " (rounded up)"
            } else {
                ""
            }
        ),
        Pricing::PerImage {
            usd_micros_per_image,
            usd_micros_per_reference_image,
        } => {
            let mut label = format!("{}/image", usd(*usd_micros_per_image));
            if let Some(reference) = usd_micros_per_reference_image {
                label.push_str(&format!(" (+{}/reference)", usd(*reference)));
            }
            label
        }
        Pricing::PerThousandChars {
            usd_micros_per_1k_chars,
        } => format!("{}/1k chars", usd(*usd_micros_per_1k_chars)),
        Pricing::PerMillionTokens {
            input_usd_micros_per_m_tok,
            output_usd_micros_per_m_tok,
            ..
        } => format!(
            "{} in + {} out per 1M tokens",
            usd(*input_usd_micros_per_m_tok),
            usd(*output_usd_micros_per_m_tok)
        ),
        Pricing::PerRequest {
            usd_micros,
            included_seconds,
            usd_micros_per_extra_second,
        } => {
            let mut label = format!("{}/request", usd(*usd_micros));
            if let (Some(included), Some(extra)) = (included_seconds, usd_micros_per_extra_second) {
                label.push_str(&format!(" (+{}/s beyond {included} s)", usd(*extra)));
            }
            label
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use tc_domain::UsdMicros;

    use super::*;

    #[test]
    fn a_price_says_what_it_is_per() {
        let micros = UsdMicros::new;
        assert_eq!(
            price_label(&Pricing::PerSecond {
                usd_micros_per_second: Some(micros(80_000)),
                by_resolution: BTreeMap::new(),
                min_billed_seconds: Some(5.0),
            }),
            "$0.08/s (min 5 s)"
        );
        assert_eq!(
            price_label(&Pricing::PerSecond {
                usd_micros_per_second: None,
                by_resolution: BTreeMap::from([
                    ("1080p".to_owned(), micros(140_000)),
                    ("720p".to_owned(), micros(70_000)),
                ]),
                min_billed_seconds: None,
            }),
            "1080p $0.14/s, 720p $0.07/s"
        );
        assert_eq!(
            price_label(&Pricing::PerThousandChars {
                usd_micros_per_1k_chars: micros(80_000)
            }),
            "$0.08/1k chars"
        );
        assert_eq!(
            price_label(&Pricing::PerImage {
                usd_micros_per_image: micros(150_000),
                usd_micros_per_reference_image: Some(micros(10_000)),
            }),
            "$0.15/image (+$0.01/reference)"
        );
        assert_eq!(
            price_label(&Pricing::PerMillionTokens {
                input_usd_micros_per_m_tok: micros(2_000_000),
                output_usd_micros_per_m_tok: micros(10_000_000),
                estimated_output_tokens: 4000,
            }),
            "$2.00 in + $10.00 out per 1M tokens"
        );
    }
}
