//! Validation errors shared by every aggregate.
//!
//! `Series::validate`, `Episode::validate` and `AppSettings::validate` collect *every* violation
//! instead of stopping at the first one, so the UI can mark all faulty fields at once.
//!
//! # Conventions
//!
//! * `path` is the location of the faulty field, relative to the validated aggregate, using
//!   camelCase JSON names and `[index]` for list items (`characters[1].name`,
//!   `script.shots[0].line.text`). It is empty when the value as a whole is faulty.
//! * `code` is a stable, translatable identifier of the form `<field>.<problem>` where `<field>` is
//!   the *leaf* field name (`name`, `referenceImages`, `stability`…) and `<problem>` is one of
//!   `empty`, `tooLong`, `tooFew`, `tooMany`, `outOfRange`, `duplicate`, `invalid`, `unknown`…
//!   (`name.tooLong`, `referenceImages.tooFew`). The UI maps it to a message such as
//!   `validation.name.tooLong`.
//! * `params` carries the values a message may interpolate (`max`, `min`, `value`…).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::hash::Hash;

use serde::{Deserialize, Serialize};

/// One rule violation found by a `validate()` method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ValidationError {
    /// Location of the faulty field (`characters[1].name`); empty for the aggregate itself.
    pub path: String,
    /// Stable, translatable code (`name.tooLong`).
    pub code: String,
    /// Values for message interpolation (`{"max": "40"}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
}

impl ValidationError {
    /// Creates an error without parameters.
    pub fn new(path: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            code: code.into(),
            params: BTreeMap::new(),
        }
    }

    /// Adds an interpolation parameter.
    #[must_use]
    pub fn with_param(mut self, key: &str, value: impl ToString) -> Self {
        self.params.insert(key.to_owned(), value.to_string());
        self
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}", self.code)
        } else {
            write!(f, "{}: {}", self.path, self.code)
        }
    }
}

impl std::error::Error for ValidationError {}

/// Result type of every `validate()` method.
pub type ValidationResult = Result<(), Vec<ValidationError>>;

/// Appends `field` to `base` (`""` + `name` → `name`, `characters[1]` + `name` → `characters[1].name`).
pub(crate) fn join(base: &str, field: &str) -> String {
    if base.is_empty() {
        field.to_owned()
    } else {
        format!("{base}.{field}")
    }
}

/// Appends an index to `base` (`characters` + 1 → `characters[1]`).
pub(crate) fn index(base: &str, i: usize) -> String {
    format!("{base}[{i}]")
}

/// Runs `check` on a fresh collector and turns it into a [`ValidationResult`].
pub(crate) fn run(check: impl FnOnce(&mut Vec<ValidationError>)) -> ValidationResult {
    let mut errors = Vec::new();
    check(&mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Checks a text field: required (non-blank) when `required`, at most `max` characters.
pub(crate) fn check_text(
    out: &mut Vec<ValidationError>,
    base: &str,
    field: &str,
    value: &str,
    required: bool,
    max: usize,
) {
    let path = join(base, field);
    if required && value.trim().is_empty() {
        out.push(ValidationError::new(path, format!("{field}.empty")));
    } else if value.chars().count() > max {
        out.push(ValidationError::new(path, format!("{field}.tooLong")).with_param("max", max));
    }
}

/// Checks that a list holds between `min` and `max` items.
pub(crate) fn check_count(
    out: &mut Vec<ValidationError>,
    base: &str,
    field: &str,
    len: usize,
    min: usize,
    max: usize,
) {
    let path = join(base, field);
    if len < min {
        out.push(ValidationError::new(path, format!("{field}.tooFew")).with_param("min", min));
    } else if len > max {
        out.push(ValidationError::new(path, format!("{field}.tooMany")).with_param("max", max));
    }
}

/// Checks `min <= value <= max` (NaN is out of range).
pub(crate) fn check_range(
    out: &mut Vec<ValidationError>,
    base: &str,
    field: &str,
    value: f32,
    min: f32,
    max: f32,
) {
    if !(min..=max).contains(&value) {
        out.push(
            ValidationError::new(join(base, field), format!("{field}.outOfRange"))
                .with_param("min", min)
                .with_param("max", max)
                .with_param("value", value),
        );
    }
}

/// Checks `0 < value` (and `value <= max` when given). NaN is out of range.
pub(crate) fn check_positive(
    out: &mut Vec<ValidationError>,
    base: &str,
    field: &str,
    value: f32,
    max: Option<f32>,
) {
    if !(value > 0.0 && max.is_none_or(|m| value <= m)) {
        let mut error = ValidationError::new(join(base, field), format!("{field}.outOfRange"))
            .with_param("exclusiveMin", 0)
            .with_param("value", value);
        if let Some(m) = max {
            error = error.with_param("max", m);
        }
        out.push(error);
    }
}

/// Reports every later duplicate in a list. `keys` yields, for each item of the list at
/// `list_path`, the value that must be unique (`None` = not checked, e.g. a blank name already
/// reported as empty). The error goes on `<list_path>[i].<field>` with code `<field>.duplicate`.
pub(crate) fn check_unique<K: Eq + Hash>(
    out: &mut Vec<ValidationError>,
    list_path: &str,
    field: &str,
    keys: impl Iterator<Item = Option<K>>,
) {
    let mut seen = HashSet::new();
    for (i, key) in keys.enumerate() {
        if let Some(key) = key
            && !seen.insert(key)
        {
            out.push(ValidationError::new(
                join(&index(list_path, i), field),
                format!("{field}.duplicate"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_joined_with_dots_and_indexes() {
        assert_eq!(join("", "name"), "name");
        assert_eq!(join(&index("characters", 1), "name"), "characters[1].name");
    }

    #[test]
    fn text_check_distinguishes_empty_and_too_long() {
        let mut out = Vec::new();
        check_text(&mut out, "", "name", "   ", true, 5);
        check_text(&mut out, "", "name", "abcdef", true, 5);
        check_text(&mut out, "", "name", "héllo", true, 5);
        check_text(&mut out, "a", "bible", "", false, 5);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].code, "name.empty");
        assert_eq!(out[1].code, "name.tooLong");
        assert_eq!(out[1].params["max"], "5");
    }

    #[test]
    fn range_check_rejects_nan() {
        let mut out = Vec::new();
        check_range(&mut out, "", "speed", f32::NAN, 0.7, 1.2);
        check_range(&mut out, "", "speed", 1.0, 0.7, 1.2);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].code, "speed.outOfRange");
    }

    #[test]
    fn serializes_to_camel_case_and_skips_empty_params() {
        let e = ValidationError::new("name", "name.empty");
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({"path": "name", "code": "name.empty"})
        );
        assert_eq!(e.to_string(), "name: name.empty");
        assert_eq!(ValidationError::new("", "x.y").to_string(), "x.y");
    }
}
