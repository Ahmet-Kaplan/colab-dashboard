//! In-app updater backed by GitHub Releases.
//!
//! Security model (see also `scripts/release-checksums.sh`):
//! - Every byte is fetched over HTTPS from GitHub hosts only (`github.com`,
//!   `api.github.com`, `*.githubusercontent.com`). Each redirect hop is checked
//!   against the same allowlist. A `COLAB_DASHBOARD_UPDATE_API_BASE` override
//!   additionally allows its own origin (plain HTTP only for loopback).
//! - The downloaded package must match a SHA-256 digest taken from, in order:
//!   a `<asset>.sha256` sidecar asset, a `SHA256SUMS` asset, or the `digest`
//!   GitHub computes for every release asset. No digest means no install.
//! - When the binary is built with `COLAB_DASHBOARD_UPDATE_PUBKEY` (base64 of a
//!   raw 32-byte Ed25519 public key), the checksum file must carry a valid
//!   detached Ed25519 signature (`<checksum file>.sig`); the GitHub digest
//!   fallback is then not accepted.
//! - Packages are streamed into an exclusively created, owner-only temp file in
//!   a private (0700) directory, hashed while streaming, size-capped, and only
//!   renamed into place / executed after verification.
//! - Unparseable or older release tags are never offered as an update, and an
//!   asset for another CPU architecture is never selected.

use crate::state::{AppState, LogLevel};
use chrono::Utc;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::Emitter;
use tokio::io::AsyncWriteExt;

pub const DEFAULT_GITHUB_REPO: &str = "mbilalbenli/colab-dashboard";
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";

/// Base64 of the raw 32-byte Ed25519 public key that release checksum files are
/// signed with. Baked in at compile time; `None` disables signature checks.
const UPDATE_PUBKEY_B64: Option<&str> = option_env!("COLAB_DASHBOARD_UPDATE_PUBKEY");

/// Upper bound for a downloaded update package.
const MAX_UPDATE_BYTES: u64 = 1024 * 1024 * 1024;
/// Upper bound for a checksum / signature sidecar file.
const MAX_SIDECAR_BYTES: u64 = 64 * 1024;
const MAX_REDIRECTS: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub no_releases_yet: bool,
    pub release_name: Option<String>,
    pub release_notes: Option<String>,
    pub release_url: Option<String>,
    pub published_at: Option<String>,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size_bytes: Option<u64>,
    pub install_mode: String,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressEvent {
    pub stage: String,
    pub percent: Option<u8>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInstallResult {
    pub installed_version: String,
    pub install_mode: String,
    pub restarting: bool,
    pub message: String,
    pub downloaded_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallMode {
    AppImage(PathBuf),
    WindowsInstaller,
    LinuxDeb,
    SourceCheckout(PathBuf),
    Manual,
}

impl InstallMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            InstallMode::AppImage(_) => "appimage",
            InstallMode::WindowsInstaller => "windows_installer",
            InstallMode::LinuxDeb => "linux_deb",
            InstallMode::SourceCheckout(_) => "source_checkout",
            InstallMode::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    /// `"sha256:<hex>"`, computed by GitHub for every uploaded asset.
    #[serde(default)]
    digest: Option<String>,
}

pub fn current_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn github_repo() -> String {
    std::env::var("COLAB_DASHBOARD_UPDATE_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_REPO.to_string())
}

fn github_api_base() -> String {
    std::env::var("COLAB_DASHBOARD_UPDATE_API_BASE")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_API_BASE.to_string())
}

/// Parses a SemVer string like `"v0.2.1"` or `"0.2.1-rc.1"` into `(major, minor, patch, is_prerelease)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let (core, is_pre) = match trimmed.split_once('-') {
        Some((c, _)) => (c, true),
        None => (trimmed, false),
    };
    let core = core.split('+').next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch, is_pre))
}

/// Returns `true` only when both versions parse and `latest` is strictly newer
/// than `current`. An unparseable tag is never treated as an update, so a
/// crafted or odd release name cannot trigger a (possibly older) install.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some((c_maj, c_min, c_pat, c_pre)), Some((l_maj, l_min, l_pat, l_pre))) => {
            match (l_maj, l_min, l_pat).cmp(&(c_maj, c_min, c_pat)) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => c_pre && !l_pre,
            }
        }
        _ => false,
    }
}

pub fn detect_install_mode() -> InstallMode {
    #[cfg(target_os = "linux")]
    {
        if let Ok(appimage) = std::env::var("APPIMAGE") {
            let path = PathBuf::from(appimage.trim());
            if path.is_file() {
                return InstallMode::AppImage(path);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        return InstallMode::WindowsInstaller;
    }

    if let Ok(exe) = std::env::current_exe() {
        // Detect running from a local git checkout (`<repo>/src-tauri/target/...`)
        for ancestor in exe.ancestors() {
            if ancestor.join(".git").exists() && ancestor.join("scripts").join("setup.sh").exists()
            {
                return InstallMode::SourceCheckout(ancestor.to_path_buf());
            }
        }
        #[cfg(target_os = "linux")]
        {
            if exe.starts_with("/usr/bin") || exe.starts_with("/usr/local/bin") {
                return InstallMode::LinuxDeb;
            }
        }
    }

    InstallMode::Manual
}

fn current_arch_tokens() -> &'static [&'static str] {
    #[cfg(target_arch = "x86_64")]
    {
        &["amd64", "x86_64", "x64"]
    }
    #[cfg(target_arch = "aarch64")]
    {
        &["arm64", "aarch64"]
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        &[]
    }
}

fn asset_matches_arch(name_lower: &str) -> bool {
    let tokens = current_arch_tokens();
    if tokens.is_empty() {
        return true;
    }
    if tokens.iter().any(|t| name_lower.contains(t)) {
        return true;
    }
    // If asset has no arch tag at all, accept it as generic
    let all_arch = ["amd64", "x86_64", "x64", "arm64", "aarch64", "i386", "x86"];
    !all_arch.iter().any(|t| name_lower.contains(t))
}

/// Picks the installable asset for `mode`. Only assets built for this CPU
/// architecture (or carrying no architecture tag) are considered: installing a
/// foreign-arch package would replace a working install with one that cannot
/// start.
fn select_release_asset<'a>(
    assets: &'a [GitHubAsset],
    mode: &InstallMode,
) -> Option<&'a GitHubAsset> {
    let preferred_exts: &[&str] = match mode {
        InstallMode::AppImage(_) => &[".appimage"],
        InstallMode::WindowsInstaller => &["-setup.exe", ".exe", ".msi"],
        InstallMode::LinuxDeb => &[".deb", ".appimage"],
        InstallMode::SourceCheckout(_) | InstallMode::Manual => {
            #[cfg(target_os = "linux")]
            {
                &[".appimage", ".deb"]
            }
            #[cfg(target_os = "windows")]
            {
                &["-setup.exe", ".exe", ".msi"]
            }
            #[cfg(target_os = "macos")]
            {
                &[".dmg", ".app.tar.gz"]
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
            {
                &[]
            }
        }
    };

    for ext in preferred_exts {
        if let Some(asset) = assets.iter().find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(ext) && asset_matches_arch(&lower)
        }) {
            return Some(asset);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// URL / host policy
// ---------------------------------------------------------------------------

/// Which URLs the updater may contact (initial request and every redirect).
#[derive(Debug, Clone, Default)]
struct UrlPolicy {
    /// `(scheme, host, port)` of an explicitly configured API base override.
    extra_origin: Option<(String, String, u16)>,
}

fn is_github_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "github.com"
        || host == "api.github.com"
        || (host.ends_with(".githubusercontent.com") && host.len() > ".githubusercontent.com".len())
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost")
        || h.parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

impl UrlPolicy {
    /// Builds the policy for an API base. The default GitHub API adds nothing;
    /// an override adds its own origin, but plain HTTP only for loopback hosts.
    fn for_api_base(api_base: &str) -> Self {
        let Ok(url) = reqwest::Url::parse(api_base) else {
            return Self::default();
        };
        let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
            return Self::default();
        };
        let scheme = url.scheme().to_string();
        let allowed = scheme == "https" || (scheme == "http" && is_loopback_host(host));
        if !allowed || (is_github_host(host) && scheme == "https") {
            return Self::default();
        }
        Self {
            extra_origin: Some((scheme, host.to_ascii_lowercase(), port)),
        }
    }

    fn allows(&self, url: &reqwest::Url) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        if !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        if url.scheme() == "https" && is_github_host(host) {
            return true;
        }
        match &self.extra_origin {
            Some((scheme, h, port)) => {
                url.scheme() == scheme
                    && host.eq_ignore_ascii_case(h)
                    && url.port_or_known_default() == Some(*port)
            }
            None => false,
        }
    }

    fn check(&self, raw: &str) -> Result<reqwest::Url, String> {
        let url = reqwest::Url::parse(raw).map_err(|e| format!("Invalid update URL {raw:?}: {e}"))?;
        if self.allows(&url) {
            Ok(url)
        } else {
            Err(format!(
                "Refusing to download update from untrusted location {}://{}",
                url.scheme(),
                url.host_str().unwrap_or("?")
            ))
        }
    }
}

fn build_http_client(policy: &UrlPolicy, timeout_secs: u64) -> Result<reqwest::Client, String> {
    let redirect_policy = policy.clone();
    reqwest::Client::builder()
        .user_agent(format!("colab-dashboard/{}", current_app_version()))
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects while fetching update")
            } else if redirect_policy.allows(attempt.url()) {
                attempt.follow()
            } else {
                let msg = format!(
                    "refusing redirect to untrusted location {}://{}",
                    attempt.url().scheme(),
                    attempt.url().host_str().unwrap_or("?")
                );
                attempt.error(msg)
            }
        }))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

// ---------------------------------------------------------------------------
// Checksums and signatures
// ---------------------------------------------------------------------------

/// Reduces a release asset name to a safe single path component, or rejects it.
fn sanitize_asset_file_name(name: &str) -> Result<String, String> {
    let ok = !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'));
    if ok {
        Ok(name.to_string())
    } else {
        Err(format!("Refusing release asset with unsafe file name {name:?}"))
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_sha256_hex(raw: &str) -> Option<[u8; 32]> {
    let raw = raw.trim();
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in raw.as_bytes().chunks(2).enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        out[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

/// Parses `sha256sum`-style text (`<hex>  <name>` or `<hex> *<name>` per line,
/// or a single bare `<hex>`) and returns the digest recorded for `asset_name`.
fn parse_checksum_file(text: &str, asset_name: &str) -> Result<[u8; 32], String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let all: Vec<&str> = lines.by_ref().collect();
    for line in &all {
        let mut parts = line.splitn(2, char::is_whitespace);
        let hex = parts.next().unwrap_or_default();
        let name = parts.next().map(|n| n.trim().trim_start_matches('*'));
        match name {
            Some(n) if github_asset_name(n) == github_asset_name(asset_name) => {
                return parse_sha256_hex(hex)
                    .ok_or_else(|| format!("Malformed SHA-256 entry for {asset_name}"));
            }
            None if all.len() == 1 => {
                return parse_sha256_hex(hex)
                    .ok_or_else(|| format!("Malformed SHA-256 entry for {asset_name}"));
            }
            _ => {}
        }
    }
    Err(format!("Checksum file has no SHA-256 entry for {asset_name}"))
}

/// GitHub stores uploaded assets with spaces replaced by dots, so a checksum
/// line written for "Colab Dashboard_x.AppImage" names the asset
/// "Colab.Dashboard_x.AppImage".
fn github_asset_name(name: &str) -> String {
    name.replace(' ', ".")
}

fn parse_github_digest(digest: Option<&str>) -> Option<[u8; 32]> {
    let d = digest?.trim();
    let (algo, hex) = d.split_once(':')?;
    if !algo.eq_ignore_ascii_case("sha256") {
        return None;
    }
    parse_sha256_hex(hex)
}

fn decode_public_key(b64: &str) -> Result<[u8; 32], String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| format!("Update signing public key is not valid base64: {e}"))?;
    bytes
        .try_into()
        .map_err(|_| "Update signing public key must be 32 raw Ed25519 bytes".to_string())
}

/// Verifies a detached Ed25519 signature. Accepts the raw 64-byte signature
/// (`openssl pkeyutl -sign -rawin`) or the same bytes base64-encoded.
fn verify_ed25519(public_key: &[u8; 32], message: &[u8], sig_file: &[u8]) -> Result<(), String> {
    use base64::Engine;
    let sig: Vec<u8> = if sig_file.len() == 64 {
        sig_file.to_vec()
    } else {
        let text = std::str::from_utf8(sig_file).map_err(|_| "Malformed update signature".to_string())?;
        base64::engine::general_purpose::STANDARD
            .decode(text.trim())
            .map_err(|_| "Malformed update signature".to_string())?
    };
    if sig.len() != 64 {
        return Err("Malformed update signature (expected 64 bytes)".to_string());
    }
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(message, &sig)
        .map_err(|_| "Update signature verification FAILED; refusing to install".to_string())
}

fn configured_public_key() -> Result<Option<[u8; 32]>, String> {
    match UPDATE_PUBKEY_B64.map(str::trim).filter(|s| !s.is_empty()) {
        Some(b64) => decode_public_key(b64).map(Some),
        None => Ok(None),
    }
}

/// Fetches a small sidecar file (checksum / signature) under `policy`.
async fn fetch_small(
    client: &reqwest::Client,
    policy: &UrlPolicy,
    raw_url: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let url = policy.check(raw_url)?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed to download update metadata: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Failed to download update metadata: HTTP {}", resp.status()));
    }
    if resp.content_length().is_some_and(|n| n > max_bytes) {
        return Err("Update metadata file is too large".to_string());
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Update metadata download interrupted: {e}"))?;
        if out.len() as u64 + chunk.len() as u64 > max_bytes {
            return Err("Update metadata file is too large".to_string());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Determines the SHA-256 the downloaded `asset` must have.
///
/// With `public_key` set, a checksum file plus a valid signature over it is
/// mandatory. Without it, a checksum file is preferred and GitHub's own asset
/// digest is the fallback; when both exist they must agree.
async fn resolve_expected_sha256(
    client: &reqwest::Client,
    policy: &UrlPolicy,
    assets: &[GitHubAsset],
    asset: &GitHubAsset,
    public_key: Option<&[u8; 32]>,
) -> Result<[u8; 32], String> {
    let sidecar_name = format!("{}.sha256", asset.name);
    let checksum_asset = assets
        .iter()
        .find(|a| a.name == sidecar_name)
        .or_else(|| assets.iter().find(|a| a.name == "SHA256SUMS"))
        .or_else(|| assets.iter().find(|a| a.name == "SHA256SUMS.txt"));
    let github_digest = parse_github_digest(asset.digest.as_deref());

    let from_file = match checksum_asset {
        Some(ca) => {
            let text = fetch_small(client, policy, &ca.browser_download_url, MAX_SIDECAR_BYTES).await?;
            if let Some(pk) = public_key {
                let sig_name = format!("{}.sig", ca.name);
                let sig_asset = assets.iter().find(|a| a.name == sig_name).ok_or_else(|| {
                    format!("Release is missing the signature {sig_name}; refusing to install an unsigned update")
                })?;
                let sig = fetch_small(client, policy, &sig_asset.browser_download_url, MAX_SIDECAR_BYTES).await?;
                verify_ed25519(pk, &text, &sig)?;
            }
            let text = String::from_utf8(text).map_err(|_| "Checksum file is not UTF-8".to_string())?;
            Some(parse_checksum_file(&text, &asset.name)?)
        }
        None => None,
    };

    if public_key.is_some() && from_file.is_none() {
        return Err(format!(
            "Release has no signed checksum file ({sidecar_name} or SHA256SUMS); refusing to install"
        ));
    }

    match (from_file, github_digest) {
        (Some(a), Some(b)) if a != b => Err(format!(
            "Checksum mismatch between {} and GitHub's asset digest; refusing to install",
            checksum_asset.map(|a| a.name.as_str()).unwrap_or("checksum file")
        )),
        (Some(a), _) => Ok(a),
        (None, Some(b)) => Ok(b),
        (None, None) => Err(format!(
            "Release publishes no SHA-256 checksum for {} ({sidecar_name}, SHA256SUMS or GitHub digest); \
             refusing to install an unverified update. Download it manually from GitHub Releases.",
            asset.name
        )),
    }
}

// ---------------------------------------------------------------------------
// Download
// ---------------------------------------------------------------------------

/// Creates `dir` (and parents) and makes it private to the current user.
fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create updates directory: {e}"))?;
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| format!("Failed to inspect updates directory: {e}"))?;
    if !meta.is_dir() {
        return Err(format!("Updates directory {} is not a real directory", dir.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // A directory owned by someone else must never hold our installers.
        if let Some(uid) = current_uid() {
            if meta.uid() != uid {
                return Err(format!("Updates directory {} is not owned by the current user", dir.display()));
            }
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("Failed to restrict updates directory permissions: {e}"))?;
    }
    Ok(())
}

/// Current user's uid, read from `/proc/self` (Linux) without `unsafe`.
#[cfg(unix)]
fn current_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// Per-user directory for downloaded installers. Never falls back to a shared
/// temp dir.
fn private_updates_dir() -> Result<PathBuf, String> {
    let base = dirs::cache_dir()
        .ok_or_else(|| "No per-user cache directory available for downloading updates".to_string())?;
    let dir = base.join("colab-dashboard").join("updates");
    ensure_private_dir(&dir)?;
    Ok(dir)
}

struct VerifiedDownload<'a> {
    url: &'a str,
    expected_sha256: [u8; 32],
    expected_size: Option<u64>,
    max_bytes: u64,
    /// Set the owner-executable bits before moving the file into place.
    executable: bool,
}

fn is_single_path_component(name: &str) -> bool {
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(std::path::Component::Normal(c)) if c == std::ffi::OsStr::new(name))
        && comps.next().is_none()
        && !name.contains(['/', '\\', '\0'])
}

/// Streams `req.url` into an exclusively created temp file in `dest_dir`,
/// verifies size and SHA-256, and only then renames it to `dest_dir/final_name`.
/// On any failure the temp file is removed and `final_name` is left untouched.
async fn download_verified(
    client: &reqwest::Client,
    policy: &UrlPolicy,
    req: &VerifiedDownload<'_>,
    dest_dir: &Path,
    final_name: &str,
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<PathBuf, String> {
    // `final_name` may be a local name (the running AppImage's own file name,
    // which can contain spaces), so only require a single plain component here;
    // names taken from a release are run through `sanitize_asset_file_name`
    // by the callers.
    if !is_single_path_component(final_name) {
        return Err(format!("Refusing update target with unsafe file name {final_name:?}"));
    }
    let url = policy.check(req.url)?;
    let tmp_path = dest_dir.join(format!(".{final_name}.{}.part", uuid::Uuid::new_v4().simple()));

    let result = download_into(client, url, req, &tmp_path, progress).await;
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(e);
    }

    let final_path = dest_dir.join(final_name);
    #[cfg(windows)]
    {
        let _ = std::fs::remove_file(&final_path);
    }
    if let Err(e) = tokio::fs::rename(&tmp_path, &final_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(format!("Failed moving verified update into place at {}: {e}", final_path.display()));
    }
    Ok(final_path)
}

async fn download_into(
    client: &reqwest::Client,
    url: reqwest::Url,
    req: &VerifiedDownload<'_>,
    tmp_path: &Path,
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<(), String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed to download update asset: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Failed to download update asset: HTTP {}", resp.status()));
    }
    let total_bytes = resp.content_length().or(req.expected_size).filter(|n| *n > 0);
    if total_bytes.is_some_and(|n| n > req.max_bytes) {
        return Err("Update asset is larger than the allowed maximum".to_string());
    }

    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut file = opts
        .open(tmp_path)
        .await
        .map_err(|e| format!("Failed to create temporary download file: {e}"))?;

    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut stream = resp.bytes_stream();
    progress(0, total_bytes);
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("Download interrupted: {e}"))?;
        downloaded += chunk.len() as u64;
        if downloaded > req.max_bytes {
            return Err("Update asset is larger than the allowed maximum".to_string());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("Failed writing update file: {e}"))?;
        progress(downloaded, total_bytes);
    }
    file.flush()
        .await
        .map_err(|e| format!("Failed flushing downloaded file: {e}"))?;
    file.sync_all()
        .await
        .map_err(|e| format!("Failed syncing downloaded file: {e}"))?;
    drop(file);

    if downloaded == 0 {
        return Err("Downloaded update file is empty".to_string());
    }
    if let Some(expected) = req.expected_size.filter(|n| *n > 0) {
        if downloaded != expected {
            return Err(format!(
                "Downloaded file size mismatch (got {downloaded} bytes, expected {expected} bytes)"
            ));
        }
    }
    let actual = hasher.finalize();
    if actual.as_slice() != req.expected_sha256.as_slice() {
        return Err(format!(
            "Downloaded update failed SHA-256 verification (got {}, expected {}); refusing to install",
            hex_lower(actual.as_slice()),
            hex_lower(&req.expected_sha256)
        ));
    }

    #[cfg(unix)]
    if req.executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp_path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Failed setting executable permission on update: {e}"))?;
    }
    Ok(())
}

/// Refuses an asset whose file name does not carry the release's version
/// (e.g. `Colab.Dashboard_0.2.5_amd64.AppImage` for tag `v0.2.5`). Checksums
/// and signatures cover bytes, not the tag, so without this an older signed
/// package re-posted under a newer tag would verify and silently downgrade.
fn ensure_asset_matches_tag(asset_name: &str, tag: &str) -> Result<(), String> {
    let version = tag.trim().trim_start_matches(['v', 'V']);
    // The version must stand alone: not preceded by a digit/letter/dot
    // ("10.2.5") and not continued by a digit or ".<digit>" ("0.2.50", "0.2.5.1").
    let matches = !version.is_empty()
        && asset_name.match_indices(version).any(|(i, _)| {
            let before = asset_name[..i].chars().next_back();
            let rest = &asset_name[i + version.len()..];
            let continues_number = rest.starts_with(|c: char| c.is_ascii_digit())
                || (rest.starts_with('.') && rest[1..].starts_with(|c: char| c.is_ascii_digit()));
            !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '.') && !continues_number
        });
    if matches {
        Ok(())
    } else {
        Err(format!(
            "Release asset {asset_name} does not carry the release version {version}; refusing to install"
        ))
    }
}

/// Where a verified download ends up.
struct DownloadTarget {
    dir: PathBuf,
    file_name: String,
    /// Mark the file executable (before it is moved into place).
    executable: bool,
}

/// Resolves the expected digest for `asset`, then downloads and verifies it.
async fn fetch_verified_asset(
    client: &reqwest::Client,
    policy: &UrlPolicy,
    release_assets: &[GitHubAsset],
    asset: &GitHubAsset,
    public_key: Option<&[u8; 32]>,
    target: &DownloadTarget,
    progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<PathBuf, String> {
    let expected_sha256 = resolve_expected_sha256(client, policy, release_assets, asset, public_key).await?;
    let req = VerifiedDownload {
        url: &asset.browser_download_url,
        expected_sha256,
        expected_size: Some(asset.size).filter(|n| *n > 0),
        max_bytes: MAX_UPDATE_BYTES,
        executable: target.executable,
    };
    download_verified(client, policy, &req, &target.dir, &target.file_name, progress).await
}

fn emit_progress_sync(
    handle: Option<&tauri::AppHandle>,
    stage: &str,
    percent: Option<u8>,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    message: impl Into<String>,
) {
    let payload = UpdateProgressEvent {
        stage: stage.to_string(),
        percent,
        downloaded_bytes,
        total_bytes,
        message: message.into(),
    };
    if let Some(handle) = handle {
        let _ = handle.emit("update-progress", &payload);
    }
}

async fn emit_progress(
    state: &Arc<AppState>,
    stage: &str,
    percent: Option<u8>,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    message: impl Into<String>,
) {
    let handle = state.app_handle.read().await.clone();
    emit_progress_sync(handle.as_ref(), stage, percent, downloaded_bytes, total_bytes, message);
}

/// Progress callback that emits `update-progress` events every ~5%.
fn download_progress_reporter(
    handle: Option<tauri::AppHandle>,
) -> impl Fn(u64, Option<u64>) + Send + Sync {
    let last_pct = std::sync::atomic::AtomicU8::new(0);
    move |downloaded, total| {
        let pct = total
            .map(|t| ((downloaded.saturating_mul(100)) / t.max(1)).min(100) as u8)
            .unwrap_or(0);
        let prev = last_pct.load(std::sync::atomic::Ordering::Relaxed);
        if downloaded == 0 || pct >= prev.saturating_add(5) || Some(downloaded) == total {
            last_pct.store(pct, std::sync::atomic::Ordering::Relaxed);
            emit_progress_sync(
                handle.as_ref(),
                "downloading",
                Some(pct),
                downloaded,
                total,
                format!("Downloading update ({pct}%)..."),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Check
// ---------------------------------------------------------------------------

async fn fetch_latest_release(
    client: &reqwest::Client,
    policy: &UrlPolicy,
    api_base: &str,
    repo: &str,
) -> Result<Option<GitHubRelease>, String> {
    // The release JSON is the trust root for asset URLs and GitHub digests, so
    // it is subject to the same host policy as the downloads.
    let latest_url = policy.check(&format!("{api_base}/repos/{repo}/releases/latest"))?;
    let resp = client
        .get(latest_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Failed to reach GitHub Releases API: {e}"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        // Fallback: list releases in case only prereleases exist or no release yet
        let list_url = policy.check(&format!("{api_base}/repos/{repo}/releases?per_page=5"))?;
        let list_resp = client
            .get(list_url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| format!("Failed to query GitHub Releases list: {e}"))?;
        if !list_resp.status().is_success() {
            let status = list_resp.status();
            let body = list_resp.text().await.unwrap_or_default();
            return Err(format!("GitHub Releases API returned HTTP {status}: {body}"));
        }
        let releases: Vec<GitHubRelease> = list_resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse GitHub releases JSON: {e}"))?;
        Ok(releases.into_iter().find(|r| !r.draft))
    } else if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(format!("GitHub Releases API returned HTTP {status}: {body}"))
    } else {
        resp.json()
            .await
            .map(Some)
            .map_err(|e| format!("Failed to parse GitHub release JSON: {e}"))
    }
}

async fn check_for_updates_inner(
    state: &Arc<AppState>,
) -> Result<(UpdateCheckResult, Option<GitHubRelease>), String> {
    let repo = github_repo();
    let api_base = github_api_base();
    let mode = detect_install_mode();
    let current = current_app_version().to_string();
    let checked_at = Utc::now().to_rfc3339();

    let policy = UrlPolicy::for_api_base(&api_base);
    let client = build_http_client(&policy, 20)?;
    let release = fetch_latest_release(&client, &policy, &api_base, &repo).await?;

    let result = match &release {
        None => UpdateCheckResult {
            current_version: current,
            latest_version: None,
            update_available: false,
            no_releases_yet: true,
            release_name: None,
            release_notes: None,
            release_url: Some(format!("https://github.com/{repo}/releases")),
            published_at: None,
            asset_name: None,
            asset_url: None,
            asset_size_bytes: None,
            install_mode: mode.as_str().to_string(),
            checked_at,
        },
        Some(rel) => {
            let latest_clean = rel
                .tag_name
                .trim()
                .trim_start_matches(['v', 'V'])
                .to_string();
            let update_available = is_newer_version(&current, &rel.tag_name);
            let asset = select_release_asset(&rel.assets, &mode);
            UpdateCheckResult {
                current_version: current,
                latest_version: Some(latest_clean),
                update_available,
                no_releases_yet: false,
                release_name: rel
                    .name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or(Some(rel.tag_name.clone())),
                release_notes: rel.body.clone(),
                release_url: rel.html_url.clone(),
                published_at: rel.published_at.clone(),
                asset_name: asset.map(|a| a.name.clone()),
                asset_url: asset.map(|a| a.browser_download_url.clone()),
                asset_size_bytes: asset.map(|a| a.size),
                install_mode: mode.as_str().to_string(),
                checked_at,
            }
        }
    };

    {
        let mut slot = state.last_update_check.write().await;
        *slot = Some(result.clone());
    }

    if result.update_available {
        state
            .push_log(
                None,
                LogLevel::Info,
                format!(
                    "Update available: v{} -> v{}",
                    result.current_version,
                    result.latest_version.as_deref().unwrap_or("latest")
                ),
            )
            .await;
        if let Some(handle) = state.app_handle.read().await.as_ref() {
            let _ = handle.emit("update-available", &result);
        }
    }

    Ok((result, release))
}

pub async fn check_for_updates(state: &Arc<AppState>) -> Result<UpdateCheckResult, String> {
    check_for_updates_inner(state).await.map(|(r, _)| r)
}

// ---------------------------------------------------------------------------
// Install
// ---------------------------------------------------------------------------

pub async fn install_update(
    state: &Arc<AppState>,
    app_handle: Option<tauri::AppHandle>,
) -> Result<UpdateInstallResult, String> {
    let (info, release) = check_for_updates_inner(state).await?;
    if !info.update_available {
        return Err(format!(
            "Already on the latest version (v{}).",
            info.current_version
        ));
    }
    let release = release.ok_or_else(|| "No release found on GitHub.".to_string())?;

    let latest_version = info
        .latest_version
        .clone()
        .unwrap_or_else(|| "latest".to_string());
    let mode = detect_install_mode();
    let policy = UrlPolicy::for_api_base(&github_api_base());
    let public_key = configured_public_key()?;
    let asset = select_release_asset(&release.assets, &mode);
    if let Some(a) = asset {
        ensure_asset_matches_tag(&a.name, &release.tag_name)?;
    }
    let progress = download_progress_reporter(app_handle.clone());

    // Downloads `asset` into `dest_dir/final_name` after verification.
    let fetch = |asset: &GitHubAsset, dest_dir: PathBuf, final_name: String, executable: bool| {
        let policy = policy.clone();
        let assets = release.assets.clone();
        let asset = asset.clone();
        let progress = &progress;
        async move {
            let client = build_http_client(&policy, 600)?;
            let path = fetch_verified_asset(
                &client,
                &policy,
                &assets,
                &asset,
                public_key.as_ref(),
                &DownloadTarget {
                    dir: dest_dir,
                    file_name: final_name,
                    executable,
                },
                progress,
            )
            .await?;
            Ok::<PathBuf, String>(path)
        }
    };

    match &mode {
        InstallMode::AppImage(current_appimage) => {
            let asset = asset
                .ok_or_else(|| "No .AppImage asset found in the latest GitHub release.".to_string())?;
            let parent = current_appimage
                .parent()
                .ok_or_else(|| "Cannot determine the AppImage directory".to_string())?
                .to_path_buf();
            let file_name = current_appimage
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| "Cannot determine the AppImage file name".to_string())?
                .to_string();

            emit_progress(state, "downloading", Some(0), 0, Some(asset.size), "Downloading update...").await;
            // Staged as an exclusive sibling file (same filesystem), verified,
            // marked executable and only then atomically renamed over the
            // running AppImage.
            fetch(asset, parent, file_name, true).await?;

            emit_progress(
                state,
                "restarting",
                Some(100),
                asset.size,
                Some(asset.size),
                format!("Updated to v{latest_version}. Restarting..."),
            )
            .await;

            let relaunch_path = current_appimage.clone();
            let cleanup_state = Arc::clone(state);
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                cleanup_state.kill_all_child_groups_sync();
                let _ = std::process::Command::new(&relaunch_path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                if let Some(handle) = app_handle {
                    handle.exit(0);
                }
                std::process::exit(0);
            });

            Ok(UpdateInstallResult {
                installed_version: latest_version,
                install_mode: mode.as_str().to_string(),
                restarting: true,
                message: "AppImage updated successfully. Restarting application...".to_string(),
                downloaded_path: Some(current_appimage.display().to_string()),
            })
        }

        InstallMode::WindowsInstaller => {
            let asset = asset.ok_or_else(|| {
                "No Windows installer (.exe / .msi) found in the latest GitHub release.".to_string()
            })?;
            let name = sanitize_asset_file_name(&asset.name)?;
            emit_progress(state, "downloading", Some(0), 0, Some(asset.size), "Downloading update...").await;
            let dest = fetch(asset, private_updates_dir()?, name, false).await?;

            emit_progress(
                state,
                "installing",
                Some(100),
                asset.size,
                Some(asset.size),
                "Launching Windows installer...",
            )
            .await;

            let installer_path = dest.clone();
            let cleanup_state = Arc::clone(state);
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                cleanup_state.kill_all_child_groups_sync();
                if installer_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("msi"))
                {
                    let _ = std::process::Command::new("msiexec")
                        .arg("/i")
                        .arg(&installer_path)
                        .spawn();
                } else {
                    let _ = std::process::Command::new(&installer_path).spawn();
                }
                if let Some(handle) = app_handle {
                    handle.exit(0);
                }
                std::process::exit(0);
            });

            Ok(UpdateInstallResult {
                installed_version: latest_version,
                install_mode: mode.as_str().to_string(),
                restarting: true,
                message: "Installer downloaded and launched. Closing current instance...".to_string(),
                downloaded_path: Some(dest.display().to_string()),
            })
        }

        InstallMode::LinuxDeb => {
            let asset = asset
                .ok_or_else(|| "No Linux package (.deb) found in the latest GitHub release.".to_string())?;
            let name = sanitize_asset_file_name(&asset.name)?;
            // Relaunch the exact binary that is running now, not whatever
            // `colab-dashboard` happens to resolve to on PATH.
            let relaunch_path = std::env::current_exe()
                .map_err(|e| format!("Cannot determine the running executable: {e}"))?;
            emit_progress(state, "downloading", Some(0), 0, Some(asset.size), "Downloading update...").await;
            let dest = fetch(asset, private_updates_dir()?, name, false).await?;

            emit_progress(
                state,
                "installing",
                Some(100),
                asset.size,
                Some(asset.size),
                "Installing .deb package (authentication may be requested)...",
            )
            .await;

            let status = tokio::process::Command::new("pkexec")
                .arg("apt-get")
                .arg("install")
                .arg("-y")
                .arg(&dest)
                .status()
                .await
                .map_err(|e| format!("Failed launching pkexec to install .deb: {e}"))?;

            if !status.success() {
                return Err(format!(
                    "Package installation failed (exit code {:?}). Package is saved at {}",
                    status.code(),
                    dest.display()
                ));
            }

            emit_progress(
                state,
                "restarting",
                Some(100),
                asset.size,
                Some(asset.size),
                format!("Updated to v{latest_version}. Restarting..."),
            )
            .await;

            let cleanup_state = Arc::clone(state);
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                cleanup_state.kill_all_child_groups_sync();
                let _ = std::process::Command::new(&relaunch_path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                if let Some(handle) = app_handle {
                    handle.exit(0);
                }
                std::process::exit(0);
            });

            Ok(UpdateInstallResult {
                installed_version: latest_version,
                install_mode: mode.as_str().to_string(),
                restarting: true,
                message: "Package installed successfully. Restarting application...".to_string(),
                downloaded_path: Some(dest.display().to_string()),
            })
        }

        InstallMode::SourceCheckout(repo_root) => {
            emit_progress(
                state,
                "downloading",
                Some(15),
                0,
                None,
                "Fetching latest release from GitHub...",
            )
            .await;

            let status_out = tokio::process::Command::new("git")
                .args(["status", "--porcelain"])
                .current_dir(repo_root)
                .output()
                .await
                .map_err(|e| format!("Failed running git status: {e}"))?;
            if !String::from_utf8_lossy(&status_out.stdout).trim().is_empty() {
                return Err(format!(
                    "Local repository at {} has uncommitted changes. Commit or stash changes before self-updating, or download v{latest_version} manually from GitHub Releases.",
                    repo_root.display()
                ));
            }

            let fetch = tokio::process::Command::new("git")
                .args(["fetch", "origin", "--tags"])
                .current_dir(repo_root)
                .output()
                .await
                .map_err(|e| format!("Failed running git fetch: {e}"))?;
            if !fetch.status.success() {
                return Err(format!(
                    "git fetch failed: {}",
                    String::from_utf8_lossy(&fetch.stderr).trim()
                ));
            }

            let pull = tokio::process::Command::new("git")
                .args(["pull", "--ff-only"])
                .current_dir(repo_root)
                .output()
                .await
                .map_err(|e| format!("Failed running git pull: {e}"))?;
            if !pull.status.success() {
                return Err(format!(
                    "git pull --ff-only failed: {}",
                    String::from_utf8_lossy(&pull.stderr).trim()
                ));
            }

            emit_progress(
                state,
                "installing",
                Some(55),
                0,
                None,
                "Rebuilding application via scripts/setup.sh...",
            )
            .await;

            let setup_script = repo_root.join("scripts").join("setup.sh");
            let build = tokio::process::Command::new(&setup_script)
                .current_dir(repo_root)
                .output()
                .await
                .map_err(|e| format!("Failed running scripts/setup.sh: {e}"))?;
            if !build.status.success() {
                return Err(format!(
                    "Build failed during self-update: {}",
                    String::from_utf8_lossy(&build.stderr).trim()
                ));
            }

            emit_progress(
                state,
                "restarting",
                Some(100),
                0,
                None,
                format!("Rebuilt v{latest_version}. Restarting..."),
            )
            .await;

            let bin_path = repo_root
                .join("src-tauri")
                .join("target")
                .join("release")
                .join("colab-dashboard");
            let cleanup_state = Arc::clone(state);
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                cleanup_state.kill_all_child_groups_sync();
                let _ = std::process::Command::new(&bin_path)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                if let Some(handle) = app_handle {
                    handle.exit(0);
                }
                std::process::exit(0);
            });

            Ok(UpdateInstallResult {
                installed_version: latest_version,
                install_mode: mode.as_str().to_string(),
                restarting: true,
                message: "Source checkout updated and rebuilt. Restarting...".to_string(),
                downloaded_path: None,
            })
        }


        InstallMode::Manual => {
            let Some(asset) = asset else {
                return Err(format!(
                    "No downloadable release asset matched this platform. Open {} to update manually.",
                    info.release_url
                        .as_deref()
                        .unwrap_or("https://github.com/mbilalbenli/colab-dashboard/releases")
                ));
            };
            let name = sanitize_asset_file_name(&asset.name)?;
            emit_progress(state, "downloading", Some(0), 0, Some(asset.size), "Downloading update...").await;
            let dest = fetch(asset, private_updates_dir()?, name, false).await?;
            emit_progress(
                state,
                "completed",
                Some(100),
                asset.size,
                Some(asset.size),
                format!("Downloaded v{latest_version} to {}", dest.display()),
            )
            .await;
            Ok(UpdateInstallResult {
                installed_version: latest_version,
                install_mode: mode.as_str().to_string(),
                restarting: false,
                message: format!(
                    "Verified update package downloaded to {}. Please install it manually.",
                    dest.display()
                ),
                downloaded_path: Some(dest.display().to_string()),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Updater integrity errors keep their UI error codes (see `crate::errors`), so rewording
    /// one of these messages cannot silently turn it into `UNKNOWN`.
    #[test]
    fn integrity_errors_carry_stable_error_codes() {
        use crate::errors::{CommandError, ErrorCode};
        let code = |r: Result<(), String>| CommandError::from(r.unwrap_err()).code;
        assert_eq!(
            code(parse_checksum_file("", "a.AppImage").map(|_| ())),
            ErrorCode::UpdateUnverified
        );
        assert_eq!(
            code(parse_checksum_file("zz  a.AppImage\n", "a.AppImage").map(|_| ())),
            ErrorCode::UpdateUnverified
        );
        let key = [7u8; 32];
        assert_eq!(code(verify_ed25519(&key, b"m", b"short")), ErrorCode::UpdateUnverified);
        assert_eq!(
            code(verify_ed25519(&key, b"m", &[0u8; 64])),
            ErrorCode::UpdateVerificationFailed
        );
        assert_eq!(
            code(ensure_asset_matches_tag("colab-dashboard_0.1.0_amd64.AppImage", "v0.2.0")),
            ErrorCode::UpdateVerificationFailed
        );
    }

    fn asset(name: &str, url: &str, size: u64, digest: Option<&str>) -> GitHubAsset {
        GitHubAsset {
            name: name.to_string(),
            browser_download_url: url.to_string(),
            size,
            digest: digest.map(str::to_string),
        }
    }

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.0", "1.0.0"));
        assert!(is_newer_version("0.2.0-rc.1", "v0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.2.0", "v0.2.0-rc.1"));
    }

    // Intended behaviour change: an unparseable tag used to count as "newer"
    // whenever it differed from the current version.
    #[test]
    fn unparseable_or_older_tag_is_never_an_update() {
        assert!(!is_newer_version("0.2.5", "nightly"));
        assert!(!is_newer_version("0.2.5", "../../evil"));
        assert!(!is_newer_version("0.2.5", "v0.2.4"));
        assert!(!is_newer_version("0.2.5", ""));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn asset_selection_matches_install_mode() {
        let assets = vec![
            asset("Colab-Dashboard_0.2.0_amd64.AppImage", "https://example.com/appimage", 100, None),
            asset("colab-dashboard_0.2.0_amd64.deb", "https://example.com/deb", 200, None),
            asset("Colab-Dashboard_0.2.0_x64-setup.exe", "https://example.com/exe", 300, None),
        ];

        let appimage = select_release_asset(
            &assets,
            &InstallMode::AppImage(PathBuf::from("/tmp/app.AppImage")),
        );
        assert_eq!(appimage.map(|a| a.name.as_str()), Some("Colab-Dashboard_0.2.0_amd64.AppImage"));

        let deb = select_release_asset(&assets, &InstallMode::LinuxDeb);
        assert_eq!(deb.map(|a| a.name.as_str()), Some("colab-dashboard_0.2.0_amd64.deb"));

        let win = select_release_asset(&assets, &InstallMode::WindowsInstaller);
        assert_eq!(win.map(|a| a.name.as_str()), Some("Colab-Dashboard_0.2.0_x64-setup.exe"));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn wrong_arch_asset_is_never_selected() {
        let assets = vec![asset(
            "Colab-Dashboard_0.3.0_aarch64.AppImage",
            "https://github.com/x/y/releases/download/v0.3.0/a",
            1,
            None,
        )];
        assert!(select_release_asset(&assets, &InstallMode::AppImage(PathBuf::from("/tmp/a.AppImage"))).is_none());
    }

    #[test]
    fn asset_file_names_are_reduced_to_safe_basenames() {
        assert!(sanitize_asset_file_name("Colab-Dashboard_0.2.0_amd64.AppImage").is_ok());
        assert!(sanitize_asset_file_name("Colab Dashboard_0.2.0_x64-setup.exe").is_err());
        for bad in [
            "", ".", "..", "../x.deb", "/etc/passwd", "a/b.deb", "a\\b.exe", "..\\x.exe",
            "C:evil.exe", ".hidden.deb", "x\0.deb", "x\n.deb",
        ] {
            assert!(sanitize_asset_file_name(bad).is_err(), "{bad:?} accepted");
        }
        assert!(sanitize_asset_file_name(&"a".repeat(201)).is_err());
    }

    #[test]
    fn url_policy_only_allows_https_github_hosts_by_default() {
        let p = UrlPolicy::for_api_base(DEFAULT_GITHUB_API_BASE);
        assert!(p.check("https://github.com/o/r/releases/download/v1/a.deb").is_ok());
        assert!(p.check("https://api.github.com/repos/o/r").is_ok());
        assert!(p.check("https://release-assets.githubusercontent.com/x").is_ok());
        assert!(p.check("https://objects.githubusercontent.com/x").is_ok());
        for bad in [
            "http://github.com/o/r/a.deb",
            "https://evil.example/a.deb",
            "https://github.com.evil.example/a.deb",
            "https://evilgithubusercontent.com/a.deb",
            "https://githubusercontent.com/a.deb",
            "https://user:pw@github.com/a.deb",
            "file:///etc/passwd",
            "http://127.0.0.1:8080/a.deb",
            "not a url",
        ] {
            assert!(p.check(bad).is_err(), "{bad} allowed");
        }
    }

    #[test]
    fn url_policy_api_base_override_adds_only_its_own_origin() {
        let p = UrlPolicy::for_api_base("http://127.0.0.1:4567");
        assert!(p.check("http://127.0.0.1:4567/pkg").is_ok());
        assert!(p.check("http://127.0.0.1:4568/pkg").is_err());
        assert!(p.check("http://127.0.0.2:4567/pkg").is_err());
        assert!(p.check("https://github.com/x").is_ok());

        // Plain HTTP to a non-loopback host is never trusted.
        let p = UrlPolicy::for_api_base("http://mirror.example");
        assert!(p.check("http://mirror.example/pkg").is_err());

        let p = UrlPolicy::for_api_base("https://ghe.example.com/api/v3");
        assert!(p.check("https://ghe.example.com/pkg").is_ok());
        assert!(p.check("http://ghe.example.com/pkg").is_err());
    }

    #[test]
    fn checksum_file_parsing() {
        let h = "c0110fc0be424c1bcfb6e54b9ec837eaa93ed3739399e18b3667fedd67968f41";
        let expected = parse_sha256_hex(h).unwrap();
        assert_eq!(parse_checksum_file(&format!("{h}  a.AppImage\n"), "a.AppImage").unwrap(), expected);
        assert_eq!(parse_checksum_file(&format!("{h} *a.AppImage\n"), "a.AppImage").unwrap(), expected);
        assert_eq!(parse_checksum_file(&format!("{h}\n"), "a.AppImage").unwrap(), expected);
        assert_eq!(parse_checksum_file(&h.to_uppercase(), "a.AppImage").unwrap(), expected);
        let sums = format!("{}  b.deb\n{h}  a.AppImage\n", "0".repeat(64));
        assert_eq!(parse_checksum_file(&sums, "a.AppImage").unwrap(), expected);
        // GitHub renames "Colab Dashboard_x" to "Colab.Dashboard_x" on upload.
        assert_eq!(
            parse_checksum_file(&format!("{h}  Colab Dashboard_0.3.0_amd64.AppImage\n"), "Colab.Dashboard_0.3.0_amd64.AppImage")
                .unwrap(),
            expected
        );
        // An entry for a different file never vouches for this one.
        assert!(parse_checksum_file(&format!("{h}  other.AppImage\n"), "a.AppImage").is_err());
        assert!(parse_checksum_file("zz  a.AppImage", "a.AppImage").is_err());
        assert!(parse_checksum_file("", "a.AppImage").is_err());

        assert_eq!(parse_github_digest(Some(&format!("sha256:{h}"))), Some(expected));
        assert_eq!(parse_github_digest(Some(&format!("sha512:{h}"))), None);
        assert_eq!(parse_github_digest(None), None);
    }

    // Test vector produced with the exact openssl commands documented in
    // scripts/release-checksums.sh (Ed25519, `pkeyutl -sign -rawin`).
    const VEC_PUBKEY_B64: &str = "Obwhbw6S4tGiPNpo5y1Jv152yOcTY+XLMP7Wp3WRjGo=";
    const VEC_SIG_B64: &str =
        "hHWaaj2jj7jElIsHHb6mESITrQpZv8wfx6l34ARTDSy7bkURGb29K53sl08P9Zga6iITNQ9OXQ/QJtjFmZxnCg==";
    const VEC_ASSET: &str = "Colab-Dashboard_0.3.0_amd64.AppImage";
    const VEC_PAYLOAD: &[u8] = b"Colab-Dashboard_0.3.0_amd64.AppImage payload";
    const VEC_SHA_FILE: &str =
        "c0110fc0be424c1bcfb6e54b9ec837eaa93ed3739399e18b3667fedd67968f41  Colab-Dashboard_0.3.0_amd64.AppImage\n";

    fn vec_sig_raw() -> Vec<u8> {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(VEC_SIG_B64).unwrap()
    }

    #[test]
    fn ed25519_signature_matches_openssl_vector() {
        let pk = decode_public_key(VEC_PUBKEY_B64).unwrap();
        verify_ed25519(&pk, VEC_SHA_FILE.as_bytes(), &vec_sig_raw()).unwrap();
        verify_ed25519(&pk, VEC_SHA_FILE.as_bytes(), VEC_SIG_B64.as_bytes()).unwrap();
        let tampered = VEC_SHA_FILE.replace("c0110", "c0111");
        assert!(verify_ed25519(&pk, tampered.as_bytes(), &vec_sig_raw()).is_err());
        assert!(verify_ed25519(&pk, VEC_SHA_FILE.as_bytes(), b"short").is_err());
        assert!(decode_public_key("AAAA").is_err());
        assert!(decode_public_key("!!").is_err());
    }

    // ---- local mock release server -------------------------------------

    enum Reply {
        Body(Vec<u8>),
        Redirect(String),
    }

    async fn serve(routes: Vec<(String, Reply)>) -> String {
        use axum::{
            extract::State,
            http::{header, StatusCode, Uri},
            response::{IntoResponse, Response},
            Router,
        };
        let map: Arc<HashMap<String, Reply>> =
            Arc::new(routes.into_iter().collect());
        async fn handler(State(map): State<Arc<HashMap<String, Reply>>>, uri: Uri) -> Response {
            match map.get(uri.path()) {
                Some(Reply::Body(b)) => b.clone().into_response(),
                Some(Reply::Redirect(to)) => {
                    (StatusCode::FOUND, [(header::LOCATION, to.clone())]).into_response()
                }
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
        let app = Router::new().fallback(handler).with_state(map);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn temp_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("cd-updater-test-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn no_progress() -> impl Fn(u64, Option<u64>) + Send + Sync {
        |_, _| {}
    }

    fn sha(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    fn dir_entries(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[tokio::test]
    async fn verified_download_writes_owner_only_file_atomically() {
        let base = serve(vec![("/pkg".to_string(), Reply::Body(VEC_PAYLOAD.to_vec()))]).await;
        let policy = UrlPolicy::for_api_base(&base);
        let client = build_http_client(&policy, 10).unwrap();
        let dir = temp_dir();
        let url = format!("{base}/pkg");
        let req = VerifiedDownload {
            url: &url,
            expected_sha256: sha(VEC_PAYLOAD),
            expected_size: Some(VEC_PAYLOAD.len() as u64),
            max_bytes: 1024,
            executable: false,
        };
        let path = download_verified(&client, &policy, &req, &dir, "a.deb", &no_progress()).await.unwrap();
        assert_eq!(path, dir.join("a.deb"));
        assert_eq!(std::fs::read(&path).unwrap(), VEC_PAYLOAD);
        assert_eq!(dir_entries(&dir), vec!["a.deb".to_string()]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tampered_download_is_rejected_and_existing_file_untouched() {
        let base = serve(vec![("/pkg".to_string(), Reply::Body(b"tampered bytes".to_vec()))]).await;
        let policy = UrlPolicy::for_api_base(&base);
        let client = build_http_client(&policy, 10).unwrap();
        let dir = temp_dir();
        std::fs::write(dir.join("app.AppImage"), b"current working build").unwrap();
        let url = format!("{base}/pkg");
        let req = VerifiedDownload {
            url: &url,
            expected_sha256: sha(VEC_PAYLOAD),
            expected_size: None,
            max_bytes: 1024,
            executable: true,
        };
        let err = download_verified(&client, &policy, &req, &dir, "app.AppImage", &no_progress())
            .await
            .unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        assert_eq!(std::fs::read(dir.join("app.AppImage")).unwrap(), b"current working build");
        assert_eq!(dir_entries(&dir), vec!["app.AppImage".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn executable_flag_is_applied_after_verification() {
        use std::os::unix::fs::PermissionsExt;
        let base = serve(vec![("/pkg".to_string(), Reply::Body(VEC_PAYLOAD.to_vec()))]).await;
        let policy = UrlPolicy::for_api_base(&base);
        let client = build_http_client(&policy, 10).unwrap();
        let dir = temp_dir();
        let url = format!("{base}/pkg");
        let req = VerifiedDownload {
            url: &url,
            expected_sha256: sha(VEC_PAYLOAD),
            expected_size: None,
            max_bytes: 1024,
            executable: true,
        };
        let path = download_verified(&client, &policy, &req, &dir, "a.AppImage", &no_progress()).await.unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn download_refuses_untrusted_urls_redirects_and_oversize() {
        let base = serve(vec![
            ("/pkg".to_string(), Reply::Body(VEC_PAYLOAD.to_vec())),
            ("/same-origin".to_string(), Reply::Redirect("/pkg".to_string())),
            ("/evil".to_string(), Reply::Redirect("http://127.0.0.2:9/pkg".to_string())),
        ])
        .await;
        let policy = UrlPolicy::for_api_base(&base);
        let client = build_http_client(&policy, 10).unwrap();
        let dir = temp_dir();
        let mk = |url: String, max: u64| (url, max);
        let cases = [
            (mk(format!("{base}/evil"), 1024), "redirect"),
            (mk(format!("{base}/pkg"), 4), "larger"),
        ];
        for ((url, max), needle) in cases {
            let req = VerifiedDownload {
                url: &url,
                expected_sha256: sha(VEC_PAYLOAD),
                expected_size: None,
                max_bytes: max,
                executable: false,
            };
            let err = download_verified(&client, &policy, &req, &dir, "a.deb", &no_progress())
                .await
                .unwrap_err();
            assert!(err.contains(needle), "{url}: {err}");
        }

        // A same-origin redirect is followed.
        let url = format!("{base}/same-origin");
        let req = VerifiedDownload {
            url: &url,
            expected_sha256: sha(VEC_PAYLOAD),
            expected_size: None,
            max_bytes: 1024,
            executable: false,
        };
        download_verified(&client, &policy, &req, &dir, "ok.deb", &no_progress()).await.unwrap();

        // Under the default policy a loopback HTTP URL is refused before any request.
        let strict = UrlPolicy::default();
        let url = format!("{base}/pkg");
        let req = VerifiedDownload { url: &url, ..req };
        let err = download_verified(&client, &strict, &req, &dir, "b.deb", &no_progress())
            .await
            .unwrap_err();
        assert!(err.contains("untrusted"), "{err}");

        // A local AppImage name with spaces is a valid target.
        download_verified(&client, &policy, &req, &dir, "Colab Dashboard.AppImage", &no_progress())
            .await
            .unwrap();
        std::fs::remove_file(dir.join("Colab Dashboard.AppImage")).unwrap();

        // Unsafe target names are refused.
        for bad in ["../escape.deb", "/tmp/abs.deb", "a/b.deb", "..", ""] {
            let err = download_verified(&client, &policy, &req, &dir, bad, &no_progress())
                .await
                .unwrap_err();
            assert!(err.contains("unsafe file name"), "{bad:?}: {err}");
        }

        assert_eq!(dir_entries(&dir), vec!["ok.deb".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn release_assets(base: &str, extra: &[&str], digest: Option<String>) -> Vec<GitHubAsset> {
        let mut v = vec![GitHubAsset {
            name: VEC_ASSET.to_string(),
            browser_download_url: format!("{base}/pkg"),
            size: VEC_PAYLOAD.len() as u64,
            digest,
        }];
        for name in extra {
            v.push(asset(name, &format!("{base}/{name}"), 1, None));
        }
        v
    }

    #[tokio::test]
    async fn checksum_resolution_prefers_files_and_fails_closed() {
        let wrong = format!("{}  {VEC_ASSET}\n", "0".repeat(64));
        let sidecar = format!("{VEC_ASSET}.sha256");
        let sidecar_sig = format!("{VEC_ASSET}.sha256.sig");
        let base = serve(vec![
            ("/pkg".to_string(), Reply::Body(VEC_PAYLOAD.to_vec())),
            (format!("/{sidecar}"), Reply::Body(VEC_SHA_FILE.as_bytes().to_vec())),
            (format!("/{sidecar_sig}"), Reply::Body(vec_sig_raw())),
            ("/SHA256SUMS".to_string(), Reply::Body(wrong.into_bytes())),
            ("/SHA256SUMS.sig".to_string(), Reply::Body(vec![0u8; 64])),
        ])
        .await;
        let policy = UrlPolicy::for_api_base(&base);
        let client = build_http_client(&policy, 10).unwrap();
        let good = sha(VEC_PAYLOAD);
        let good_digest = Some(format!("sha256:{}", hex_lower(&good)));
        let pk = decode_public_key(VEC_PUBKEY_B64).unwrap();

        // Sidecar file wins, and agrees with GitHub's digest.
        let assets = release_assets(&base, &[&sidecar], good_digest.clone());
        assert_eq!(resolve_expected_sha256(&client, &policy, &assets, &assets[0], None).await.unwrap(), good);

        // Only GitHub's digest available: accepted without a signing key.
        let assets = release_assets(&base, &[], good_digest.clone());
        assert_eq!(resolve_expected_sha256(&client, &policy, &assets, &assets[0], None).await.unwrap(), good);

        // Nothing to verify against: fail closed.
        let assets = release_assets(&base, &[], None);
        let err = resolve_expected_sha256(&client, &policy, &assets, &assets[0], None).await.unwrap_err();
        assert!(err.contains("refusing"), "{err}");

        // Checksum file disagrees with GitHub's digest: refuse.
        let assets = release_assets(&base, &["SHA256SUMS"], good_digest.clone());
        let err = resolve_expected_sha256(&client, &policy, &assets, &assets[0], None).await.unwrap_err();
        assert!(err.contains("mismatch"), "{err}");

        // With a signing key: valid signature over the sidecar accepted.
        let assets = release_assets(&base, &[&sidecar, &sidecar_sig], None);
        assert_eq!(
            resolve_expected_sha256(&client, &policy, &assets, &assets[0], Some(&pk)).await.unwrap(),
            good
        );

        // With a signing key: missing signature, bad signature, digest-only all refused.
        for extra in [vec![sidecar.as_str()], vec!["SHA256SUMS", "SHA256SUMS.sig"], vec![]] {
            let assets = release_assets(&base, &extra, good_digest.clone());
            let res = resolve_expected_sha256(&client, &policy, &assets, &assets[0], Some(&pk)).await;
            assert!(res.is_err(), "{extra:?} accepted with signing key");
        }
    }

    #[tokio::test]
    async fn fetch_verified_asset_end_to_end() {
        let sidecar = format!("{VEC_ASSET}.sha256");
        let base = serve(vec![
            ("/pkg".to_string(), Reply::Body(VEC_PAYLOAD.to_vec())),
            (format!("/{sidecar}"), Reply::Body(VEC_SHA_FILE.as_bytes().to_vec())),
        ])
        .await;
        let policy = UrlPolicy::for_api_base(&base);
        let client = build_http_client(&policy, 10).unwrap();
        let dir = temp_dir();
        let assets = release_assets(&base, &[&sidecar], None);
        let path = fetch_verified_asset(
            &client,
            &policy,
            &assets,
            &assets[0],
            None,
            &DownloadTarget { dir: dir.clone(), file_name: VEC_ASSET.to_string(), executable: false },
            &no_progress(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(path).unwrap(), VEC_PAYLOAD);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn asset_must_carry_the_release_version() {
        assert!(ensure_asset_matches_tag("Colab.Dashboard_0.2.5_amd64.AppImage", "v0.2.5").is_ok());
        assert!(ensure_asset_matches_tag("Colab.Dashboard_0.3.0-rc.1_x64-setup.exe", "v0.3.0-rc.1").is_ok());
        // Old package replayed under a newer tag.
        assert!(ensure_asset_matches_tag("Colab.Dashboard_0.2.5_amd64.AppImage", "v0.3.0").is_err());
        // Prefix/suffix lookalikes do not count.
        assert!(ensure_asset_matches_tag("Colab.Dashboard_10.2.5_amd64.AppImage", "v0.2.5").is_err());
        assert!(ensure_asset_matches_tag("Colab.Dashboard_0.2.50_amd64.AppImage", "v0.2.5").is_err());
        assert!(ensure_asset_matches_tag("Colab.Dashboard_0.2.5.1_amd64.AppImage", "v0.2.5").is_err());
        assert!(ensure_asset_matches_tag("anything.AppImage", "").is_err());
    }

    #[tokio::test]
    async fn release_api_is_subject_to_the_url_policy() {
        let release = r#"{"tag_name":"v9.9.9","assets":[]}"#;
        let base = serve(vec![(
            "/repos/o/r/releases/latest".to_string(),
            Reply::Body(release.as_bytes().to_vec()),
        )])
        .await;
        let policy = UrlPolicy::for_api_base(&base);
        let client = build_http_client(&policy, 10).unwrap();
        let rel = fetch_latest_release(&client, &policy, &base, "o/r").await.unwrap().unwrap();
        assert_eq!(rel.tag_name, "v9.9.9");

        // Plain HTTP to a non-loopback API base is refused before any request.
        let insecure = UrlPolicy::for_api_base("http://mirror.example");
        let err = fetch_latest_release(&client, &insecure, "http://mirror.example", "o/r")
            .await
            .unwrap_err();
        assert!(err.contains("untrusted"), "{err}");
        // Same for the loopback server when the policy does not include it.
        let err = fetch_latest_release(&client, &UrlPolicy::default(), &base, "o/r").await.unwrap_err();
        assert!(err.contains("untrusted"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir();
        let dir = root.join("nested").join("updates");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        ensure_private_dir(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);

        // A symlink in place of the directory is refused.
        let link = root.join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
