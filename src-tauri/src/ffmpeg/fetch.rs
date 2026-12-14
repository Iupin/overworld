//! Plain anonymous GETs for the FFmpeg download: no cookies, no credentials, no referer, a
//! generic user agent. HTTPS only, and every redirect must stay on GitHub's hosts (see
//! [`super::source::url_allowed`]). Connect and read timeouts, a stall timeout per chunk, a
//! size cap, cancel at any moment, and resume of an interrupted download with a `Range`
//! request (a server that ignores it starts the file over).

use std::path::Path;
use std::time::Duration;

use reqwest::{redirect, Client, StatusCode, Url};
use tokio::io::AsyncWriteExt;

use super::source::{url_allowed, USER_AGENT};

/// Limits of one download.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub connect: Duration,
    /// No byte for this long while a chunk is awaited: the download has stalled.
    pub stall: Duration,
    /// The most bytes accepted.
    pub max_bytes: u64,
}

pub const LIMITS: Limits = Limits {
    connect: Duration::from_secs(20),
    stall: Duration::from_secs(45),
    max_bytes: 400 * 1024 * 1024,
};

/// The largest checksum file accepted.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum FetchError {
    /// 404 or 410: the asset is gone (the fallback applies).
    Gone(u16),
    /// Another HTTP error status.
    Status(u16),
    /// The address or a redirect goes to a host or scheme that is not allowed.
    Disallowed(String),
    /// No connection, a reset, a timeout while connecting.
    Network(String),
    /// Nothing arrived for [`Limits::stall`].
    Stalled,
    /// More than [`Limits::max_bytes`].
    TooLarge,
    Cancelled,
    /// Writing the file failed.
    Io(String),
}

impl FetchError {
    /// Whether keeping the partial file for a Retry makes sense.
    pub fn resumable(&self) -> bool {
        matches!(self, FetchError::Network(_) | FetchError::Stalled)
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Gone(code) => write!(f, "the file is no longer on GitHub (HTTP {code})"),
            FetchError::Status(code) => write!(f, "GitHub answered with HTTP {code}"),
            FetchError::Disallowed(what) => write!(f, "the download was sent to an address that is not allowed ({what})"),
            FetchError::Network(e) => write!(f, "could not reach GitHub ({e})"),
            FetchError::Stalled => write!(f, "the download stalled (nothing arrived for a while)"),
            FetchError::TooLarge => write!(f, "the download is larger than expected"),
            FetchError::Cancelled => write!(f, "cancelled"),
            FetchError::Io(e) => write!(f, "the file could not be written ({e})"),
        }
    }
}

/// A cancel switch shared by the download task and the Cancel button.
#[derive(Clone)]
pub struct Cancel {
    tx: std::sync::Arc<tokio::sync::watch::Sender<bool>>,
}

impl Default for Cancel {
    fn default() -> Self {
        Cancel { tx: std::sync::Arc::new(tokio::sync::watch::channel(false).0) }
    }
}

impl Cancel {
    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }
    /// Resolves once cancelled.
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        let _ = rx.wait_for(|c| *c).await;
    }
}

/// One run's HTTP client with its address policy and limits.
pub struct Fetcher {
    client: Client,
    allow_loopback: bool,
    limits: Limits,
}

impl Fetcher {
    pub fn new(allow_loopback: bool, limits: Limits) -> Result<Self, FetchError> {
        Ok(Fetcher { client: client(allow_loopback, limits)?, allow_loopback, limits })
    }

    /// A small text file (the checksum list), at most 1 MB.
    pub async fn text(&self, url: &str, cancel: &Cancel) -> Result<String, FetchError> {
        fetch_text(&self.client, url, self.allow_loopback, cancel).await
    }

    /// See [`fetch_to_file`].
    pub async fn to_file(
        &self,
        url: &str,
        part: &Path,
        resume: bool,
        cancel: &Cancel,
        progress: impl FnMut(u64, Option<u64>) + Send,
    ) -> Result<u64, FetchError> {
        fetch_to_file(&self.client, Target { url, part, resume }, self.allow_loopback, self.limits, cancel, progress).await
    }
}

/// What to download where.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub url: &'a str,
    pub part: &'a Path,
    /// Continue a non-empty `part` with a `Range` request.
    pub resume: bool,
}

/// The client for one run: the redirect policy, timeouts, generic user agent.
fn client(allow_loopback: bool, limits: Limits) -> Result<Client, FetchError> {
    let policy = redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            attempt.error("too many redirects")
        } else if url_allowed(attempt.url(), allow_loopback) {
            attempt.follow()
        } else {
            let host = attempt.url().host_str().unwrap_or("?").to_string();
            attempt.error(format!("redirect to {host}"))
        }
    });
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(limits.connect)
        .read_timeout(limits.stall)
        .redirect(policy)
        .referer(false)
        .https_only(!allow_loopback)
        .build()
        .map_err(|e| FetchError::Network(e.to_string()))
}

fn request_error(e: reqwest::Error) -> FetchError {
    if e.is_redirect() {
        let mut source: Option<&dyn std::error::Error> = std::error::Error::source(&e);
        let mut detail = e.to_string();
        while let Some(s) = source {
            detail = s.to_string();
            source = s.source();
        }
        FetchError::Disallowed(detail)
    } else if e.is_timeout() {
        FetchError::Stalled
    } else {
        FetchError::Network(e.to_string())
    }
}

fn parse_allowed(url: &str, allow_loopback: bool) -> Result<Url, FetchError> {
    let parsed = Url::parse(url).map_err(|e| FetchError::Disallowed(format!("{url}: {e}")))?;
    if !url_allowed(&parsed, allow_loopback) {
        return Err(FetchError::Disallowed(parsed.host_str().unwrap_or(url).to_string()));
    }
    Ok(parsed)
}

async fn fetch_text(client: &Client, url: &str, allow_loopback: bool, cancel: &Cancel) -> Result<String, FetchError> {
    let url = parse_allowed(url, allow_loopback)?;
    let get = async {
        let mut resp = client.get(url).send().await.map_err(request_error)?;
        check_status(resp.status())?;
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(request_error)? {
            body.extend_from_slice(&chunk);
            if body.len() as u64 > MAX_TEXT_BYTES {
                return Err(FetchError::TooLarge);
            }
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    };
    tokio::select! {
        r = get => r,
        _ = cancel.cancelled() => Err(FetchError::Cancelled),
    }
}

fn check_status(status: StatusCode) -> Result<(), FetchError> {
    match status.as_u16() {
        404 | 410 => Err(FetchError::Gone(status.as_u16())),
        _ if status.is_success() => Ok(()),
        code => Err(FetchError::Status(code)),
    }
}

/// Downloads `target.url` to `target.part`. With `resume` and a non-empty `part`, asks for the rest only
/// and appends; otherwise (or if the server sends the whole file) starts `part` over.
/// `progress(downloaded, total)` is called as bytes arrive. Returns the file's size. On an
/// error `part` is left as it is (the caller deletes it unless it resumes).
async fn fetch_to_file(
    client: &Client,
    target: Target<'_>,
    allow_loopback: bool,
    limits: Limits,
    cancel: &Cancel,
    mut progress: impl FnMut(u64, Option<u64>) + Send,
) -> Result<u64, FetchError> {
    let Target { url, part, resume } = target;
    let url = parse_allowed(url, allow_loopback)?;
    let have = if resume { tokio::fs::metadata(part).await.map(|m| m.len()).unwrap_or(0) } else { 0 };
    let run = async {
        let mut req = client.get(url);
        if have > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let mut resp = req.send().await.map_err(request_error)?;
        let status = resp.status();
        check_status(status)?;
        let appending = have > 0 && status == StatusCode::PARTIAL_CONTENT && range_starts_at(&resp, have);
        let mut done = if appending { have } else { 0 };
        let total = resp.content_length().map(|n| n + done);
        if total.is_some_and(|t| t > limits.max_bytes) {
            return Err(FetchError::TooLarge);
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(appending)
            .truncate(!appending)
            .open(part)
            .await
            .map_err(|e| FetchError::Io(e.to_string()))?;
        progress(done, total);
        loop {
            let chunk = match tokio::time::timeout(limits.stall, resp.chunk()).await {
                Err(_) => return Err(FetchError::Stalled),
                Ok(r) => r.map_err(request_error)?,
            };
            let Some(chunk) = chunk else { break };
            done += chunk.len() as u64;
            if done > limits.max_bytes {
                return Err(FetchError::TooLarge);
            }
            file.write_all(&chunk).await.map_err(|e| FetchError::Io(e.to_string()))?;
            progress(done, total);
        }
        file.flush().await.map_err(|e| FetchError::Io(e.to_string()))?;
        file.sync_all().await.map_err(|e| FetchError::Io(e.to_string()))?;
        if total.is_some_and(|t| t != done) {
            return Err(FetchError::Network(format!("the connection closed after {done} bytes")));
        }
        Ok(done)
    };
    tokio::select! {
        r = run => r,
        _ = cancel.cancelled() => Err(FetchError::Cancelled),
    }
}

/// Whether a 206's `Content-Range` starts at `offset`.
fn range_starts_at(resp: &reqwest::Response, offset: u64) -> bool {
    resp.headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes "))
        .and_then(|v| v.split('-').next())
        .and_then(|start| start.trim().parse::<u64>().ok())
        == Some(offset)
}

/// A scripted local HTTP server for tests (also used by the module's install tests).
#[cfg(test)]
pub mod test_server {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// What the server does for one request.
    #[derive(Clone)]
    pub enum Reply {
        /// Status, extra headers, body.
        Full(u16, Vec<(String, String)>, Vec<u8>),
        /// Sends the headers (with the full length) and `n` bytes of the body, then hangs.
        StallAfter(Vec<u8>, usize),
        /// Serves `Range` requests of this body with 206, else 200.
        Ranged(Vec<u8>),
    }

    pub struct Server {
        pub base: String,
        /// Request lines and `Range` headers seen.
        pub seen: Arc<Mutex<Vec<String>>>,
    }

    /// Starts a server; `route(path)` gives the reply. It runs until the test ends.
    pub fn start(route: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let route = Arc::new(route);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let route = route.clone();
                let log = log.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut first = String::new();
                    let _ = reader.read_line(&mut first);
                    let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let mut range = None;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        let lower = line.to_ascii_lowercase();
                        if let Some(v) = lower.strip_prefix("range: bytes=") {
                            range = v.trim().trim_end_matches('-').parse::<usize>().ok();
                        }
                        if lower.starts_with("user-agent") || lower.starts_with("range") || lower.starts_with("cookie") || lower.starts_with("authorization") || lower.starts_with("referer") {
                            log.lock().unwrap().push(line.trim().to_string());
                        }
                    }
                    log.lock().unwrap().push(format!("GET {path}"));
                    let write_head = |s: &mut std::net::TcpStream, code: u16, headers: &[(String, String)], len: usize| {
                        let mut head = format!("HTTP/1.1 {code} X\r\nContent-Length: {len}\r\nConnection: close\r\n");
                        for (k, v) in headers {
                            head.push_str(&format!("{k}: {v}\r\n"));
                        }
                        head.push_str("\r\n");
                        let _ = s.write_all(head.as_bytes());
                    };
                    match route(&path) {
                        Reply::Full(code, headers, body) => {
                            write_head(&mut stream, code, &headers, body.len());
                            let _ = stream.write_all(&body);
                        }
                        Reply::StallAfter(body, n) => {
                            write_head(&mut stream, 200, &[], body.len());
                            let _ = stream.write_all(&body[..n]);
                            let _ = stream.flush();
                            std::thread::sleep(Duration::from_secs(30));
                        }
                        Reply::Ranged(body) => match range {
                            Some(from) if from < body.len() => {
                                let headers = vec![(
                                    "Content-Range".to_string(),
                                    format!("bytes {from}-{}/{}", body.len() - 1, body.len()),
                                )];
                                write_head(&mut stream, 206, &headers, body.len() - from);
                                let _ = stream.write_all(&body[from..]);
                            }
                            _ => {
                                write_head(&mut stream, 200, &[], body.len());
                                let _ = stream.write_all(&body);
                            }
                        },
                    }
                });
            }
        });
        Server { base, seen }
    }
}

#[cfg(test)]
mod tests {
    use super::test_server::{start, Reply};
    use super::*;

    fn limits() -> Limits {
        Limits { connect: Duration::from_secs(5), stall: Duration::from_millis(500), max_bytes: 1 << 20 }
    }

    async fn get(url: &str, part: &Path, resume: bool, limits: Limits) -> Result<u64, FetchError> {
        let f = Fetcher::new(true, limits).unwrap();
        f.to_file(url, part, resume, &Cancel::default(), |_, _| {}).await
    }

    #[tokio::test]
    async fn downloads_with_progress_and_a_generic_user_agent_only() {
        let body = vec![7u8; 100_000];
        let b = body.clone();
        let server = start(move |_| Reply::Full(200, vec![], b.clone()));
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("x.part");
        let f = Fetcher::new(true, limits()).unwrap();
        let mut last = (0, None);
        let n = f.to_file(&format!("{}/a.zip", server.base), &part, false, &Cancel::default(), |d, t| last = (d, t))
            .await
            .unwrap();
        assert_eq!(n, 100_000);
        assert_eq!(last, (100_000, Some(100_000)));
        assert_eq!(std::fs::read(&part).unwrap(), body);
        let seen = server.seen.lock().unwrap().clone();
        assert!(seen.contains(&format!("User-Agent: {USER_AGENT}")) || seen.contains(&format!("user-agent: {USER_AGENT}")), "{seen:?}");
        assert!(!seen.iter().any(|l| {
            let l = l.to_ascii_lowercase();
            l.starts_with("cookie") || l.starts_with("authorization") || l.starts_with("referer")
        }), "{seen:?}");
    }

    #[tokio::test]
    async fn a_missing_asset_is_gone_and_other_errors_are_statuses() {
        let server = start(|path| match path {
            "/gone" => Reply::Full(404, vec![], b"nope".to_vec()),
            "/removed" => Reply::Full(410, vec![], vec![]),
            _ => Reply::Full(503, vec![], vec![]),
        });
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("x.part");
        assert_eq!(get(&format!("{}/gone", server.base), &part, false, limits()).await, Err(FetchError::Gone(404)));
        assert_eq!(get(&format!("{}/removed", server.base), &part, false, limits()).await, Err(FetchError::Gone(410)));
        assert_eq!(get(&format!("{}/busy", server.base), &part, false, limits()).await, Err(FetchError::Status(503)));
    }

    #[tokio::test]
    async fn redirects_only_to_allowed_hosts() {
        let server = start(|path| match path {
            "/evil" => Reply::Full(302, vec![("Location".into(), "https://evil.example/ffmpeg.zip".into())], vec![]),
            "/http" => Reply::Full(302, vec![("Location".into(), "http://github.com/x.zip".into())], vec![]),
            "/local" => Reply::Full(302, vec![("Location".into(), "/final".into())], vec![]),
            _ => Reply::Full(200, vec![], b"ok".to_vec()),
        });
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("x.part");
        for path in ["/evil", "/http"] {
            let r = get(&format!("{}{path}", server.base), &part, false, limits()).await;
            assert!(matches!(r, Err(FetchError::Disallowed(_))), "{path}: {r:?}");
        }
        assert_eq!(get(&format!("{}/local", server.base), &part, false, limits()).await, Ok(2));
        // Without the debug override, the loopback address itself is refused.
        let f = Fetcher::new(false, limits()).unwrap();
        let r = f.to_file(&format!("{}/final", server.base), &part, false, &Cancel::default(), |_, _| {}).await;
        assert!(matches!(r, Err(FetchError::Disallowed(_))), "{r:?}");
    }

    #[tokio::test]
    async fn a_stall_is_reported_and_a_retry_resumes_with_a_range_request() {
        let body: Vec<u8> = (0..50_000u32).map(|i| i as u8).collect();
        let (b1, b2) = (body.clone(), body.clone());
        let server = start(move |path| match path {
            "/stall" => Reply::StallAfter(b1.clone(), 20_000),
            _ => Reply::Ranged(b2.clone()),
        });
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("x.part");
        let r = get(&format!("{}/stall", server.base), &part, false, limits()).await;
        assert_eq!(r, Err(FetchError::Stalled));
        assert!(r.unwrap_err().resumable());
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 20_000);
        assert_eq!(get(&format!("{}/ranged", server.base), &part, true, limits()).await, Ok(50_000));
        assert_eq!(std::fs::read(&part).unwrap(), body);
        assert!(server.seen.lock().unwrap().iter().any(|l| l.eq_ignore_ascii_case("range: bytes=20000-")));
    }

    #[tokio::test]
    async fn a_server_that_ignores_the_range_starts_the_file_over() {
        let body = vec![1u8; 3000];
        let b = body.clone();
        let server = start(move |_| Reply::Full(200, vec![], b.clone()));
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("x.part");
        std::fs::write(&part, vec![9u8; 1000]).unwrap();
        assert_eq!(get(&format!("{}/a", server.base), &part, true, limits()).await, Ok(3000));
        assert_eq!(std::fs::read(&part).unwrap(), body);
    }

    #[tokio::test]
    async fn too_large_and_cancel() {
        let server = start(|path| match path {
            "/big" => Reply::Full(200, vec![], vec![0u8; 5000]),
            _ => Reply::StallAfter(vec![0u8; 5000], 10),
        });
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("x.part");
        let small = Limits { max_bytes: 1000, ..limits() };
        assert_eq!(get(&format!("{}/big", server.base), &part, false, small).await, Err(FetchError::TooLarge));
        let cancel = Cancel::default();
        let f = Fetcher::new(true, Limits { stall: Duration::from_secs(20), ..limits() }).unwrap();
        let canceller = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            canceller.cancel();
        });
        let started = std::time::Instant::now();
        let r = f.to_file(&format!("{}/hang", server.base), &part, false, &cancel, |_, _| {}).await;
        assert_eq!(r, Err(FetchError::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!FetchError::Cancelled.resumable());
    }

    #[tokio::test]
    async fn checksum_text() {
        let server = start(|_| Reply::Full(200, vec![], b"abc  a.zip\n".to_vec()));
        let f = Fetcher::new(true, limits()).unwrap();
        assert_eq!(f.text(&format!("{}/c", server.base), &Cancel::default()).await.unwrap(), "abc  a.zip\n");
        assert!(matches!(
            f.text("https://evil.example/c", &Cancel::default()).await,
            Err(FetchError::Disallowed(_))
        ));
    }
}
