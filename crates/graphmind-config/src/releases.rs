//! The latest graphmind release on GitHub, and the cache that keeps commands from asking for it
//! more than once a day (`~/.graphmind/update-check.json`, shared by the CLI and the MCP server).

use crate::{paths, write_atomic};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const GITHUB_REPO: &str = "aouicher/graphmind";
const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/aouicher/graphmind/releases/latest";
const CHECK_INTERVAL_SECS: u64 = 86_400;

/// Where the latest release's assets download from.
pub const LATEST_DOWNLOAD_URL: &str = "https://github.com/aouicher/graphmind/releases/latest/download";

/// The curl options for a release download: https only, including after redirects, and TLS 1.2
/// or newer.
pub const HTTPS_ONLY: &[&str] = &["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"];

/// Where release `v{version}`'s assets download from.
pub fn release_download_url(version: &str) -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/download/v{version}")
}

/// Downloads `{release_url}/{asset}` to `dest` with curl (plus `extra_curl_args`) and checks it
/// against the SHA-256 that `{release_url}/SHA256SUMS` lists for `asset`. SHA256SUMS is fetched
/// first: if `latest` moves to a new release before the asset is downloaded, the asset doesn't
/// match it and this fails. On failure `dest` may hold the unverified download; the caller removes it.
pub fn download_verified_asset(release_url: &str, asset: &str, dest: &Path, extra_curl_args: &[&str]) -> Result<(), String> {
    let sums_url = format!("{release_url}/SHA256SUMS");
    let sums = Command::new("curl")
        .arg("-fsSL")
        .args(extra_curl_args)
        .arg(&sums_url)
        .output()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !sums.status.success() {
        return Err(format!("Failed to download {sums_url}"));
    }

    let asset_url = format!("{release_url}/{asset}");
    let status = Command::new("curl")
        .arg("-fsSL")
        .args(extra_curl_args)
        .arg("-o")
        .arg(dest)
        .arg(&asset_url)
        .status()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !status.success() {
        return Err(format!("Failed to download {asset_url}"));
    }

    let expected = expected_sha256(&String::from_utf8_lossy(&sums.stdout), asset)?;
    let actual = sha256_file(dest)?;
    if actual == expected {
        Ok(())
    } else {
        Err(format!("Checksum mismatch for {asset}: expected {expected}, got {actual}"))
    }
}

/// The SHA-256 that `sums`, a `SHA256SUMS` file in `sha256sum` format, lists for `asset`, in
/// lowercase hex. Fails on a malformed line, on a name listed twice, and when `asset` isn't listed.
fn expected_sha256(sums: &str, asset: &str) -> Result<String, String> {
    let mut names = HashSet::new();
    let mut expected = None;
    for line in sums.lines().filter(|line| !line.is_empty()) {
        let (hash, name) = line
            .split_once("  ")
            .or_else(|| line.split_once(" *"))
            .filter(|(hash, name)| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty())
            .ok_or_else(|| format!("Malformed line in the release's SHA256SUMS: {line:?}"))?;
        if !names.insert(name) {
            return Err(format!("{name} is listed twice in the release's SHA256SUMS"));
        }
        if name == asset {
            expected = Some(hash.to_ascii_lowercase());
        }
    }
    expected.ok_or_else(|| format!("{asset} is not listed in the release's SHA256SUMS"))
}

/// The SHA-256 of the file at `path`, in lowercase hex.
fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// The latest release's version without its `v` (`0.3.6`), asked of GitHub now.
pub fn fetch_latest_version(timeout_secs: u64) -> Result<String, String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", &timeout_secs.to_string()])
        .args(["-H", "Accept: application/vnd.github+json", LATEST_RELEASE_URL])
        .output()
        .map_err(|e| format!("Failed to check for updates: {e}"))?;
    if !output.status.success() {
        return Err("Failed to fetch latest release info".to_string());
    }
    parse_latest_version(&output.stdout).ok_or_else(|| "Could not parse release tag".to_string())
}

/// The latest release's version, asked of GitHub at most once a day. A failed check counts too,
/// so an offline machine waits for the timeout once a day, not on every command.
pub fn check_latest_version(timeout_secs: u64) -> Option<String> {
    let now = now_secs();
    if let Some(check) = read_check().filter(|check| check.is_recent(now)) {
        return check.version();
    }
    // Recorded before asking, so a check that fails or hangs isn't retried by the next command.
    write_check(&LastCheck { fetched_at: now, latest_version: String::new() });
    let latest = fetch_latest_version(timeout_secs).ok()?;
    write_check(&LastCheck { fetched_at: now, latest_version: latest.clone() });
    Some(latest)
}

/// The latest release's version found by the last check, if it is less than a day old and
/// succeeded. Never asks GitHub.
pub fn last_known_latest_version() -> Option<String> {
    read_check().filter(|check| check.is_recent(now_secs()))?.version()
}

/// The last check, as stored: `latest_version` is empty when it failed.
#[derive(Serialize, Deserialize)]
struct LastCheck {
    fetched_at: u64,
    latest_version: String,
}

impl LastCheck {
    fn is_recent(&self, now: u64) -> bool {
        now.saturating_sub(self.fetched_at) < CHECK_INTERVAL_SECS
    }

    fn version(self) -> Option<String> {
        (!self.latest_version.is_empty()).then_some(self.latest_version)
    }
}

fn parse_latest_version(body: &[u8]) -> Option<String> {
    let release: serde_json::Value = serde_json::from_slice(body).ok()?;
    let version = release.get("tag_name")?.as_str()?.trim_start_matches('v');
    (!version.is_empty()).then(|| version.to_string())
}

fn check_path() -> PathBuf {
    paths::graphmind_dir().join("update-check.json")
}

fn read_check() -> Option<LastCheck> {
    serde_json::from_str(&std::fs::read_to_string(check_path()).ok()?).ok()
}

/// Replaced, never truncated: every interactive command and the MCP server read it.
fn write_check(check: &LastCheck) {
    if let Ok(json) = serde_json::to_string(check) {
        write_atomic(&check_path(), json.as_bytes()).ok();
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_the_tag_without_its_v() {
        assert_eq!(parse_latest_version(br#"{"tag_name":"v0.3.6","name":"v0.3.6"}"#).as_deref(), Some("0.3.6"));
        assert_eq!(parse_latest_version(br#"{"tag_name":"1.0.0"}"#).as_deref(), Some("1.0.0"));
    }

    #[test]
    fn a_body_without_a_tag_has_no_version() {
        for body in [&br#"{"message":"API rate limit exceeded"}"#[..], br#"{"tag_name":""}"#, br#"{"tag_name":"v"}"#, b"<html>", b""] {
            assert_eq!(parse_latest_version(body), None, "{}", String::from_utf8_lossy(body));
        }
    }

    #[test]
    fn a_check_is_recent_for_a_day_and_a_failed_one_has_no_version() {
        let check = |fetched_at, latest_version: &str| LastCheck { fetched_at, latest_version: latest_version.to_string() };
        let now = 1_000_000;
        assert!(check(now - 10, "0.3.6").is_recent(now));
        assert!(!check(now - CHECK_INTERVAL_SECS, "0.3.6").is_recent(now));
        // A check dated in the future (the clock was set back) counts as recent, without overflow.
        assert!(check(now + 10, "0.3.6").is_recent(now));
        assert_eq!(check(now, "0.3.6").version().as_deref(), Some("0.3.6"));
        assert_eq!(check(now, "").version(), None);
    }

    #[test]
    fn expected_sha256_reads_sha256sum_lines() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let sums = format!("{a}  graphmind-cli-macos-x64\r\n{b} *graphmind-cli-windows-x64.exe\r\n");
        assert_eq!(expected_sha256(&sums, "graphmind-cli-macos-x64").unwrap(), a);
        assert_eq!(expected_sha256(&sums, "graphmind-cli-windows-x64.exe").unwrap(), b.to_lowercase());
        for unlisted in ["graphmind-cli-macos", "graphmind-cli-windows-x64", "graphmind-cli-macos-x64.exe"] {
            assert!(expected_sha256(&sums, unlisted).unwrap_err().contains("not listed"), "{unlisted}");
        }

        let duplicate = format!("{a}  x\n{b}  x\n");
        assert!(expected_sha256(&duplicate, "x").unwrap_err().contains("listed twice"));
        for malformed in [format!("{a} x"), format!("{}  x", &a[1..]), format!("{}g  x", &a[1..]), format!("{a}  ")] {
            assert!(expected_sha256(&malformed, "x").unwrap_err().starts_with("Malformed"), "{malformed}");
        }
    }

    const ASSET: &str = "graphmind-cli-test";

    /// A release in `dir/release` as a `file://` URL, holding `ASSET` and, when `sums` is given, a
    /// `SHA256SUMS` that it makes from the asset's SHA-256.
    fn release(dir: &Path, sums: Option<fn(&str) -> String>) -> String {
        let release = dir.join("release");
        std::fs::create_dir_all(&release).unwrap();
        std::fs::write(release.join(ASSET), "the asset").unwrap();
        if let Some(sums) = sums {
            let hash = sha256_file(&release.join(ASSET)).unwrap();
            std::fs::write(release.join("SHA256SUMS"), sums(&hash)).unwrap();
        }
        format!("file://{}", release.display())
    }

    #[test]
    fn an_asset_that_sha256sums_lists_is_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("dest");
        let url = release(dir.path(), Some(|hash| format!("{hash}  other-asset\n{hash}  {ASSET}\n")));

        download_verified_asset(&url, ASSET, &dest, &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "the asset");
    }

    #[test]
    fn an_asset_that_does_not_match_sha256sums_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let url = release(dir.path(), Some(|_| format!("{}  {ASSET}\n", "0".repeat(64))));

        let err = download_verified_asset(&url, ASSET, &dir.path().join("dest"), &[]).unwrap_err();
        assert!(err.starts_with(&format!("Checksum mismatch for {ASSET}: expected 000")), "{err}");
    }

    #[test]
    fn an_asset_that_sha256sums_does_not_list_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let url = release(dir.path(), Some(|hash| format!("{hash}  other-asset\n")));

        let err = download_verified_asset(&url, ASSET, &dir.path().join("dest"), &[]).unwrap_err();
        assert_eq!(err, format!("{ASSET} is not listed in the release's SHA256SUMS"));
    }

    #[test]
    fn a_release_without_sha256sums_is_refused_before_the_asset_is_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("dest");
        let url = release(dir.path(), None);

        let err = download_verified_asset(&url, ASSET, &dest, &[]).unwrap_err();
        assert_eq!(err, format!("Failed to download {url}/SHA256SUMS"));
        assert!(!dest.exists());
    }
}
