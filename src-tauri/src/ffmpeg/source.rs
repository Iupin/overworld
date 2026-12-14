//! Where FFmpeg is downloaded from, and which addresses a download may go to.
//!
//! - **Primary:** the pinned build, the one Overworld was tested with: a fixed release asset
//!   of the publisher (FFmpeg-Builds), checked against the SHA-256 compiled in here, and its
//!   `bin/ffmpeg.exe` against a second compiled-in SHA-256.
//! - **Fallback**, only when the pinned asset is gone (HTTP 404 or 410): the publisher's
//!   rolling `latest` release of the same series and variant (win64, LGPL, static, the n9.1
//!   branch), checked against the publisher's `checksums.sha256` of that release. Without a
//!   checksum line for the asset nothing is installed. The UI and the log say that an
//!   untested build was used.
//!
//! Debug builds only: environment switches replace the addresses and the hash, so failure
//! paths can be driven from a local `http://127.0.0.1` server (see [`Sources::from_env`]).

use reqwest::Url;

/// The publisher's project page (shown in About and the download panel).
pub const PUBLISHER_URL: &str = "https://github.com/FFmpeg-Builds/FFmpeg-Builds";
/// FFmpeg's own site.
pub const FFMPEG_SITE_URL: &str = "https://ffmpeg.org/";

/// The pinned build's release asset.
pub const PINNED_URL: &str = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip";
/// SHA-256 of that zip.
pub const PINNED_ZIP_SHA256: &str = "b6542fbb6d391bab3c52f77210e2403b3804b90241c3099f8497d8f4ca772536";
/// SHA-256 of the `bin/ffmpeg.exe` inside it.
pub const PINNED_EXE_SHA256: &str = "4924d3c588793824472614caa2f081bdf59c76bcec7fd9f2943b5a70858f6722";
/// Size of the pinned zip in bytes (for the "about N MB" text and the disk-space check).
pub const PINNED_ZIP_SIZE: u64 = 178_485_182;
/// `ffmpeg -version` of the pinned build.
pub const PINNED_VERSION: &str = "n9.1-7-gb19b76de55-20261130";

/// The fallback: the same series and variant in the publisher's rolling `latest` release.
pub const FALLBACK_URL: &str =
    "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-win64-lgpl-9.1.zip";
/// The checksum file the publisher publishes beside the fallback asset.
pub const FALLBACK_CHECKSUMS_URL: &str =
    "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/checksums.sha256";

/// The only hosts a download may reach, also through redirects: GitHub and the hosts GitHub
/// serves release assets from.
pub const ALLOWED_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

/// A generic user agent: no app version, machine or user details.
pub const USER_AGENT: &str = "Overworld-FFmpeg-download";

/// Debug builds only: replaces [`PINNED_URL`].
pub const URL_ENV: &str = "OVERWORLD_FFMPEG_URL";
/// Debug builds only: replaces [`PINNED_ZIP_SHA256`] (and drops the exe hash check).
pub const SHA256_ENV: &str = "OVERWORLD_FFMPEG_SHA256";
/// Debug builds only: replaces [`FALLBACK_URL`].
pub const FALLBACK_URL_ENV: &str = "OVERWORLD_FFMPEG_FALLBACK_URL";
/// Debug builds only: replaces [`FALLBACK_CHECKSUMS_URL`].
pub const CHECKSUMS_URL_ENV: &str = "OVERWORLD_FFMPEG_CHECKSUMS_URL";

/// One downloadable zip and how to check it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    pub url: String,
    /// Lowercase hex.
    pub zip_sha256: String,
    /// Lowercase hex of the extracted exe, when known.
    pub exe_sha256: Option<String>,
}

/// The addresses of one download run.
#[derive(Debug, Clone, PartialEq)]
pub struct Sources {
    pub pinned: Pin,
    pub fallback_url: String,
    pub checksums_url: String,
    /// Plain `http://` to the loopback address is allowed (debug overrides only).
    pub allow_loopback: bool,
}

impl Sources {
    /// The compiled-in sources.
    pub fn shipped() -> Self {
        Sources {
            pinned: Pin {
                url: PINNED_URL.into(),
                zip_sha256: PINNED_ZIP_SHA256.into(),
                exe_sha256: Some(PINNED_EXE_SHA256.into()),
            },
            fallback_url: FALLBACK_URL.into(),
            checksums_url: FALLBACK_CHECKSUMS_URL.into(),
            allow_loopback: false,
        }
    }

    /// The shipped sources with the debug switches applied (`get` reads a switch). Any
    /// switch set also allows loopback `http://`.
    pub fn with_overrides(get: impl Fn(&str) -> Option<String>) -> Self {
        let mut s = Self::shipped();
        let mut any = false;
        if let Some(url) = get(URL_ENV) {
            s.pinned.url = url;
            any = true;
        }
        if let Some(hash) = get(SHA256_ENV) {
            s.pinned.zip_sha256 = hash.trim().to_ascii_lowercase();
            s.pinned.exe_sha256 = None;
            any = true;
        }
        if let Some(url) = get(FALLBACK_URL_ENV) {
            s.fallback_url = url;
            any = true;
        }
        if let Some(url) = get(CHECKSUMS_URL_ENV) {
            s.checksums_url = url;
            any = true;
        }
        s.allow_loopback = any;
        s
    }

    /// The sources of this build: the debug switches in debug builds, never in release.
    pub fn from_env() -> Self {
        #[cfg(debug_assertions)]
        {
            Self::with_overrides(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))
        }
        #[cfg(not(debug_assertions))]
        {
            Self::shipped()
        }
    }

    /// Whether any address differs from the shipped ones.
    pub fn overridden(&self) -> bool {
        self != &Self::shipped()
    }
}

/// Whether a download may connect to `url`: HTTPS to one of [`ALLOWED_HOSTS`], or (only
/// with `allow_loopback`) plain HTTP to 127.0.0.1 / localhost. Used for the first address
/// and for every redirect.
pub fn url_allowed(url: &Url, allow_loopback: bool) -> bool {
    let Some(host) = url.host_str() else { return false };
    let host = host.to_ascii_lowercase();
    match url.scheme() {
        "https" => {
            ALLOWED_HOSTS.contains(&host.as_str())
                || (allow_loopback && is_loopback(&host))
        }
        "http" => allow_loopback && is_loopback(&host),
        _ => false,
    }
}

fn is_loopback(host: &str) -> bool {
    host == "127.0.0.1" || host == "localhost" || host == "[::1]"
}

/// The file name a URL ends with (for the checksum lookup).
pub fn file_name_of(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    url.path_segments()?.next_back().filter(|s| !s.is_empty()).map(str::to_string)
}

/// The SHA-256 a `sha256sum`-style checksum file gives for `asset` (`<hex>  <name>` or
/// `<hex> *<name>` lines). Only an exact name matches, and only a well-formed 64-digit hex
/// value counts. `None` if the file has no such line.
pub fn checksum_for(checksums: &str, asset: &str) -> Option<String> {
    checksums.lines().find_map(|line| {
        let line = line.trim();
        let (hash, rest) = line.split_once(char::is_whitespace)?;
        let name = rest.trim_start().trim_start_matches('*');
        (name == asset && is_sha256_hex(hash)).then(|| hash.to_ascii_lowercase())
    })
}

/// 64 hex digits.
pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn only_https_to_github_hosts_is_allowed() {
        for ok in [
            PINNED_URL,
            FALLBACK_URL,
            "https://objects.githubusercontent.com/x",
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sig=x",
            "https://GitHub.com/x",
        ] {
            assert!(url_allowed(&url(ok), false), "{ok}");
        }
        for bad in [
            "http://github.com/x",
            "https://evil.example/ffmpeg.zip",
            "https://github.com.evil.example/x",
            "https://raw.githubusercontent.com/x",
            "https://user:pw@evil.example/x",
            "ftp://github.com/x",
            "http://127.0.0.1:8080/x",
            "file:///C:/x.zip",
        ] {
            assert!(!url_allowed(&url(bad), false), "{bad}");
        }
    }

    #[test]
    fn loopback_http_only_with_the_debug_override() {
        assert!(url_allowed(&url("http://127.0.0.1:8080/x.zip"), true));
        assert!(url_allowed(&url("http://localhost:8080/x.zip"), true));
        assert!(!url_allowed(&url("http://192.168.1.2/x.zip"), true));
        assert!(!url_allowed(&url("http://evil.example/x.zip"), true));
        // The override does not open other HTTPS hosts either.
        assert!(!url_allowed(&url("https://evil.example/x.zip"), true));
    }

    #[test]
    fn the_shipped_pin_is_the_tested_build() {
        let s = Sources::shipped();
        assert_eq!(
            s.pinned.url,
            "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip"
        );
        assert!(is_sha256_hex(&s.pinned.zip_sha256));
        assert!(is_sha256_hex(s.pinned.exe_sha256.as_deref().unwrap()));
        assert!(!s.allow_loopback);
        assert!(!s.overridden());
        // The fallback is the same series and variant (n9.1, win64, LGPL, not shared).
        assert_eq!(
            file_name_of(&s.fallback_url).as_deref(),
            Some("ffmpeg-n9.1-latest-win64-lgpl-9.1.zip")
        );
        assert_eq!(file_name_of(&s.checksums_url).as_deref(), Some("checksums.sha256"));
    }

    #[test]
    fn overrides_replace_addresses_and_hash_and_allow_loopback() {
        let s = Sources::with_overrides(|name| match name {
            URL_ENV => Some("http://127.0.0.1:1/pin.zip".into()),
            SHA256_ENV => Some(" ABCDEF ".into()),
            _ => None,
        });
        assert_eq!(s.pinned.url, "http://127.0.0.1:1/pin.zip");
        assert_eq!(s.pinned.zip_sha256, "abcdef");
        assert_eq!(s.pinned.exe_sha256, None);
        assert_eq!(s.fallback_url, FALLBACK_URL);
        assert!(s.allow_loopback && s.overridden());
        assert_eq!(Sources::with_overrides(|_| None), Sources::shipped());
    }

    #[test]
    fn the_fallback_hash_is_the_exact_assets_line() {
        let h = "5c5c7f525783a4b5c6054717bcfb34fdc824fcef2eb92deadd8706b8832a2563";
        let other = "34eab2e1daf6a3a43f5c2c483134d5e9f94ec50be1c6b2172ed6c5010b4df4dd";
        let file = format!(
            "{other}  ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip\n{h}  ffmpeg-n9.1-latest-win64-lgpl-9.1.zip\n"
        );
        assert_eq!(checksum_for(&file, "ffmpeg-n9.1-latest-win64-lgpl-9.1.zip").as_deref(), Some(h));
        assert_eq!(
            checksum_for(&file, "ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip").as_deref(),
            Some(other)
        );
        // Binary-mode marker, CRLF and upper case.
        let star = format!("{}  *a.zip\r\n", h.to_uppercase());
        assert_eq!(checksum_for(&star, "a.zip").as_deref(), Some(h));
        // No line, a prefix of the name, a malformed hash: nothing.
        assert_eq!(checksum_for(&file, "ffmpeg-n9.1-latest-win64-lgpl-9.1"), None);
        assert_eq!(checksum_for("xyz  a.zip\n", "a.zip"), None);
        assert_eq!(checksum_for("", "a.zip"), None);
    }
}
