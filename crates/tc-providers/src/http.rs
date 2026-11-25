//! Shared HTTP client of the provider adapters.
//!
//! Wraps a `reqwest::Client` (rustls) with the connection timeout, the `User-Agent`, a redirect
//! policy that never carries a key to another origin, and the classification of transport
//! failures into [`ProviderError`]s:
//!
//! - nothing could have been sent (DNS, refused connection, TLS handshake) -> `Transient`;
//! - the request may have reached the provider (timeout, connection reset, truncated response)
//!   -> `Ambiguous` for a paid call ([`CallKind::Paid`]), which the engine never retries on its
//!   own (constitution III), and `Transient` for a free one ([`CallKind::Free`]).

use std::time::{Duration, SystemTime};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, RequestBuilder, Response, redirect};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;

use crate::error::{ProviderError, ProviderErrorKind};
use crate::redact::{redact, register_secret};

/// Time allowed to establish a connection.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Total time allowed to a free call (key verification, voice listing).
pub const FREE_CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// `User-Agent` of every request.
pub const USER_AGENT: &str = concat!("toon-creator/", env!("CARGO_PKG_VERSION"));

/// Redirects followed before giving up.
const MAX_REDIRECTS: usize = 5;
/// Bytes of an error response body read to build the error message.
const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;

/// Whether a failed request may already have been billed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    /// Free or idempotent call (key verification, voice listing, polling, status, download):
    /// any network failure is `Transient`.
    Free,
    /// Paid generation submit: a failure after the request left the machine is `Ambiguous`.
    Paid,
}

/// HTTP client shared by all adapters (cheap to clone).
#[derive(Debug, Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
}

impl HttpClient {
    /// Client for provider API calls. Redirects are followed only within the same origin
    /// (scheme, host, port) so that a key header can never reach another server.
    pub fn new() -> Result<Self, ProviderError> {
        Self::build(same_origin_redirects())
    }

    /// Client for downloading generated media from provider URLs (no key is ever attached to
    /// these requests, see contracts/provider-adapter.md section 6): follows redirects anywhere.
    pub fn for_downloads() -> Result<Self, ProviderError> {
        Self::build(redirect::Policy::limited(10))
    }

    fn build(policy: redirect::Policy) -> Result<Self, ProviderError> {
        let inner = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(USER_AGENT)
            .redirect(policy)
            .build()
            .map_err(|e| {
                ProviderError::new(
                    ProviderErrorKind::Unknown,
                    format!(
                        "cannot initialise the HTTP client: {}",
                        error_chain(&e.without_url())
                    ),
                )
            })?;
        Ok(Self { inner })
    }

    /// A request with the given method, URL and total timeout (connection, sending and reading
    /// the response). Send it with [`send_classified`].
    pub fn request(&self, method: Method, url: &str, timeout: Duration) -> RequestBuilder {
        self.inner.request(method, url).timeout(timeout)
    }

    /// `GET` request, see [`HttpClient::request`].
    pub fn get(&self, url: &str, timeout: Duration) -> RequestBuilder {
        self.request(Method::GET, url, timeout)
    }

    /// `POST` request, see [`HttpClient::request`].
    pub fn post(&self, url: &str, timeout: Duration) -> RequestBuilder {
        self.request(Method::POST, url, timeout)
    }
}

fn same_origin_redirects() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        let same_origin = attempt
            .previous()
            .last()
            .is_some_and(|previous| previous.origin() == attempt.url().origin());
        if !same_origin {
            attempt.stop()
        } else if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

/// Sends `request`; HTTP statuses are returned as they come (see [`ensure_success`]), transport
/// failures are classified into a [`ProviderError`] according to `kind`.
pub async fn send_classified(
    request: RequestBuilder,
    kind: CallKind,
) -> Result<Response, ProviderError> {
    request
        .send()
        .await
        .map_err(|err| classify_transport_error(err, kind))
}

/// Maps a `reqwest` failure to a [`ProviderError`]; also usable for errors raised while reading
/// a response body (`bytes()`, `chunk()`), which always happen after the request was sent.
///
/// The URL is dropped from the error (it may carry a `key=` parameter) and the message is
/// redacted.
pub fn classify_transport_error(err: reqwest::Error, kind: CallKind) -> ProviderError {
    let err = err.without_url();
    let (error_kind, what) = if err.is_builder() {
        (
            ProviderErrorKind::InvalidRequest,
            "the request could not be built",
        )
    } else if err.is_redirect() {
        (ProviderErrorKind::Unknown, "redirect refused or looping")
    } else if err.is_connect() {
        // DNS, refused connection, TLS handshake (connect timeout included): nothing was sent.
        (
            ProviderErrorKind::Transient,
            "could not connect to the provider",
        )
    } else if err.is_timeout() {
        (after_send(kind), "the request timed out")
    } else {
        (after_send(kind), "the request failed in transit")
    };
    ProviderError::new(error_kind, format!("{what}: {}", error_chain(&err)))
}

/// Kind of a failure that may happen once the request has left the machine.
fn after_send(kind: CallKind) -> ProviderErrorKind {
    match kind {
        CallKind::Paid => ProviderErrorKind::Ambiguous,
        CallKind::Free => ProviderErrorKind::Transient,
    }
}

/// Passes a 2xx response through; turns anything else into a [`ProviderError`] built with
/// [`ProviderError::from_http_status`] (generic status table, `Retry-After`, body excerpt).
/// Adapters refine the kind with provider-specific codes when they need to: see
/// [`ensure_success_with`].
pub async fn ensure_success(response: Response) -> Result<Response, ProviderError> {
    ensure_success_with(response, |failure| {
        ProviderError::from_http_status(failure.status, failure.retry_after_s, &failure.body)
    })
    .await
}

/// A non-success response whose body has been read, handed to a provider's error mapper (see
/// [`ensure_success_with`]). Mappers are pure functions of this value, so they are unit-tested
/// without any network.
#[derive(Debug, Clone)]
pub struct ErrorResponse {
    /// HTTP status code.
    pub status: u16,
    /// Seconds from the `Retry-After` header, when present and valid.
    pub retry_after_s: Option<u64>,
    /// Response headers (provider-specific hints such as fal's `X-Fal-Needs-Retry`).
    pub headers: HeaderMap,
    /// Start of the response body (a few KiB), lossily decoded.
    pub body: String,
}

impl ErrorResponse {
    /// A response with this status and body, no header.
    pub fn new(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            retry_after_s: None,
            headers: HeaderMap::new(),
            body: body.into(),
        }
    }

    /// Sets the parsed `Retry-After` delay.
    #[must_use]
    pub fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after_s = Some(seconds);
        self
    }

    /// Adds a header (panics on an invalid name or value: meant for tests and literals).
    #[must_use]
    pub fn with_header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_str(value).expect("a valid header value"),
        );
        self
    }
}

/// Like [`ensure_success`], with the provider's own error classification.
pub async fn ensure_success_with(
    response: Response,
    map_error: impl FnOnce(&ErrorResponse) -> ProviderError,
) -> Result<Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after_s = parse_retry_after(response.headers());
    let headers = response.headers().clone();
    let mut response = response;
    let mut body = Vec::new();
    while body.len() < MAX_ERROR_BODY_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            // End of body, or a read failure: the status line is what matters.
            Ok(None) | Err(_) => break,
        }
    }
    Err(map_error(&ErrorResponse {
        status: status.as_u16(),
        retry_after_s,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }))
}

/// Reads a success response as JSON. A body that cannot be read is classified like any
/// transport failure of a `kind` call; one that is not the expected JSON is `Unknown` (the
/// message names the `provider`, never echoes the body).
pub async fn read_json<T: DeserializeOwned>(
    response: Response,
    provider: &str,
    kind: CallKind,
) -> Result<T, ProviderError> {
    let bytes = response
        .bytes()
        .await
        .map_err(|err| classify_transport_error(err, kind))?;
    serde_json::from_slice(&bytes).map_err(|err| {
        ProviderError::new(
            ProviderErrorKind::Unknown,
            format!("unexpected response from {provider}: {err}"),
        )
    })
}

/// An authorization header value `<prefix><key>` (`Bearer `, `Key `, or empty) marked sensitive.
/// The key is trimmed (a pasted newline would make the header invalid) and registered with
/// [`crate::redact::register_secret`] so that any error text echoing it is masked.
pub fn secret_header_value(prefix: &str, key: &SecretString) -> Result<HeaderValue, ProviderError> {
    let token = key.expose_secret().trim();
    if token.is_empty() {
        return Err(ProviderError::new(
            ProviderErrorKind::InvalidKey,
            "the API key is empty",
        ));
    }
    register_secret(token);
    let mut value = HeaderValue::from_str(&format!("{prefix}{token}")).map_err(|_| {
        ProviderError::new(
            ProviderErrorKind::InvalidKey,
            "the API key contains characters that cannot be sent in an HTTP header",
        )
    })?;
    value.set_sensitive(true);
    Ok(value)
}

/// `url` followed by the query `params`, percent-encoded.
pub fn url_with_query(url: &str, params: &[(&str, &str)]) -> Result<String, ProviderError> {
    let mut parsed = reqwest::Url::parse(url).map_err(|err| {
        ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            format!("invalid request URL: {err}"),
        )
    })?;
    if !params.is_empty() {
        let mut pairs = parsed.query_pairs_mut();
        for (name, value) in params {
            pairs.append_pair(name, value);
        }
    }
    Ok(parsed.into())
}

/// A configured base URL without surrounding blanks or trailing slash.
#[must_use]
pub fn trim_base_url(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_owned()
}

/// The base URL that `lookup` gives for the environment variable `name`, if set and not blank.
/// Adapter configurations use it to let tests point a provider at a mock server.
pub fn base_url_override(lookup: impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    let trimmed = trim_base_url(&lookup(name)?);
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Seconds to wait according to the `Retry-After` header, if present and valid.
pub fn parse_retry_after(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    parse_retry_after_value(value, SystemTime::now())
}

/// Parses a `Retry-After` value: whole or fractional seconds (rounded up), or an HTTP date
/// (`Sun, 06 Nov 1994 08:49:37 GMT`, relative to `now`, `0` if already past). `None` when it is
/// neither. The delay is returned as sent: callers cap it.
pub fn parse_retry_after_value(value: &str, now: SystemTime) -> Option<u64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(seconds);
    }
    if let Ok(seconds) = value.parse::<f64>() {
        return (seconds.is_finite() && seconds >= 0.0).then(|| seconds.ceil() as u64);
    }
    let target = http_date_to_unix(value)?;
    let now = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        });
    Some(u64::try_from(target.saturating_sub(now)).unwrap_or(0))
}

/// Seconds since the Unix epoch of an IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`).
fn http_date_to_unix(value: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = value.split_whitespace().collect();
    let [_weekday, day, month, year, time, zone] = parts[..] else {
        return None;
    };
    if zone != "GMT" {
        return None;
    }
    let day: i64 = day.parse().ok().filter(|d| (1..=31).contains(d))?;
    let month = i64::try_from(MONTHS.iter().position(|m| *m == month)? + 1).ok()?;
    let year: i64 = year.parse().ok().filter(|y| (1970..10_000).contains(y))?;
    let mut clock = time.split(':');
    let hour: i64 = clock.next()?.parse().ok().filter(|h| (0..24).contains(h))?;
    let minute: i64 = clock.next()?.parse().ok().filter(|m| (0..60).contains(m))?;
    let second: i64 = clock
        .next()?
        .parse()
        .ok()
        .filter(|s| (0..=60).contains(s))?;
    if clock.next().is_some() {
        return None;
    }
    // Days since 1970-01-01 (proleptic Gregorian calendar, Howard Hinnant's algorithm).
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// `outer: inner: innermost` text of an error and its sources, redacted.
fn error_chain(err: &(dyn std::error::Error + 'static)) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(error) = current {
        let text = error.to_string();
        if !text.is_empty() && parts.last() != Some(&text) {
            parts.push(text);
        }
        current = error.source();
    }
    redact(&parts.join(": "))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::net::TcpListener;
    use std::time::UNIX_EPOCH;

    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::redact::register_secret;

    const SHORT: Duration = Duration::from_millis(150);
    const LONG: Duration = Duration::from_secs(10);

    /// A localhost port nothing listens on.
    fn closed_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    async fn slow_server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(1500)))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(1500)))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn timeout_after_send_is_ambiguous_for_a_paid_call() {
        let server = slow_server().await;
        let http = HttpClient::new().unwrap();
        let err = send_classified(
            http.post(&format!("{}/generate", server.uri()), SHORT),
            CallKind::Paid,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Ambiguous, "{err}");
        assert_eq!(err.http_status, None);
        assert!(!err.kind.auto_retryable());
    }

    #[tokio::test]
    async fn timeout_is_transient_for_a_free_call() {
        let server = slow_server().await;
        let http = HttpClient::new().unwrap();
        let err = send_classified(
            http.get(&format!("{}/status", server.uri()), SHORT),
            CallKind::Free,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Transient, "{err}");
    }

    #[tokio::test]
    async fn refused_connection_is_transient_even_for_a_paid_call() {
        let http = HttpClient::new().unwrap();
        let url = format!("http://127.0.0.1:{}/generate", closed_port());
        for kind in [CallKind::Paid, CallKind::Free] {
            let err = send_classified(http.post(&url, LONG), kind)
                .await
                .unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::Transient, "{kind:?}: {err}");
        }
    }

    #[tokio::test]
    async fn connection_dropped_after_the_request_is_ambiguous_when_paid() {
        // A server that reads the request and then closes the socket without answering.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                drop(stream);
            }
        });
        let http = HttpClient::new().unwrap();
        let url = format!("http://127.0.0.1:{port}/generate");

        let paid = send_classified(http.post(&url, LONG).body("{}"), CallKind::Paid)
            .await
            .unwrap_err();
        assert_eq!(paid.kind, ProviderErrorKind::Ambiguous, "{paid}");

        let free = send_classified(http.post(&url, LONG).body("{}"), CallKind::Free)
            .await
            .unwrap_err();
        assert_eq!(free.kind, ProviderErrorKind::Transient, "{free}");
        server.join().unwrap();
    }

    #[tokio::test]
    async fn too_many_redirects_is_not_a_billing_ambiguity() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/loop", server.uri())),
            )
            .mount(&server)
            .await;
        let http = HttpClient::new().unwrap();
        let err = send_classified(
            http.get(&format!("{}/loop", server.uri()), LONG),
            CallKind::Paid,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Unknown, "{err}");
    }

    #[tokio::test]
    async fn rate_limit_response_carries_the_parsed_retry_after() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/generate"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "7")
                    .set_body_string(r#"{"error":"slow down"}"#),
            )
            .mount(&server)
            .await;
        let http = HttpClient::new().unwrap();
        let response = send_classified(
            http.post(&format!("{}/generate", server.uri()), LONG),
            CallKind::Paid,
        )
        .await
        .unwrap();
        assert_eq!(response.status().as_u16(), 429);
        assert_eq!(parse_retry_after(response.headers()), Some(7));

        let err = ensure_success(response).await.unwrap_err();
        assert_eq!(
            err.kind,
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(7)
            }
        );
        assert_eq!(err.http_status, Some(429));
        assert!(err.message.contains("slow down"), "{}", err.message);
    }

    #[tokio::test]
    async fn ensure_success_passes_2xx_through() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("hello"))
            .mount(&server)
            .await;
        let http = HttpClient::new().unwrap();
        let response = send_classified(http.get(&server.uri(), LONG), CallKind::Free)
            .await
            .unwrap();
        let response = ensure_success(response).await.unwrap();
        assert_eq!(response.text().await.unwrap(), "hello");
    }

    #[tokio::test]
    async fn error_messages_never_contain_keys() {
        // 1. A provider response that echoes the credentials back.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401).set_body_string(
                "bad credentials: Authorization: Bearer sk-or-v1-0123456789abcdef and xi-api-key: abcd1234efgh",
            ))
            .mount(&server)
            .await;
        let http = HttpClient::new().unwrap();
        let response = send_classified(http.get(&server.uri(), LONG), CallKind::Free)
            .await
            .unwrap();
        let err = ensure_success(response).await.unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
        for leaked in ["0123456789abcdef", "abcd1234efgh"] {
            assert!(!err.message.contains(leaked), "{}", err.message);
        }

        // 2. A transport error whose URL carries a key in the query string.
        register_secret("http-test-registered-key-91");
        let url = format!(
            "http://127.0.0.1:{}/v1?key=QUERYSECRET99&other=http-test-registered-key-91",
            closed_port()
        );
        let err = send_classified(http.get(&url, LONG), CallKind::Free)
            .await
            .unwrap_err();
        for leaked in ["QUERYSECRET99", "http-test-registered-key-91"] {
            assert!(!err.message.contains(leaked), "{}", err.message);
            assert!(!err.to_string().contains(leaked));
        }
    }

    #[tokio::test]
    async fn requests_carry_the_toon_creator_user_agent() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header(
                "user-agent",
                concat!("toon-creator/", env!("CARGO_PKG_VERSION")),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let http = HttpClient::new().unwrap();
        let response = send_classified(http.get(&server.uri(), LONG), CallKind::Free)
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 204);
    }

    #[tokio::test]
    async fn api_client_does_not_follow_redirects_to_another_origin() {
        let other = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/end"))
            .respond_with(ResponseTemplate::new(200).set_body_string("moved"))
            .mount(&other)
            .await;
        let origin = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/start"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/end", other.uri())),
            )
            .mount(&origin)
            .await;
        Mock::given(method("GET"))
            .and(path("/same"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/final", origin.uri())),
            )
            .mount(&origin)
            .await;
        Mock::given(method("GET"))
            .and(path("/final"))
            .respond_with(ResponseTemplate::new(200).set_body_string("same-origin"))
            .mount(&origin)
            .await;

        let api = HttpClient::new().unwrap();
        let cross = send_classified(
            api.get(&format!("{}/start", origin.uri()), LONG),
            CallKind::Free,
        )
        .await
        .unwrap();
        assert_eq!(
            cross.status().as_u16(),
            302,
            "cross-origin redirect must not be followed"
        );
        let same = send_classified(
            api.get(&format!("{}/same", origin.uri()), LONG),
            CallKind::Free,
        )
        .await
        .unwrap();
        assert_eq!(same.text().await.unwrap(), "same-origin");

        let downloads = HttpClient::for_downloads().unwrap();
        let followed = send_classified(
            downloads.get(&format!("{}/start", origin.uri()), LONG),
            CallKind::Free,
        )
        .await
        .unwrap();
        assert_eq!(followed.text().await.unwrap(), "moved");
    }

    #[test]
    fn retry_after_seconds_and_fractions() {
        let now = SystemTime::now();
        assert_eq!(parse_retry_after_value("7", now), Some(7));
        assert_eq!(parse_retry_after_value(" 120 ", now), Some(120));
        assert_eq!(parse_retry_after_value("0", now), Some(0));
        assert_eq!(parse_retry_after_value("1.2", now), Some(2));
        assert_eq!(parse_retry_after_value("0.5", now), Some(1));
        assert_eq!(parse_retry_after_value("-3", now), None);
        assert_eq!(parse_retry_after_value("soon", now), None);
        assert_eq!(parse_retry_after_value("", now), None);
        assert_eq!(parse_retry_after_value("NaN", now), None);
        assert_eq!(parse_retry_after_value("inf", now), None);
    }

    #[test]
    fn retry_after_http_date_is_relative_to_now() {
        // Sun, 06 Nov 1994 08:49:37 GMT = 784111777 seconds after the epoch.
        let date = "Sun, 06 Nov 1994 08:49:37 GMT";
        let at = |secs: u64| UNIX_EPOCH + Duration::from_secs(secs);
        assert_eq!(
            parse_retry_after_value(date, at(784_111_777 - 30)),
            Some(30)
        );
        assert_eq!(parse_retry_after_value(date, at(784_111_777)), Some(0));
        assert_eq!(parse_retry_after_value(date, at(784_111_777 + 99)), Some(0));
        assert_eq!(
            parse_retry_after_value("Thu, 01 Jan 1970 00:00:10 GMT", at(0)),
            Some(10)
        );
        assert_eq!(
            parse_retry_after_value("Sun, 31 Foo 1994 08:49:37 GMT", at(0)),
            None
        );
        assert_eq!(
            parse_retry_after_value("Sun, 06 Nov 1994 25:49:37 GMT", at(0)),
            None
        );
    }

    #[tokio::test]
    async fn ensure_success_with_hands_status_headers_and_body_to_the_mapper() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ok"))
            .respond_with(ResponseTemplate::new(200).set_body_string("fine"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/busy"))
            .respond_with(
                ResponseTemplate::new(503)
                    .insert_header("Retry-After", "4")
                    .insert_header("X-Hint", "later")
                    .set_body_string("custom body"),
            )
            .mount(&server)
            .await;
        let http = HttpClient::new().unwrap();

        let ok = send_classified(
            http.get(&format!("{}/ok", server.uri()), LONG),
            CallKind::Free,
        )
        .await
        .unwrap();
        let ok = ensure_success_with(ok, |_| panic!("not an error"))
            .await
            .unwrap();
        assert_eq!(ok.text().await.unwrap(), "fine");

        let busy = send_classified(
            http.get(&format!("{}/busy", server.uri()), LONG),
            CallKind::Free,
        )
        .await
        .unwrap();
        let err = ensure_success_with(busy, |response| {
            assert_eq!(response.status, 503);
            assert_eq!(response.retry_after_s, Some(4));
            assert_eq!(response.headers.get("x-hint").unwrap(), "later");
            assert_eq!(response.body, "custom body");
            ProviderError::new(ProviderErrorKind::ModelUnavailable, "mapped")
        })
        .await
        .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::ModelUnavailable);
    }

    #[test]
    fn error_response_builders_set_retry_after_and_headers() {
        let response = ErrorResponse::new(429, "slow")
            .with_retry_after(5)
            .with_header("x-fal-needs-retry", "1");
        assert_eq!(response.status, 429);
        assert_eq!(response.body, "slow");
        assert_eq!(response.retry_after_s, Some(5));
        assert_eq!(response.headers.get("x-fal-needs-retry").unwrap(), "1");
        assert!(ErrorResponse::new(500, "").headers.is_empty());
    }

    #[test]
    fn secret_header_value_is_sensitive_trimmed_and_registered() {
        let key = SecretString::from("  header-test-key-5566778899\n");
        let value = secret_header_value("Bearer ", &key).unwrap();
        assert_eq!(value.to_str().unwrap(), "Bearer header-test-key-5566778899");
        assert!(value.is_sensitive());
        assert!(!format!("{value:?}").contains("5566778899"));
        // Registered: an error echoing the key is masked, whatever its shape.
        let err = ProviderError::new(
            ProviderErrorKind::InvalidKey,
            "bad header-test-key-5566778899",
        );
        assert!(!err.message.contains("5566778899"), "{}", err.message);

        let bare = secret_header_value("", &key).unwrap();
        assert_eq!(bare.to_str().unwrap(), "header-test-key-5566778899");
    }

    #[test]
    fn a_key_that_cannot_be_a_header_is_an_invalid_key_without_echoing_it() {
        let key = SecretString::from("bad\u{1}key-with-control-77889900");
        let err = secret_header_value("Key ", &key).unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
        assert!(!err.message.contains("77889900"), "{}", err.message);
        let empty = secret_header_value("Key ", &SecretString::from("  ")).unwrap_err();
        assert_eq!(empty.kind, ProviderErrorKind::InvalidKey);
    }

    #[test]
    fn url_with_query_encodes_values_and_keeps_existing_parts() {
        let url = url_with_query(
            "https://api.example.test/v1/models/pricing",
            &[("endpoint_id", "fal-ai/nano banana/edit"), ("q", "a&b=c")],
        )
        .unwrap();
        assert_eq!(
            url,
            "https://api.example.test/v1/models/pricing?endpoint_id=fal-ai%2Fnano+banana%2Fedit&q=a%26b%3Dc"
        );
        assert_eq!(
            url_with_query("http://127.0.0.1:1/x", &[]).unwrap(),
            "http://127.0.0.1:1/x"
        );
        let err = url_with_query("not a url", &[("a", "b")]).unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    }

    #[tokio::test]
    async fn read_json_parses_or_reports_an_unknown_error_without_the_body() {
        #[derive(Debug, serde::Deserialize)]
        struct Probe {
            value: u32,
        }
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/good"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"value": 7}"#))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/bad"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string("<html>sk-or-v1-leakleakleak</html>"),
            )
            .mount(&server)
            .await;
        let http = HttpClient::new().unwrap();

        let good = send_classified(
            http.get(&format!("{}/good", server.uri()), LONG),
            CallKind::Free,
        )
        .await
        .unwrap();
        assert_eq!(
            read_json::<Probe>(good, "Test", CallKind::Free)
                .await
                .unwrap()
                .value,
            7
        );

        let bad = send_classified(
            http.get(&format!("{}/bad", server.uri()), LONG),
            CallKind::Free,
        )
        .await
        .unwrap();
        let err = read_json::<Probe>(bad, "Test", CallKind::Free)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Unknown);
        assert!(err.message.contains("Test"), "{}", err.message);
        assert!(!err.message.contains("leakleak"), "{}", err.message);
    }

    #[test]
    fn retry_after_header_map_lookup() {
        let mut headers = HeaderMap::new();
        assert_eq!(parse_retry_after(&headers), None);
        headers.insert(reqwest::header::RETRY_AFTER, "42".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(42));
    }
}
