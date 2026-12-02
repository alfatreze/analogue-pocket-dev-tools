//! GitHub Releases app auto-update helpers: SemVer comparison, platform asset
//! selection, `SHA256SUMS.txt` parsing, download URL allowlisting, and streaming
//! SHA-256 digest verification.

use crate::{ErrorCode, TauError};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    fs,
    io::{self, Read},
    path::Path,
};

pub const RELEASE_REPO: &str = "alfatreze/analogue-pocket-dev-tools";
pub const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;

const ALLOWED_DOWNLOAD_HOSTS: [&str; 4] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub title: String,
    pub notes: String,
    pub html_url: String,
    pub published_at: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReleaseHistoryEntry {
    pub tag_name: String,
    pub version: String,
    pub title: String,
    pub notes: String,
    pub html_url: String,
    pub published_at: String,
    pub prerelease: bool,
    pub is_current: bool,
    pub is_newer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

fn compare_pre(a: &Option<String>, b: &Option<String>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(sa), Some(sb)) => {
            let mut ia = sa.split('.');
            let mut ib = sb.split('.');
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(pa), Some(pb)) => {
                        let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na.cmp(&nb),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => pa.cmp(pb),
                        };
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                }
            }
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| compare_pre(&self.pre, &other.pre))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parses `v1.2.3`, `1.2.3`, or `v1.2.3-beta.1` (ignoring `+build` metadata).
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next()?.trim();
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.trim().is_empty() => (c.trim(), Some(p.trim().to_string())),
        Some((c, _)) => (c.trim(), None),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

/// Returns true if `candidate` is strictly newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

/// Parses a GitHub `/releases/latest` payload into structured release info.
pub fn parse_github_release(val: &Value) -> Result<ReleaseInfo, TauError> {
    if val.get("draft").and_then(Value::as_bool) == Some(true) {
        return Err(TauError::e(
            ErrorCode::InvalidReleaseManifest,
            "Latest GitHub release is still marked as draft.",
        ));
    }
    let tag_name = val
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            TauError::e(
                ErrorCode::InvalidReleaseManifest,
                "GitHub release payload is missing tag_name.",
            )
        })?
        .to_string();

    let version = if let Some(sv) = parse_semver(&tag_name) {
        match sv.pre {
            Some(pre) => format!("{}.{}.{}-{pre}", sv.major, sv.minor, sv.patch),
            None => format!("{}.{}.{}", sv.major, sv.minor, sv.patch),
        }
    } else {
        tag_name.trim_start_matches(['v', 'V']).to_string()
    };

    let title = val
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tag_name)
        .to_string();

    let notes = val
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    let html_url = val
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    let published_at = val
        .get("published_at")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut assets = Vec::new();
    if let Some(arr) = val.get("assets").and_then(Value::as_array) {
        for item in arr {
            let Some(name) = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(download_url) = item
                .get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
            assets.push(ReleaseAsset {
                name: name.to_string(),
                download_url: download_url.to_string(),
                size,
            });
        }
    }

    Ok(ReleaseInfo {
        tag_name,
        version,
        title,
        notes,
        html_url,
        published_at,
        assets,
    })
}

/// Parses a GitHub `/releases` array payload into an ordered release history & changelog list.
pub fn parse_github_releases_history(
    val: &Value,
    current_version: &str,
    limit: usize,
) -> Result<Vec<ReleaseHistoryEntry>, TauError> {
    let items = val.as_array().ok_or_else(|| {
        TauError::e(
            ErrorCode::InvalidReleaseManifest,
            "GitHub releases history payload must be a JSON array.",
        )
    })?;
    let cur_norm = current_version.trim().trim_start_matches(['v', 'V']);
    let cur_sv = parse_semver(current_version);
    let mut out = Vec::new();
    for item in items {
        if item.get("draft").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let info = parse_github_release(item)?;
        let prerelease = item
            .get("prerelease")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_current = match (parse_semver(&info.version), cur_sv.as_ref()) {
            (Some(a), Some(b)) => &a == b,
            _ => info.version.eq_ignore_ascii_case(cur_norm),
        };
        let is_newer_ver = is_newer(&info.version, current_version);
        out.push(ReleaseHistoryEntry {
            tag_name: info.tag_name,
            version: info.version,
            title: info.title,
            notes: info.notes,
            html_url: info.html_url,
            published_at: info.published_at,
            prerelease,
            is_current,
            is_newer: is_newer_ver,
        });
        if limit > 0 && out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// Selects the installer/bundle asset matching `(target_os, target_arch)`.
pub fn select_asset<'a>(
    assets: &'a [ReleaseAsset],
    target_os: &str,
    target_arch: &str,
) -> Option<&'a ReleaseAsset> {
    match (target_os, target_arch) {
        ("macos", "aarch64") => assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with("_aarch64.dmg") || n.ends_with("_arm64.dmg")
        }),
        ("macos", "x86_64") => assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with("_x64.dmg") || n.ends_with("_x86_64.dmg")
        }),
        ("windows", "x86_64") => assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with("-setup.exe"))
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".msi"))
            }),
        ("linux", "x86_64") => assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".appimage"))
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".deb"))
            }),
        _ => None,
    }
}

/// Returns the `SHA256SUMS.txt` asset from a GitHub release asset list.
pub fn find_checksum_asset(assets: &[ReleaseAsset]) -> Option<&ReleaseAsset> {
    assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
}

fn normalize_asset_name(name: &str) -> String {
    name.trim()
        .trim_start_matches("./")
        .replace(' ', ".")
        .to_ascii_lowercase()
}

/// Parses a `sha256sum`-formatted `SHA256SUMS.txt` for `asset_name`.
///
/// Matches exact filenames as well as GitHub Releases space-to-dot normalized
/// filenames (e.g. `Analogue.Pocket.Dev.Tools_...dmg` vs `Analogue Pocket Dev Tools_...dmg`).
pub fn parse_sha256_for_asset(sums_txt: &str, asset_name: &str) -> Option<String> {
    let target_exact = asset_name
        .trim()
        .trim_start_matches("./")
        .to_ascii_lowercase();
    let target_norm = normalize_asset_name(asset_name);

    for line in sums_txt.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((digest_raw, rest)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        let digest = digest_raw.trim();
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let file_raw = rest
            .trim()
            .trim_start_matches('*')
            .trim()
            .trim_start_matches("./");
        if file_raw.eq_ignore_ascii_case(&target_exact)
            || normalize_asset_name(file_raw) == target_norm
        {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

/// Ensures update downloads come exclusively from allowlisted HTTPS GitHub hosts.
pub fn validate_download_url(url: &str) -> Result<(), TauError> {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("Refusing non-HTTPS update URL '{trimmed}'."),
        ));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("Invalid authority in update URL '{trimmed}'."),
        ));
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&host.as_str()) {
        return Err(TauError::e(
            ErrorCode::InvalidPathReference,
            format!("Refusing update download from untrusted host '{host}'."),
        ));
    }
    Ok(())
}

/// Constant-time case-insensitive comparison of two 64-char SHA-256 hex digests.
pub fn verify_sha256(actual_hex: &str, expected_hex: &str) -> bool {
    let a = actual_hex.trim().as_bytes();
    let e = expected_hex.trim().as_bytes();
    if a.len() != 64
        || e.len() != 64
        || !a.iter().all(|b| b.is_ascii_hexdigit())
        || !e.iter().all(|b| b.is_ascii_hexdigit())
    {
        return false;
    }
    let mut diff = 0u8;
    for (&ab, &eb) in a.iter().zip(e.iter()) {
        diff |= ab.to_ascii_lowercase() ^ eb.to_ascii_lowercase();
    }
    diff == 0
}

/// Incremental SHA-256 stream hasher for chunked downloads.
pub struct StreamHasher(Sha256);

impl Default for StreamHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamHasher {
    pub fn new() -> Self {
        Self(Sha256::new())
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finalize_hex(self) -> String {
        let mut out = String::with_capacity(64);
        for b in self.0.finalize() {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }
}

/// Computes the lowercase hex SHA-256 of an on-disk file in constant memory.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hasher = StreamHasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}
