//! Masking of secrets in strings (constitution II): used for every error message and log line
//! that might echo a request, a header or a provider response.
//!
//! Two layers:
//! - **patterns**: `Authorization` / `xi-api-key` / `x-api-key` headers, `Bearer ...`,
//!   fal's `Key ...`, `sk-or-...` (OpenRouter) and `sk-...` keys, and `key=`/`token=`/
//!   `api_key=` style parameters;
//! - **registered values**: the exact keys loaded from the secret store
//!   ([`register_secret`]), whatever shape they have.

use std::sync::Mutex;

use secrecy::{ExposeSecret, SecretString};

/// What replaces a secret.
pub const REDACTED: &str = "[REDACTED]";

/// Shortest value accepted by [`register_secret`].
const MIN_SECRET_LEN: usize = 4;
/// Shortest token after `Key ` that is treated as a key (and must contain a digit or `:`).
const MIN_KEY_TOKEN_LEN: usize = 8;
/// Shortest generic `sk-...` key body (after `sk-`).
const MIN_SK_BODY_LEN: usize = 20;

/// Keys registered with [`register_secret`] (kept in `SecretString`s: zeroized on drop).
static REGISTRY: Mutex<Vec<SecretString>> = Mutex::new(Vec::new());

/// Registers an API key so that [`redact`] masks it wherever it appears. Values shorter than
/// four characters are ignored (they cannot be real keys and would mangle ordinary text).
pub fn register_secret(value: &str) {
    if value.len() < MIN_SECRET_LEN {
        return;
    }
    let mut registry = REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !registry.iter().any(|known| known.expose_secret() == value) {
        registry.push(SecretString::from(value));
    }
}

/// Masks registered secrets and key-like patterns in `input`.
pub fn redact(input: &str) -> String {
    redact_with(input, &[])
}

/// Like [`redact`], with extra explicit secret values on top of the registered ones.
pub fn redact_with(input: &str, secrets: &[&str]) -> String {
    let mut out = input.to_owned();
    for secret in secrets {
        out = mask_value(&out, secret);
    }
    {
        let registry = REGISTRY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for secret in registry.iter() {
            out = mask_value(&out, secret.expose_secret());
        }
    }
    redact_patterns(&out)
}

fn mask_value(text: &str, secret: &str) -> String {
    if secret.len() < MIN_SECRET_LEN {
        text.to_owned()
    } else {
        text.replace(secret, REDACTED)
    }
}

/// Header and parameter names whose value is a secret. `ambiguous` names (common English words)
/// only count with an `=` separator or a quoted JSON-style name, so prose like
/// "Invalid key: retry" is left alone. `auth` names carry `<scheme> <token>` values.
struct SecretName {
    name: &'static str,
    ambiguous: bool,
    auth: bool,
}

const fn secret_name(name: &'static str, ambiguous: bool, auth: bool) -> SecretName {
    SecretName {
        name,
        ambiguous,
        auth,
    }
}

const SECRET_NAMES: [SecretName; 11] = [
    secret_name("proxy-authorization", false, true),
    secret_name("authorization", false, true),
    secret_name("xi-api-key", false, false),
    secret_name("x-api-key", false, false),
    secret_name("api-key", false, false),
    secret_name("api_key", false, false),
    secret_name("apikey", false, false),
    secret_name("access_token", false, false),
    secret_name("key", true, false),
    secret_name("token", true, false),
    secret_name("secret", true, false),
];

/// Authorization schemes whose token follows after a space.
const SCHEMES: [&str; 4] = ["bearer", "key", "basic", "token"];

/// Masks key-like patterns only (no registered values).
pub fn redact_patterns(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input.is_char_boundary(i)
            && let Some((end, replacement)) = match_at(input, &lower, i)
        {
            out.push_str(&replacement);
            i = end;
            continue;
        }
        // Copy one whole character.
        let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&input[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Tries every rule at byte offset `i`; returns the end of the consumed text and what to emit
/// in its place.
fn match_at(input: &str, lower: &str, i: usize) -> Option<(usize, String)> {
    if i > 0 && input.as_bytes()[i - 1].is_ascii_alphanumeric() {
        return None; // inside a word
    }
    let rest_lower = &lower[i..];
    for entry in &SECRET_NAMES {
        if rest_lower.starts_with(entry.name)
            && let Some(found) = match_named_value(input, lower, i, entry)
        {
            return Some(found);
        }
    }
    if rest_lower.starts_with("bearer ") {
        return match_token_after(input, i, "bearer ".len(), 1, false);
    }
    if rest_lower.starts_with("key ") {
        return match_token_after(input, i, "key ".len(), MIN_KEY_TOKEN_LEN, true);
    }
    if rest_lower.starts_with("sk-or-") {
        return match_sk(input, i, "sk-or-".len(), 1);
    }
    if rest_lower.starts_with("sk-") {
        return match_sk(input, i, "sk-".len(), MIN_SK_BODY_LEN);
    }
    None
}

/// `name`, optional closing quote, `:` or `=`, optional opening quote, then the secret value.
fn match_named_value(
    input: &str,
    lower: &str,
    start: usize,
    entry: &SecretName,
) -> Option<(usize, String)> {
    let mut j = start + entry.name.len();
    let quote_end = skip_quote(input, j);
    let name_was_quoted = quote_end != j;
    j = quote_end;
    j = skip_blanks(input, j);
    let separator = *input.as_bytes().get(j)?;
    match separator {
        b'=' => {}
        b':' if !entry.ambiguous || name_was_quoted => {}
        _ => return None,
    }
    j = skip_blanks(input, j + 1);
    j = skip_quote(input, j);
    let value_start = j;
    if input[value_start..].starts_with(REDACTED) {
        let end = value_start + REDACTED.len();
        return Some((end, input[start..end].to_owned()));
    }
    let first_end = take_value(input, value_start);
    if first_end == value_start {
        return None;
    }
    let (secret_start, secret_end) = if entry.auth
        && SCHEMES.contains(&&lower[value_start..first_end])
        && input[first_end..].starts_with(' ')
    {
        let token_start = skip_blanks(input, first_end);
        if input[token_start..].starts_with(REDACTED) {
            let end = token_start + REDACTED.len();
            return Some((end, input[start..end].to_owned()));
        }
        let token_end = take_value(input, token_start);
        if token_end == token_start {
            return None; // a scheme with no token: nothing to hide
        }
        (token_start, token_end)
    } else {
        (value_start, first_end)
    };
    Some((
        secret_end,
        format!("{}{REDACTED}", &input[start..secret_start]),
    ))
}

/// A word (`Bearer`, `Key`) followed by blanks and a token. With `needs_digit_or_colon`, the
/// token must look like a key rather than a word.
fn match_token_after(
    input: &str,
    start: usize,
    word_len: usize,
    min_len: usize,
    needs_digit_or_colon: bool,
) -> Option<(usize, String)> {
    let token_start = skip_blanks(input, start + word_len);
    if input[token_start..].starts_with(REDACTED) {
        return None;
    }
    let token_end = take_value(input, token_start);
    let token = &input[token_start..token_end];
    if token.len() < min_len
        || (needs_digit_or_colon && !token.bytes().any(|b| b.is_ascii_digit() || b == b':'))
    {
        return None;
    }
    Some((
        token_end,
        format!("{}{REDACTED}", &input[start..token_start]),
    ))
}

/// `sk-or-<body>` / `sk-<body>`: the whole key is replaced.
fn match_sk(
    input: &str,
    start: usize,
    prefix_len: usize,
    min_body: usize,
) -> Option<(usize, String)> {
    let body_start = start + prefix_len;
    let body_len = input[body_start..]
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        .count();
    if body_len < min_body {
        return None;
    }
    Some((body_start + body_len, REDACTED.to_owned()))
}

/// End of the run of value characters starting at `from`.
fn take_value(input: &str, from: usize) -> usize {
    let len: usize = input[from..]
        .chars()
        .take_while(|c| is_value_char(*c))
        .map(char::len_utf8)
        .sum();
    from + len
}

fn is_value_char(c: char) -> bool {
    !(c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '\\' | ',' | ';' | '&' | '}' | ')' | ']' | '<' | '>'
        ))
}

fn skip_blanks(input: &str, mut from: usize) -> usize {
    while matches!(input.as_bytes().get(from), Some(b' ' | b'\t')) {
        from += 1;
    }
    from
}

/// Skips an optional quote, possibly escaped (`"`, `'`, `\"`).
fn skip_quote(input: &str, from: usize) -> usize {
    let bytes = input.as_bytes();
    let mut j = from;
    if bytes.get(j) == Some(&b'\\') {
        j += 1;
    }
    if matches!(bytes.get(j), Some(b'"' | b'\'')) {
        j + 1
    } else {
        from
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_header_value_is_masked_but_scheme_kept() {
        assert_eq!(
            redact("Authorization: Bearer abc.DEF-123_xyz"),
            "Authorization: Bearer [REDACTED]"
        );
        assert_eq!(
            redact("authorization: bearer abc123"),
            "authorization: bearer [REDACTED]"
        );
        assert_eq!(
            redact("Authorization: Key 8f2e4c1a-0000-1111-2222-333344445555:deadbeefcafe"),
            "Authorization: Key [REDACTED]"
        );
        assert_eq!(
            redact("Proxy-Authorization: Basic dXNlcjpwYXNz"),
            "Proxy-Authorization: Basic [REDACTED]"
        );
        assert_eq!(
            redact("Authorization: rawtokenvalue123"),
            "Authorization: [REDACTED]"
        );
    }

    #[test]
    fn api_key_headers_are_masked() {
        assert_eq!(
            redact("xi-api-key: abcdef0123456789"),
            "xi-api-key: [REDACTED]"
        );
        assert_eq!(redact("X-Api-Key: zzz999yyy"), "X-Api-Key: [REDACTED]");
        assert_eq!(redact("api-key=hello12345"), "api-key=[REDACTED]");
    }

    #[test]
    fn debug_formatted_headers_are_masked() {
        let debug =
            r#"{"authorization": "Bearer abc123def", "xi-api-key": "k-99887766", "accept": "*/*"}"#;
        assert_eq!(
            redact(debug),
            r#"{"authorization": "Bearer [REDACTED]", "xi-api-key": "[REDACTED]", "accept": "*/*"}"#
        );
        let escaped = r#"{\"authorization\": \"Bearer abc123def\"}"#;
        assert_eq!(
            redact(escaped),
            r#"{\"authorization\": \"Bearer [REDACTED]\"}"#
        );
    }

    #[test]
    fn bare_bearer_and_key_tokens_are_masked() {
        assert_eq!(
            redact("sent Bearer abc.def-123 to server"),
            "sent Bearer [REDACTED] to server"
        );
        assert_eq!(
            redact("header was Key 1234abcd-5678:deadbeef end"),
            "header was Key [REDACTED] end"
        );
    }

    #[test]
    fn openrouter_and_generic_sk_keys_are_masked() {
        assert_eq!(
            redact("bad key sk-or-v1-0123456789abcdef0123 provided"),
            "bad key [REDACTED] provided"
        );
        assert_eq!(
            redact(r#"{"api_key":"sk-or-v1-abc"}"#),
            r#"{"api_key":"[REDACTED]"}"#
        );
        assert_eq!(
            redact("token sk-ant-api03-0123456789abcdefghij0123 here"),
            "token [REDACTED] here"
        );
        // Too short to be a key: left alone.
        assert_eq!(redact("the sk-short code"), "the sk-short code");
    }

    #[test]
    fn key_and_token_query_parameters_are_masked() {
        assert_eq!(
            redact("GET https://api.test/v1/x?key=SECRET123&foo=bar failed"),
            "GET https://api.test/v1/x?key=[REDACTED]&foo=bar failed"
        );
        assert_eq!(
            redact("https://api.test/?access_token=tok_abc&api_key=xyz987"),
            "https://api.test/?access_token=[REDACTED]&api_key=[REDACTED]"
        );
        assert_eq!(
            redact(r#"{"token": "abc123"}"#),
            r#"{"token": "[REDACTED]"}"#
        );
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for text in [
            "Key frames are required",
            "The key is missing",
            "Invalid key: please retry",
            "monkey=banana",
            "Clé invalide : réessayez, élève",
            "Bearer",
            "HTTP 429: rate limit exceeded",
            "",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn redaction_is_idempotent() {
        let once = redact("Authorization: Bearer abc123 and sk-or-v1-zzzzzzzz and ?key=abc999");
        assert_eq!(redact(&once), once);
    }

    #[test]
    fn registered_secrets_are_masked_wherever_they_appear() {
        register_secret("my-very-secret-value-42");
        assert_eq!(
            redact("oops my-very-secret-value-42, again my-very-secret-value-42!"),
            "oops [REDACTED], again [REDACTED]!"
        );
    }

    #[test]
    fn explicit_secrets_are_masked_and_tiny_ones_ignored() {
        assert_eq!(
            redact_with("value=Zq9-plain here", &["Zq9-plain"]),
            "value=[REDACTED] here"
        );
        assert_eq!(redact_with("abc", &["ab", ""]), "abc");
        register_secret("ab");
        register_secret("");
        assert_eq!(redact("abcdefgh"), "abcdefgh");
    }

    #[test]
    fn patterns_only_variant_ignores_registered_values() {
        register_secret("another-registered-secret-77");
        assert_eq!(
            redact_patterns("another-registered-secret-77"),
            "another-registered-secret-77"
        );
        assert_eq!(redact("another-registered-secret-77"), REDACTED);
    }
}
