//! Translation coverage of the messages the backend can emit (FR-037, T066).
//!
//! The engine never sends a sentence to the UI, only a translation key (`AppError.i18nKey`) and,
//! for a rejected input, violation codes (`ValidationError.code`, translated under
//! `violations.<code>`). A key that is missing from `fr.json` or `en.json` shows the generic
//! message (or « code inconnu »), so the user loses the explanation of what went wrong and what to
//! do. These tests read the Rust sources of the workspace and fail, listing them, as soon as a key
//! or a code the backend emits is not translated in both languages.
//!
//! What is checked, and how:
//!
//! * every `"errors.…"` string literal of the production code (test modules and `tests/`
//!   directories are left out) is looked up in both language files;
//! * the keys built from an enum (`errors.provider.<kind>`) are checked by enumerating the enum,
//!   through the same conversions the engine and the UI use;
//! * the codes of `ValidationError::new(path, "code")` and of the `check_*` helpers of
//!   `tc-domain` (`check_text(out, base, "name", …)` can say `name.empty` and `name.tooLong`), and
//!   of the small helpers of the engine (`out_of_range`, `check_gain`, `image_missing`) are looked
//!   up under `violations.`.
//!
//! The scan is textual, so a code assembled by hand elsewhere (`format!("{leaf}.outOfRange")` in
//! a function that does not know its field) is out of its reach: the UI shows the code of such a
//! violation when it has no message (`violations.unknown`), which stays readable.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tc_engine::AppError;
use tc_providers::{ProviderError, ProviderErrorKind};

// ------------------------------------------------------------------------------ sources

/// Every `.rs` file of the production code of the workspace crates and of this crate.
fn source_files() -> Vec<PathBuf> {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut roots = vec![app.join("src")];
    let crates = app.join("../../crates");
    let mut members: Vec<PathBuf> = fs::read_dir(&crates)
        .expect("the crates directory of the workspace")
        .map(|entry| entry.expect("a directory entry").path().join("src"))
        .filter(|path| path.is_dir())
        .collect();
    members.sort();
    roots.extend(members);

    let mut files = Vec::new();
    for root in roots {
        collect_rs_files(&root, &mut files);
    }
    // This file spells the patterns it looks for: it must not find itself.
    files.retain(|path| path.file_name().is_none_or(|name| name != "i18n_check.rs"));
    files
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("a readable source directory")
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

/// The production part of a source file: everything before its `#[cfg(test)] mod …` (clippy's
/// `items_after_test_module` keeps the test module last).
fn production_part(source: &str) -> &str {
    let mut offset = 0;
    let mut cfg_test_at = None;
    for line in source.split_inclusive('\n') {
        if let Some(start) = cfg_test_at
            && line.trim_start().starts_with("mod ")
        {
            return &source[..start];
        }
        cfg_test_at = (line.trim_end() == "#[cfg(test)]").then_some(offset);
        offset += line.len();
    }
    source
}

/// The production code of every source file, with the path it comes from (for the messages).
fn production_sources() -> Vec<(PathBuf, String)> {
    source_files()
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("a readable source file");
            let production = production_part(&text).to_owned();
            (path, production)
        })
        .collect()
}

/// `text` without its line comments (`//`, `///`, `//!`): quotes in a comment are prose.
fn without_comments(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

// ----------------------------------------------------------------------- literal scanning

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

/// The `"errors.…"` string literals of `code` that are complete keys.
///
/// A literal followed by something else than the closing quote is not a key, and neither is a
/// prefix (`starts_with("errors.render.")`, ending with a dot, or the argument of `starts_with`).
fn error_key_literals(code: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let mut rest = code;
    let mut consumed = 0;
    while let Some(found) = rest.find("\"errors.") {
        let start = consumed + found;
        let body_start = start + 1;
        let body: String = code[body_start..]
            .chars()
            .take_while(|c| is_key_char(*c))
            .collect();
        let end = body_start + body.len();
        let is_complete = code[end..].starts_with('"') && !body.ends_with('.');
        let is_prefix_test = code[..start].trim_end().ends_with("starts_with(");
        if is_complete && !is_prefix_test {
            keys.insert(body);
        }
        consumed = end;
        rest = &code[consumed..];
    }
    keys
}

/// The content of `argument` when it is one plain string literal (`"name.empty"`).
fn plain_literal(argument: &str) -> Option<&str> {
    let inner = argument.trim().strip_prefix('"')?.strip_suffix('"')?;
    (!inner.contains('"') && !inner.contains('\\')).then_some(inner)
}

/// The arguments of the call whose `(` is just before `after_paren`, split on its top-level
/// commas. `None` when the call is not closed. Strings and char literals are skipped over.
fn call_arguments(code: &str, after_paren: usize) -> Option<Vec<String>> {
    let bytes = code.as_bytes();
    let mut depth = 1_usize;
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut i = after_paren;
    while i < bytes.len() {
        let c = bytes[i] as char;
        match c {
            '"' => {
                // A string literal, up to its closing quote.
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += if bytes[j] == b'\\' { 2 } else { 1 };
                }
                current.push_str(&code[i..=j.min(bytes.len() - 1)]);
                i = j + 1;
                continue;
            }
            '\'' if code[i..].len() >= 3 && bytes[i + 2] == b'\'' => {
                // A char literal such as `'('`, which must not count as a bracket.
                current.push_str(&code[i..i + 3]);
                i += 3;
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    if !current.trim().is_empty() {
                        arguments.push(current.trim().to_owned());
                    }
                    return Some(arguments);
                }
            }
            ',' if depth == 1 => {
                arguments.push(current.trim().to_owned());
                current.clear();
                i += 1;
                continue;
            }
            _ => {}
        }
        current.push(c);
        i += 1;
    }
    None
}

/// The arguments of every call of `callee(` in `code` (not its definition, not a longer name).
fn calls_of(code: &str, callee: &str) -> Vec<Vec<String>> {
    let needle = format!("{callee}(");
    let mut calls = Vec::new();
    for (position, _) in code.match_indices(&needle) {
        let before = &code[..position];
        let preceded_by_name = before
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let is_definition = before.trim_end().ends_with("fn");
        if preceded_by_name || is_definition {
            continue;
        }
        if let Some(arguments) = call_arguments(code, position + needle.len()) {
            calls.push(arguments);
        }
    }
    calls
}

/// Every violation code the scanned code is sure to be able to emit.
fn violation_codes(code: &str) -> BTreeSet<String> {
    let mut codes = BTreeSet::new();

    // `ValidationError::new(path, "code")`.
    for arguments in calls_of(code, "ValidationError::new") {
        if let Some(literal) = arguments
            .get(1)
            .and_then(|argument| plain_literal(argument))
        {
            codes.insert(literal.to_owned());
        }
    }

    // The helpers of `tc-domain` build `<field>.<problem>`: the field is their third argument.
    let field_of = |arguments: &[String]| -> Option<String> {
        arguments
            .get(2)
            .and_then(|argument| plain_literal(argument))
            .map(str::to_owned)
    };
    let is_unbounded = |argument: Option<&String>| argument.is_some_and(|a| a == "usize::MAX");
    for arguments in calls_of(code, "check_text") {
        if let Some(field) = field_of(&arguments) {
            if arguments.get(4).is_some_and(|required| required == "true") {
                codes.insert(format!("{field}.empty"));
            }
            if !is_unbounded(arguments.get(5)) {
                codes.insert(format!("{field}.tooLong"));
            }
        }
    }
    for arguments in calls_of(code, "check_count") {
        if let Some(field) = field_of(&arguments) {
            if arguments.get(4).is_some_and(|min| min != "0") {
                codes.insert(format!("{field}.tooFew"));
            }
            if !is_unbounded(arguments.get(5)) {
                codes.insert(format!("{field}.tooMany"));
            }
        }
    }
    // Helpers that build one code from a literal field: (helper, position of the field, problem).
    const FIELD_HELPERS: [(&str, usize, &str); 6] = [
        ("check_range", 2, "outOfRange"),
        ("check_positive", 2, "outOfRange"),
        ("check_unique", 2, "duplicate"),
        ("check_gain", 2, "outOfRange"),
        ("out_of_range", 1, "outOfRange"),
        ("image_missing", 0, "imageMissing"),
    ];
    for (helper, position, problem) in FIELD_HELPERS {
        for arguments in calls_of(code, helper) {
            if let Some(field) = arguments
                .get(position)
                .and_then(|argument| plain_literal(argument))
            {
                codes.insert(format!("{field}.{problem}"));
            }
        }
    }
    codes
}

// ------------------------------------------------------------------------ translations

/// The paths of the strings of a language file, with `_one` / `_other` plural suffixes removed.
fn translated_keys(language: &str) -> BTreeSet<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../src/i18n")
        .join(format!("{language}.json"));
    let text = fs::read_to_string(&path).expect("a language file");
    let root: Value = serde_json::from_str(&text).expect("valid JSON");
    let mut keys = BTreeSet::new();
    collect_keys(&root, "", &mut keys);
    keys
}

fn collect_keys(value: &Value, path: &str, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (name, child) in map {
                let child_path = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}.{name}")
                };
                collect_keys(child, &child_path, out);
            }
        }
        Value::String(text) if !text.trim().is_empty() => {
            let singular = path
                .strip_suffix("_one")
                .or_else(|| path.strip_suffix("_other"))
                .unwrap_or(path);
            out.insert(singular.to_owned());
        }
        _ => {}
    }
}

/// The keys of `wanted` that `fr.json` or `en.json` does not translate, as `key (fr, en)` lines.
fn untranslated<'a>(wanted: impl IntoIterator<Item = &'a String>, prefix: &str) -> Vec<String> {
    let languages = [("fr", translated_keys("fr")), ("en", translated_keys("en"))];
    wanted
        .into_iter()
        .filter_map(|key| {
            let full = format!("{prefix}{key}");
            let missing: Vec<&str> = languages
                .iter()
                .filter(|(_, keys)| !keys.contains(&full))
                .map(|(language, _)| *language)
                .collect();
            (!missing.is_empty()).then(|| format!("{full} (missing in {})", missing.join(", ")))
        })
        .collect()
}

// ----------------------------------------------------------------------------- tests

/// A provider error kind of each variant. The `match` makes a new variant a compile error here,
/// so a kind cannot be added to the engine without its translation being checked.
fn every_provider_error_kind() -> Vec<ProviderErrorKind> {
    let kinds = vec![
        ProviderErrorKind::InvalidKey,
        ProviderErrorKind::NoCredit,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(30),
        },
        ProviderErrorKind::Transient,
        ProviderErrorKind::Ambiguous,
        ProviderErrorKind::ContentRejected,
        ProviderErrorKind::InvalidRequest,
        ProviderErrorKind::ModelUnavailable,
        ProviderErrorKind::Download,
        ProviderErrorKind::Unknown,
    ];
    for kind in &kinds {
        match kind {
            ProviderErrorKind::InvalidKey
            | ProviderErrorKind::NoCredit
            | ProviderErrorKind::RateLimited { .. }
            | ProviderErrorKind::Transient
            | ProviderErrorKind::Ambiguous
            | ProviderErrorKind::ContentRejected
            | ProviderErrorKind::InvalidRequest
            | ProviderErrorKind::ModelUnavailable
            | ProviderErrorKind::Download
            | ProviderErrorKind::Unknown => {}
        }
    }
    kinds
}

/// `no_credit` as the UI turns a stored job error code into a key: `noCredit`.
fn camel_case(code: &str) -> String {
    let mut out = String::new();
    let mut upper_next = false;
    for c in code.chars() {
        if c == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(c.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn every_error_key_the_backend_emits_is_translated_in_both_languages() {
    let mut keys = BTreeSet::new();
    for (_, code) in production_sources() {
        keys.extend(error_key_literals(&without_comments(&code)));
    }
    // A scan that finds nothing would pass for the wrong reason.
    for known in ["errors.budgetExceeded", "errors.provider.noCredit"] {
        assert!(keys.contains(known), "the scan does not find {known}");
    }
    assert!(keys.len() > 50, "the scan found only {} keys", keys.len());

    let missing = untranslated(&keys, "");

    assert!(
        missing.is_empty(),
        "error keys the backend emits without a translation:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn every_provider_error_kind_has_a_translated_key_for_the_engine_and_for_the_jobs() {
    let mut keys = BTreeSet::new();
    for kind in every_provider_error_kind() {
        // What a failed command carries...
        let app_error = AppError::from(ProviderError::new(kind.clone(), "provider said no"));
        keys.insert(app_error.i18n_key);
        // ...and what the UI derives from the code stored on a failed job (`lib/jobs.ts`).
        keys.insert(format!("errors.provider.{}", camel_case(kind.code())));
    }
    assert_eq!(keys.len(), 10, "one key per kind, the same on both paths");

    let missing = untranslated(&keys, "");

    assert!(
        missing.is_empty(),
        "provider error keys without a translation:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn every_violation_code_the_domain_emits_is_translated_in_both_languages() {
    let mut codes = BTreeSet::new();
    for (_, code) in production_sources() {
        codes.extend(violation_codes(&without_comments(&code)));
    }
    for known in ["name.empty", "name.tooLong", "outS.exceedsFile"] {
        assert!(codes.contains(known), "the scan does not find {known}");
    }
    assert!(
        codes.len() > 30,
        "the scan found only {} codes",
        codes.len()
    );

    let missing = untranslated(&codes, "violations.");

    assert!(
        missing.is_empty(),
        "violation codes without a translation:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn the_scan_reads_keys_and_codes_the_way_the_sources_write_them() {
    let code = r#"
        const A: &str = "errors.first";
        let b = AppError::new(kind, message, "errors.nested.second");
        if key.starts_with("errors.prefix.") || key.starts_with("errors.stem") {}
        let c = format!("errors.{kind}");
        out.push(ValidationError::new(join(base, "model"), "model.empty"));
        out.push(ValidationError::new(path, format!("{field}.empty")));
        check_text(out, base, "bible", &self.bible, false, BIBLE_MAX);
        check_text(out, base, "name", &self.name, true, usize::MAX);
        check_count(out, base, "images", self.images.len(), 0, IMAGES_MAX);
        check_range(out, base, "stability", self.stability, 0.0, 1.0);
        check_unique(out, "sets", "id", ids);
        problems.push(out_of_range(path, "volumeDb", &GAIN_DB));
        violations.push(image_missing("endCard"));
        pub(crate) fn check_text(out: &mut Vec<ValidationError>, base: &str, field: &str) {}
        fn out_of_range(path: &str, leaf: &str, range: &RangeInclusive<f32>) -> ValidationError {}
    "#;

    let keys = error_key_literals(code);
    let codes = violation_codes(code);

    assert_eq!(
        keys.iter().map(String::as_str).collect::<Vec<_>>(),
        ["errors.first", "errors.nested.second"]
    );
    assert_eq!(
        codes.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "bible.tooLong",
            "endCard.imageMissing",
            "id.duplicate",
            "images.tooMany",
            "model.empty",
            "name.empty",
            "stability.outOfRange",
            "volumeDb.outOfRange",
        ]
    );
}

#[test]
fn the_test_module_of_a_file_is_not_scanned() {
    let source = "const A: &str = \"errors.real\";\n\n#[cfg(test)]\nmod tests {\n    const B: &str = \"errors.fake\";\n}\n";

    let keys = error_key_literals(production_part(source));

    assert_eq!(
        keys.iter().map(String::as_str).collect::<Vec<_>>(),
        ["errors.real"]
    );
}
