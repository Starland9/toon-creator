//! The local media server (research.md R8, contracts/tauri-commands.md « Fichiers locaux »).
//!
//! `<video src="asset://…">` does not play on WebKitGTK, so the images, sounds and videos of the
//! workspace are served over `http://127.0.0.1:<port>/<token>/<path relative to the workspace>`.
//!
//! * bound to the loopback interface, on a port chosen by the system (`127.0.0.1:0`);
//! * the first path segment is a random 128-bit token, new on every start: anything else is a 404;
//! * read-only: `GET` and `HEAD` (and the CORS preflight `OPTIONS`), everything else is a 405;
//! * limited to the workspace: `..` is refused, and so is any path whose real location (symbolic
//!   links followed) is outside the workspace (403);
//! * `Range` requests are answered with `206 Partial Content` (tower-http's `ServeDir`);
//! * `Cache-Control: no-store`, because a render overwrites its output under the same name;
//! * CORS only for the origins of the Tauri webview, so that the UI can `fetch` a file (waveforms).
//!
//! The check of the real location runs just before the file is opened, not atomically with it. A
//! process able to swap a symbolic link inside the workspace at that precise moment could win the
//! race, but such a process can already read everything the user can.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::services::ServeDir;

/// Origins of the webview that may `fetch` files (Linux/macOS, Windows, `tauri dev`).
const WEBVIEW_ORIGINS: [&str; 3] = [
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];
/// The Vite dev server, only allowed in debug builds.
const DEV_ORIGIN: &str = "http://localhost:1420";

/// A running media server. Dropping the handle (or calling [`shutdown`](Self::shutdown)) stops it.
#[derive(Debug)]
pub struct MediaServerHandle {
    /// `http://127.0.0.1:<port>/<token>/`: append a path relative to the workspace.
    pub base_url: String,
    addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
}

impl MediaServerHandle {
    /// The address the server listens on.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stops accepting connections; requests already being answered are finished.
    pub fn shutdown(mut self) {
        if let Some(signal) = self.shutdown.take() {
            // The server may already be gone: nothing to stop then.
            let _ = signal.send(());
        }
    }
}

/// Starts serving `workspace_root` and returns once the port is bound. Must be called from inside
/// a tokio runtime: the server runs as a task of that runtime.
///
/// # Errors
///
/// The workspace folder cannot be resolved, or the port cannot be bound.
pub async fn start(workspace_root: &Path) -> io::Result<MediaServerHandle> {
    let root = tokio::fs::canonicalize(workspace_root).await?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let addr = listener.local_addr()?;

    let app = router(root, &token);
    let (shutdown, stop) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let served = axum::serve(listener, app)
            // Also fires when the handle is dropped (the sender is gone).
            .with_graceful_shutdown(async move {
                let _ = stop.await;
            })
            .await;
        if let Err(error) = served {
            tracing::warn!(%error, "the media server stopped");
        }
    });

    tracing::debug!(%addr, "media server started");
    Ok(MediaServerHandle {
        base_url: format!("http://{addr}/{token}/"),
        addr,
        shutdown: Some(shutdown),
    })
}

/// `/<token>/**` serves the workspace; everything else is the router's 404.
fn router(root: PathBuf, token: &str) -> Router {
    let confinement = Arc::new(Confinement { root: root.clone() });
    let files = Router::new()
        .fallback_service(ServeDir::new(root).append_index_html_on_directories(false))
        .layer(middleware::from_fn_with_state(confinement, confine));
    Router::new()
        .nest(&format!("/{token}"), files)
        .layer(middleware::map_response(no_store))
        .layer(cors())
}

/// Every response, errors included: a render overwrites its output under the same name.
async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn cors() -> CorsLayer {
    let mut origins: Vec<HeaderValue> = WEBVIEW_ORIGINS
        .into_iter()
        .map(HeaderValue::from_static)
        .collect();
    if cfg!(debug_assertions) {
        origins.push(HeaderValue::from_static(DEV_ORIGIN));
    }
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([Method::GET, Method::HEAD, Method::OPTIONS])
        .allow_headers([
            header::RANGE,
            header::IF_RANGE,
            header::IF_MATCH,
            header::IF_NONE_MATCH,
            header::IF_MODIFIED_SINCE,
        ])
        .expose_headers([
            header::ACCEPT_RANGES,
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::CONTENT_TYPE,
        ])
        .max_age(Duration::from_secs(600))
}

/// Keeps the requests inside the workspace.
struct Confinement {
    /// The workspace folder, canonical (symbolic links resolved).
    root: PathBuf,
}

impl Confinement {
    /// `Ok` when `uri_path` (relative to the workspace, still percent-encoded as it was received)
    /// may be handed to the file server.
    async fn check(&self, uri_path: &str) -> Result<(), StatusCode> {
        let decoded = percent_decode(uri_path).ok_or(StatusCode::BAD_REQUEST)?;
        if decoded.contains('\0') {
            return Err(StatusCode::BAD_REQUEST);
        }
        if has_forbidden_component(&decoded) {
            return Err(StatusCode::FORBIDDEN);
        }

        let relative = decoded.trim_start_matches('/');
        if relative.is_empty() {
            return Ok(());
        }
        match tokio::fs::canonicalize(self.root.join(relative)).await {
            Ok(real) if real.starts_with(&self.root) => Ok(()),
            Ok(real) => {
                tracing::warn!(requested = %relative, real = %real.display(), "media request outside the workspace refused");
                Err(StatusCode::FORBIDDEN)
            }
            // Nothing there (or not reachable): the file server answers 404.
            Err(_) => Ok(()),
        }
    }
}

/// Read-only, workspace-only, then the file server.
async fn confine(
    State(confinement): State<Arc<Confinement>>,
    request: Request,
    next: Next,
) -> Response {
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD, OPTIONS")],
        )
            .into_response();
    }
    match confinement.check(request.uri().path()).await {
        Ok(()) => next.run(request).await,
        Err(status) => status.into_response(),
    }
}

/// Decodes `%XX` escapes. `None` when an escape is malformed or the result is not UTF-8.
fn percent_decode(raw: &str) -> Option<String> {
    fn hex(byte: u8) -> Option<u8> {
        char::from(byte)
            .to_digit(16)
            .and_then(|digit| u8::try_from(digit).ok())
    }

    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            decoded.push(high << 4 | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// `true` when a decoded request path could leave the workspace by itself: a `..`, a drive prefix,
/// or a backslash (a separator on Windows).
fn has_forbidden_component(decoded: &str) -> bool {
    decoded.contains('\\')
        || Path::new(decoded)
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tc_testkit::media::{ffmpeg_available, make_video};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    /// A workspace with a video, a note, and a folder next to it that must stay unreachable.
    struct Fixture {
        _dir: tempfile::TempDir,
        workspace: PathBuf,
        outside: PathBuf,
        video: Vec<u8>,
        server: MediaServerHandle,
        http: reqwest::Client,
    }

    impl Fixture {
        async fn new() -> Self {
            let dir = tempfile::tempdir().expect("temp dir");
            let workspace = dir.path().join("workspace");
            let outside = dir.path().join("outside");
            let shots = workspace.join("series/cat-0193abcd/episodes/ep1-0193abcd/shots");
            fs::create_dir_all(&shots).expect("workspace folders");
            fs::create_dir_all(&outside).expect("outside folder");
            fs::write(workspace.join("series/note ré.txt"), "hello").expect("note");
            fs::write(outside.join("secret.txt"), "TOP-SECRET").expect("secret");

            if ffmpeg_available() {
                make_video(&shots, "clip", 1.0, 320, 240, true);
            } else {
                // The server does not look inside the file: 4 KiB of anything do as a video.
                fs::write(shots.join("clip.mp4"), vec![7_u8; 4096]).expect("fake video");
            }
            let video = fs::read(shots.join("clip.mp4")).expect("read video");
            assert!(video.len() > 100, "the video must be longer than the range");

            let server = start(&workspace).await.expect("start the media server");
            let http = reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("http client");
            Self {
                _dir: dir,
                workspace,
                outside,
                video,
                server,
                http,
            }
        }

        fn url(&self, relative: &str) -> String {
            format!("{}{relative}", self.server.base_url)
        }

        fn video_url(&self) -> String {
            self.url("series/cat-0193abcd/episodes/ep1-0193abcd/shots/clip.mp4")
        }

        fn token(&self) -> &str {
            self.server
                .base_url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .expect("token segment")
        }

        /// Sends `target` as it is, without the URL normalisation of an HTTP client (which
        /// resolves `..` before sending). Returns the status code and the whole response.
        async fn raw_get(&self, target: &str) -> (u16, String) {
            let mut stream = TcpStream::connect(self.server.addr())
                .await
                .expect("connect");
            let request =
                format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
            stream.write_all(request.as_bytes()).await.expect("send");
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await.expect("receive");
            let response = String::from_utf8_lossy(&response).into_owned();
            let status = response
                .split_whitespace()
                .nth(1)
                .and_then(|code| code.parse().ok())
                .unwrap_or_else(|| panic!("no status line in {response:?}"));
            (status, response)
        }
    }

    #[tokio::test]
    async fn base_url_is_loopback_with_a_32_hex_token() {
        let fixture = Fixture::new().await;

        let rest = fixture
            .server
            .base_url
            .strip_prefix("http://127.0.0.1:")
            .expect("loopback url");
        let (port, token) = rest.split_once('/').expect("port then token");
        assert_eq!(
            port.parse::<u16>().expect("port"),
            fixture.server.addr().port()
        );
        assert_ne!(fixture.server.addr().port(), 0);
        let token = token.strip_suffix('/').expect("trailing slash");
        assert_eq!(token.len(), 32, "{token}");
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()), "{token}");
    }

    #[tokio::test]
    async fn two_servers_get_different_tokens() {
        let dir = tempfile::tempdir().expect("temp dir");
        let first = start(dir.path()).await.expect("first");
        let second = start(dir.path()).await.expect("second");

        assert_ne!(first.base_url, second.base_url);
    }

    #[tokio::test]
    async fn serves_a_whole_file_with_its_type() {
        let fixture = Fixture::new().await;

        let response = fixture.http.get(fixture.video_url()).send().await.unwrap();

        assert_eq!(response.status(), 200);
        let headers = response.headers().clone();
        assert_eq!(headers["content-type"], "video/mp4");
        assert_eq!(headers["accept-ranges"], "bytes");
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(response.bytes().await.unwrap().as_ref(), fixture.video);
    }

    #[tokio::test]
    async fn range_request_gets_partial_content() {
        let fixture = Fixture::new().await;

        let response = fixture
            .http
            .get(fixture.video_url())
            .header("Range", "bytes=0-99")
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), 206);
        assert_eq!(
            response.headers()["content-range"],
            format!("bytes 0-99/{}", fixture.video.len()).as_str()
        );
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            &fixture.video[..100]
        );
    }

    #[tokio::test]
    async fn open_ended_range_returns_the_rest() {
        let fixture = Fixture::new().await;

        let response = fixture
            .http
            .get(fixture.video_url())
            .header("Range", "bytes=100-")
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), 206);
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            &fixture.video[100..]
        );
    }

    #[tokio::test]
    async fn head_returns_the_headers_only() {
        let fixture = Fixture::new().await;

        let response = fixture.http.head(fixture.video_url()).send().await.unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(
            response.headers()["content-length"],
            fixture.video.len().to_string().as_str()
        );
        assert!(response.bytes().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn file_names_are_percent_decoded() {
        let fixture = Fixture::new().await;

        let response = fixture
            .http
            .get(fixture.url("series/note%20r%C3%A9.txt"))
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.unwrap(), "hello");
    }

    #[tokio::test]
    async fn a_missing_file_is_a_404() {
        let fixture = Fixture::new().await;

        let response = fixture
            .http
            .get(fixture.url("nope.mp4"))
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), 404);
    }

    #[tokio::test]
    async fn folders_are_not_listed() {
        let fixture = Fixture::new().await;

        for path in ["", "series", "series/"] {
            let response = fixture.http.get(fixture.url(path)).send().await.unwrap();
            assert_eq!(response.status(), 404, "{path:?}");
        }
    }

    #[tokio::test]
    async fn no_token_or_a_wrong_token_is_a_404() {
        let fixture = Fixture::new().await;
        let origin = format!("http://{}", fixture.server.addr());
        let relative = "series/cat-0193abcd/episodes/ep1-0193abcd/shots/clip.mp4";
        let wrong_token = "0".repeat(32);
        assert_ne!(fixture.token(), wrong_token);

        for url in [
            format!("{origin}/{relative}"),
            format!("{origin}/{wrong_token}/{relative}"),
            format!("{origin}/{}x/{relative}", fixture.token()),
            format!("{origin}/"),
        ] {
            let response = fixture.http.get(&url).send().await.unwrap();
            assert_eq!(response.status(), 404, "{url}");
            assert_eq!(response.headers()["cache-control"], "no-store", "{url}");
        }
    }

    #[tokio::test]
    async fn parent_directory_traversal_is_refused() {
        let fixture = Fixture::new().await;
        let token = fixture.token().to_owned();
        assert!(fixture.outside.join("secret.txt").is_file());

        for path in [
            "../outside/secret.txt",
            "series/../../outside/secret.txt",
            "%2e%2e/outside/secret.txt",
            "%2E%2E%2Foutside%2Fsecret.txt",
            "..%2foutside%2fsecret.txt",
            "series/%2e%2e/%2e%2e/outside/secret.txt",
            "..%5coutside%5csecret.txt",
        ] {
            let (status, response) = fixture.raw_get(&format!("/{token}/{path}")).await;
            assert!(
                status == 403 || status == 404,
                "{path}: unexpected status {status}"
            );
            assert!(!response.contains("TOP-SECRET"), "{path} leaked the file");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symbolic_links_leaving_the_workspace_are_refused() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new().await;
        symlink(&fixture.outside, fixture.workspace.join("series/escape")).expect("dir link");
        symlink(
            fixture.outside.join("secret.txt"),
            fixture.workspace.join("series/secret-link.txt"),
        )
        .expect("file link");

        for path in ["series/escape/secret.txt", "series/secret-link.txt"] {
            let response = fixture.http.get(fixture.url(path)).send().await.unwrap();
            assert_eq!(response.status(), 403, "{path}");
            assert!(
                !response.text().await.unwrap().contains("TOP-SECRET"),
                "{path}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symbolic_links_inside_the_workspace_still_work() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new().await;
        symlink(
            fixture.workspace.join("series/note ré.txt"),
            fixture.workspace.join("series/alias.txt"),
        )
        .expect("link");

        let response = fixture
            .http
            .get(fixture.url("series/alias.txt"))
            .send()
            .await
            .unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.unwrap(), "hello");
    }

    #[tokio::test]
    async fn only_get_and_head_are_allowed() {
        let fixture = Fixture::new().await;

        for method in [
            reqwest::Method::POST,
            reqwest::Method::PUT,
            reqwest::Method::DELETE,
            reqwest::Method::PATCH,
        ] {
            let response = fixture
                .http
                .request(method.clone(), fixture.video_url())
                .body("x")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 405, "{method}");
        }
        // And the file is still there, unchanged.
        let response = fixture.http.get(fixture.video_url()).send().await.unwrap();
        assert_eq!(response.bytes().await.unwrap().as_ref(), fixture.video);
    }

    #[tokio::test]
    async fn cors_is_granted_to_the_webview_origin_only() {
        let fixture = Fixture::new().await;

        let allowed = fixture
            .http
            .get(fixture.video_url())
            .header("Origin", "tauri://localhost")
            .send()
            .await
            .unwrap();
        assert_eq!(allowed.status(), 200);
        assert_eq!(
            allowed.headers()["access-control-allow-origin"],
            "tauri://localhost"
        );
        let exposed = allowed.headers()["access-control-expose-headers"]
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        assert!(exposed.contains("content-range"), "{exposed}");

        let foreign = fixture
            .http
            .get(fixture.video_url())
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert!(
            foreign
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
    }

    #[tokio::test]
    async fn preflight_for_a_range_fetch_is_accepted() {
        let fixture = Fixture::new().await;

        let response = fixture
            .http
            .request(reqwest::Method::OPTIONS, fixture.video_url())
            .header("Origin", "tauri://localhost")
            .header("Access-Control-Request-Method", "GET")
            .header("Access-Control-Request-Headers", "range")
            .send()
            .await
            .unwrap();

        assert!(response.status().is_success(), "{}", response.status());
        let allowed = response.headers()["access-control-allow-headers"]
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        assert!(allowed.contains("range"), "{allowed}");
    }

    #[tokio::test]
    async fn shutdown_stops_the_server() {
        let Fixture { server, .. } = Fixture::new().await;
        let addr = server.addr();

        server.shutdown();

        let mut refused = false;
        for _ in 0..50 {
            if TcpStream::connect(addr).await.is_err() {
                refused = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(refused, "the server still accepts connections");
    }

    #[test]
    fn percent_decoding_is_strict() {
        assert_eq!(percent_decode("a%20b").as_deref(), Some("a b"));
        assert_eq!(percent_decode("r%C3%A9").as_deref(), Some("ré"));
        assert_eq!(
            percent_decode("plain/path.mp4").as_deref(),
            Some("plain/path.mp4")
        );
        assert_eq!(percent_decode("%2e%2E").as_deref(), Some(".."));
        assert_eq!(percent_decode("%zz"), None);
        assert_eq!(percent_decode("%2"), None);
        assert_eq!(percent_decode("%ff"), None, "not UTF-8");
    }

    #[test]
    fn confinement_refuses_parent_and_root_components() {
        assert!(has_forbidden_component("/../x"));
        assert!(has_forbidden_component("/a/../x"));
        assert!(has_forbidden_component("/a\\b"));
        assert!(!has_forbidden_component("/a/./b.mp4"));
        assert!(!has_forbidden_component("/a/b..c/d.mp4"));
        assert!(!has_forbidden_component("/"));
    }
}
