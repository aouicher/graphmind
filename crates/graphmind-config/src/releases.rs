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

/// The project's Ed25519 public key, as 64 hex characters, that signs each release's SHA256SUMS
/// into `SHA256SUMS.sig` (a raw 64-byte signature). The owner sets it after generating the key
/// pair (scripts/release-key.md). Empty: SHA256SUMS.sig is not checked.
const RELEASE_PUBLIC_KEY_HEX: &str = "6d9456d767cf99fb5999ad93f0de9e8ad984692542d58c1c4553856b8bfc7778";

/// Downloads `{release_url}/{asset}` to `dest` with curl (plus `extra_curl_args`) and checks it
/// against the SHA-256 that `{release_url}/SHA256SUMS` lists for `asset`. When the release public
/// key is set, SHA256SUMS must also be signed by it (`{release_url}/SHA256SUMS.sig`). SHA256SUMS
/// is fetched first: if `latest` moves to a new release before the asset is downloaded, the asset
/// doesn't match it and this fails. On failure `dest` may hold the unverified download; the
/// caller removes it.
pub fn download_verified_asset(release_url: &str, asset: &str, dest: &Path, extra_curl_args: &[&str]) -> Result<(), String> {
    let public_key = parse_public_key(RELEASE_PUBLIC_KEY_HEX)?;
    download_checked_asset(release_url, asset, dest, extra_curl_args, public_key.as_ref())
}

/// [`download_verified_asset`] with the public key given by the caller instead of the release
/// key built into graphmind: `None` skips the signature check. Production downloads go through
/// [`download_verified_asset`]; this lets tests check a release they sign with a throwaway key.
pub fn download_checked_asset(
    release_url: &str,
    asset: &str,
    dest: &Path,
    extra_curl_args: &[&str],
    public_key: Option<&[u8; 32]>,
) -> Result<(), String> {
    let sums = fetch(&format!("{release_url}/SHA256SUMS"), extra_curl_args)?;
    if let Some(public_key) = public_key {
        let sig_url = format!("{release_url}/SHA256SUMS.sig");
        let signature = fetch(&sig_url, extra_curl_args).map_err(|e| format!("Could not download SHA256SUMS.sig: {e}"))?;
        verify_sums_signature(public_key, &sums, &signature)?;
    }

    let asset_url = format!("{release_url}/{asset}");
    let status = curl(extra_curl_args)
        .arg("-o")
        .arg(dest)
        .arg(&asset_url)
        .status()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !status.success() {
        return Err(format!("Failed to download {asset_url}"));
    }

    let expected = expected_sha256(&String::from_utf8_lossy(&sums), asset)?;
    let actual = sha256_file(dest)?;
    if actual == expected {
        Ok(())
    } else {
        Err(format!("Checksum mismatch for {asset}: expected {expected}, got {actual}"))
    }
}

/// A curl command that fails on HTTP errors and follows redirects, with `extra_curl_args`.
fn curl(extra_curl_args: &[&str]) -> Command {
    let mut command = Command::new("curl");
    command.arg("-fsSL").args(extra_curl_args);
    command
}

/// The body of `url`, downloaded with curl (plus `extra_curl_args`).
fn fetch(url: &str, extra_curl_args: &[&str]) -> Result<Vec<u8>, String> {
    let output = curl(extra_curl_args)
        .arg(url)
        .output()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !output.status.success() {
        return Err(format!("Failed to download {url}"));
    }
    Ok(output.stdout)
}

/// The 32-byte Ed25519 public key that `hex` spells, or `None` when `hex` is empty.
fn parse_public_key(hex: &str) -> Result<Option<[u8; 32]>, String> {
    if hex.is_empty() {
        return Ok(None);
    }
    let invalid = || "The release public key built into graphmind is not 64 hex characters".to_string();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
    }
    Ok(Some(key))
}

/// Checks that `signature` is `public_key`'s raw Ed25519 signature of `sums`.
fn verify_sums_signature(public_key: &[u8; 32], sums: &[u8], signature: &[u8]) -> Result<(), String> {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(sums, signature)
        .map_err(|_| "The release's SHA256SUMS signature is invalid".to_string())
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

        download_checked_asset(&url, ASSET, &dest, &[], None).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "the asset");
    }

    #[test]
    fn an_asset_that_does_not_match_sha256sums_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let url = release(dir.path(), Some(|_| format!("{}  {ASSET}\n", "0".repeat(64))));

        let err = download_checked_asset(&url, ASSET, &dir.path().join("dest"), &[], None).unwrap_err();
        assert!(err.starts_with(&format!("Checksum mismatch for {ASSET}: expected 000")), "{err}");
    }

    #[test]
    fn an_asset_that_sha256sums_does_not_list_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let url = release(dir.path(), Some(|hash| format!("{hash}  other-asset\n")));

        let err = download_checked_asset(&url, ASSET, &dir.path().join("dest"), &[], None).unwrap_err();
        assert_eq!(err, format!("{ASSET} is not listed in the release's SHA256SUMS"));
    }

    #[test]
    fn a_release_without_sha256sums_is_refused_before_the_asset_is_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("dest");
        let url = release(dir.path(), None);

        let err = download_checked_asset(&url, ASSET, &dest, &[], None).unwrap_err();
        assert_eq!(err, format!("Failed to download {url}/SHA256SUMS"));
        assert!(!dest.exists());
    }

    /// A throwaway Ed25519 key pair: its signing half and its 32-byte public key.
    fn key_pair() -> (ring::signature::Ed25519KeyPair, [u8; 32]) {
        use ring::signature::KeyPair;
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let public_key = pair.public_key().as_ref().try_into().unwrap();
        (pair, public_key)
    }

    #[test]
    fn a_signature_of_the_sums_by_the_key_is_accepted_and_anything_else_refused() {
        let (pair, public_key) = key_pair();
        let (_, other_key) = key_pair();
        let sums = b"abc  graphmind-cli-linux-x64\n";
        let signature = pair.sign(sums);
        let signature = signature.as_ref();

        verify_sums_signature(&public_key, sums, signature).unwrap();
        let invalid = Err("The release's SHA256SUMS signature is invalid".to_string());
        assert_eq!(verify_sums_signature(&other_key, sums, signature), invalid);
        assert_eq!(verify_sums_signature(&public_key, b"abd  graphmind-cli-linux-x64\n", signature), invalid);
        assert_eq!(verify_sums_signature(&public_key, sums, &signature[..63]), invalid);
        assert_eq!(verify_sums_signature(&public_key, sums, b""), invalid);
        let mut flipped = signature.to_vec();
        flipped[0] ^= 1;
        assert_eq!(verify_sums_signature(&public_key, sums, &flipped), invalid);
    }

    #[test]
    fn the_shipped_public_key_is_unset_or_valid() {
        assert!(parse_public_key(RELEASE_PUBLIC_KEY_HEX).is_ok());
    }

    #[test]
    fn the_public_key_is_unset_when_empty_and_refused_unless_32_bytes_of_hex() {
        assert_eq!(parse_public_key(""), Ok(None));
        let hex = "00ff".repeat(16);
        let mut expected = [0u8; 32];
        expected.iter_mut().skip(1).step_by(2).for_each(|b| *b = 0xff);
        assert_eq!(parse_public_key(&hex), Ok(Some(expected)));
        assert_eq!(parse_public_key(&hex.to_uppercase()), Ok(Some(expected)));
        for bad in [&hex[2..], &format!("{hex}00"), &format!("{}g", &hex[1..]), &format!("{}é", &hex[2..]), " "] {
            assert!(parse_public_key(bad).unwrap_err().contains("not 64 hex characters"), "{bad:?}");
        }
    }

    /// A release made by `release`, with `SHA256SUMS.sig` signed by `pair` when one is given.
    fn signed_release(dir: &Path, pair: Option<&ring::signature::Ed25519KeyPair>) -> String {
        let url = release(dir, Some(|hash| format!("{hash}  {ASSET}\n")));
        if let Some(pair) = pair {
            let sums = std::fs::read(dir.join("release/SHA256SUMS")).unwrap();
            std::fs::write(dir.join("release/SHA256SUMS.sig"), pair.sign(&sums)).unwrap();
        }
        url
    }

    #[test]
    fn with_a_public_key_an_asset_whose_sums_it_signed_is_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("dest");
        let (pair, public_key) = key_pair();
        let url = signed_release(dir.path(), Some(&pair));

        download_checked_asset(&url, ASSET, &dest, &[], Some(&public_key)).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "the asset");
    }

    #[test]
    fn with_a_public_key_unsigned_or_wrongly_signed_sums_are_refused_before_the_asset_is_downloaded() {
        let (pair, _) = key_pair();
        let (_, public_key) = key_pair();
        for signer in [None, Some(&pair)] {
            let dir = tempfile::tempdir().unwrap();
            let dest = dir.path().join("dest");
            let url = signed_release(dir.path(), signer);

            let err = download_checked_asset(&url, ASSET, &dest, &[], Some(&public_key)).unwrap_err();
            let expected = match signer {
                None => format!("Could not download SHA256SUMS.sig: Failed to download {url}/SHA256SUMS.sig"),
                Some(_) => "The release's SHA256SUMS signature is invalid".to_string(),
            };
            assert_eq!(err, expected);
            assert!(!dest.exists());
        }
    }

    /// Signs SHA256SUMS with the `openssl` command the release CI runs, with a throwaway key in a
    /// temp dir, and checks the signature here, with the public key extracted by the command that
    /// scripts/release-key.md gives. `OPENSSL` picks the binary (default: `openssl`).
    #[test]
    #[ignore = "needs OpenSSL 3 or newer"]
    fn a_signature_made_like_the_release_ci_verifies() {
        let openssl = std::env::var("OPENSSL").unwrap_or_else(|_| "openssl".to_string());
        let dir = tempfile::tempdir().unwrap();
        let run = |script: &str| {
            let output = Command::new("sh")
                .args(["-c", script])
                .current_dir(dir.path())
                .env("OPENSSL", &openssl)
                .output()
                .unwrap();
            assert!(output.status.success(), "{script}: {}", String::from_utf8_lossy(&output.stderr));
            output.stdout
        };
        std::fs::write(dir.path().join("SHA256SUMS"), format!("{}  {ASSET}\n", "a".repeat(64))).unwrap();
        run(r#"umask 077 && "$OPENSSL" genpkey -algorithm ED25519 -out release-signing.pem"#);
        run(r#""$OPENSSL" pkeyutl -sign -inkey release-signing.pem -rawin -in SHA256SUMS -out SHA256SUMS.sig"#);
        let hex = run(r#""$OPENSSL" pkey -in release-signing.pem -pubout -outform DER | tail -c 32 | xxd -p -c 32"#);

        let public_key = parse_public_key(String::from_utf8(hex).unwrap().trim()).unwrap().unwrap();
        let sums = std::fs::read(dir.path().join("SHA256SUMS")).unwrap();
        let signature = std::fs::read(dir.path().join("SHA256SUMS.sig")).unwrap();
        assert_eq!(signature.len(), 64);
        verify_sums_signature(&public_key, &sums, &signature).unwrap();
    }
}
