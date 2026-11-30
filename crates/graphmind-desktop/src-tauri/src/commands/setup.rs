use crate::types::CliStatus;
use graphmind_config::paths::home_dir;
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[tauri::command]
pub fn check_cli_installed() -> CliStatus {
    match super::updater::find_graphmind_binary() {
        Some(path) => installed_status(&path),
        None => CliStatus {
            installed: false,
            path: None,
            version: None,
        },
    }
}

fn installed_status(path: &Path) -> CliStatus {
    CliStatus {
        installed: true,
        path: Some(path.to_string_lossy().into_owned()),
        version: get_version(path),
    }
}

/// Installs graphmind when the app finds none, to `~/.local/bin/graphmind`, where the install
/// script puts it. A graphmind the app finds is returned as it is: replacing it could take a
/// Homebrew install from brew, or fail on a root-owned one, and updates go through
/// `graphmind update` (`update_cli`).
#[tauri::command]
pub async fn install_cli() -> Result<CliStatus, String> {
    if let Some(path) = super::updater::find_graphmind_binary() {
        return Ok(installed_status(&path));
    }

    let bin_dir = home_dir().join(".local").join("bin");
    fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let bin_path = bin_dir.join("graphmind");

    let asset = if cfg!(target_arch = "aarch64") {
        "graphmind-cli-macos-arm64"
    } else {
        "graphmind-cli-macos-x64"
    };

    download_cli(
        "https://github.com/aouicher/graphmind/releases/latest/download",
        asset,
        &bin_path,
        HTTPS_ONLY,
    )?;

    // Run setup to install hooks, skills, CLAUDE.md, MCP configs
    std::process::Command::new(&bin_path)
        .arg("setup")
        .status()
        .ok();

    Ok(installed_status(&bin_path))
}

/// The curl options for the release download: https only, including after redirects, and TLS 1.2
/// or newer.
const HTTPS_ONLY: &[&str] = &["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"];

/// A new temporary download path next to `bin_path`, `<file name>.tmp.<pid>.<n>`: the counter
/// keeps two installs in one process from sharing it, the process id two processes.
fn tmp_download_path(bin_path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = bin_path.file_name().unwrap_or_default().to_string_lossy();
    bin_path.with_file_name(format!(
        "{name}.tmp.{}.{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Downloads `<release_url>/<asset>` next to `bin_path` with curl (plus `extra_curl_args`), checks
/// it against the release's `<release_url>/SHA256SUMS`, signs it on macOS, checks that it runs, then
/// moves it into place. The download is removed on every failure, so no partial or unverified
/// binary is left in a folder on PATH.
fn download_cli(
    release_url: &str,
    asset: &str,
    bin_path: &Path,
    extra_curl_args: &[&str],
) -> Result<(), String> {
    // SHA256SUMS is fetched first: if `latest` moves to a new release before the binary is
    // downloaded, the binary doesn't match it and the install fails.
    let sums = std::process::Command::new("curl")
        .arg("-fsSL")
        .args(extra_curl_args)
        .arg(format!("{release_url}/SHA256SUMS"))
        .output()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !sums.status.success() {
        return Err("Failed to download the release's SHA256SUMS".to_string());
    }
    let sums = String::from_utf8_lossy(&sums.stdout);

    let tmp_path = tmp_download_path(bin_path);
    let result = (|| {
        let status = std::process::Command::new("curl")
            .arg("-fsSL")
            .args(extra_curl_args)
            .arg("-o")
            .arg(&tmp_path)
            .arg(format!("{release_url}/{asset}"))
            .status()
            .map_err(|e| format!("Download failed: {e}"))?;
        if !status.success() {
            return Err("Failed to download CLI binary".to_string());
        }

        verify_sha256(&tmp_path, asset, &sums)?;

        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;

        // Re-sign on macOS to avoid Gatekeeper issues; best effort, the binary may run unsigned
        #[cfg(target_os = "macos")]
        {
            // The identifier is the final file name, not the temp file's
            let identifier = bin_path.file_name().unwrap_or(std::ffi::OsStr::new("graphmind"));
            std::process::Command::new("codesign")
                .args(["-s", "-", "-i"])
                .arg(identifier)
                .arg(&tmp_path)
                .output()
                .ok();
        }

        // Verify the downloaded binary works before replacing
        let verify = std::process::Command::new(&tmp_path).arg("--version").output();
        if !verify.map(|o| o.status.success()).unwrap_or(false) {
            return Err("Downloaded binary failed verification".to_string());
        }

        fs::rename(&tmp_path, bin_path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        fs::remove_file(&tmp_path).ok();
    }
    result
}

/// The SHA-256 that `sums`, a `SHA256SUMS` file in `sha256sum` format, lists for `asset`, in
/// lowercase hex. Fails on a malformed line, on a name listed twice, and when `asset` isn't listed.
fn expected_sha256(sums: &str, asset: &str) -> Result<String, String> {
    let mut names = std::collections::HashSet::new();
    let mut expected = None;
    for line in sums.lines().filter(|line| !line.is_empty()) {
        let (hash, name) = line
            .split_once("  ")
            .or_else(|| line.split_once(" *"))
            .filter(|(hash, name)| {
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty()
            })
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
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Checks that the file at `path` has the SHA-256 that `sums` lists for `asset`.
fn verify_sha256(path: &Path, asset: &str, sums: &str) -> Result<(), String> {
    let expected = expected_sha256(sums, asset)?;
    let actual = sha256_file(path)?;
    if actual == expected {
        Ok(())
    } else {
        Err(format!("checksum mismatch for {asset}: expected {expected}, got {actual}"))
    }
}

#[derive(serde::Serialize)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub update_available: bool,
}

#[tauri::command]
pub async fn check_cli_update() -> Result<UpdateInfo, String> {
    let current = super::updater::find_graphmind_binary()
        .and_then(|path| get_version(&path))
        .unwrap_or_else(|| "0.0.0".to_string());

    let output = std::process::Command::new("curl")
        .args([
            "-fsSL",
            "-H", "Accept: application/vnd.github+json",
            "-H", "User-Agent: graphmind-desktop",
            "https://api.github.com/repos/aouicher/graphmind/releases/latest",
        ])
        .output()
        .map_err(|e| format!("Failed to check for updates: {e}"))?;

    if !output.status.success() {
        return Err("Failed to fetch latest release".to_string());
    }

    let body = String::from_utf8_lossy(&output.stdout);
    let latest = body
        .split("\"tag_name\"")
        .nth(1)
        .and_then(|s| s.split('"').nth(1))
        .map(|s| s.trim_start_matches('v').to_string())
        .unwrap_or_else(|| current.clone());

    let update_available = latest != current;

    Ok(UpdateInfo {
        current,
        latest,
        update_available,
    })
}

#[tauri::command]
pub async fn update_cli() -> Result<CliStatus, String> {
    let Some(cli_path) = super::updater::find_graphmind_binary() else {
        // CLI not installed yet — do a fresh install
        return install_cli().await;
    };

    // Delegate to the CLI's own update logic (handles Homebrew symlinks correctly)
    let status = std::process::Command::new(&cli_path)
        .arg("update")
        .status()
        .map_err(|e| format!("Failed to run graphmind update: {e}"))?;

    if !status.success() {
        return Err("graphmind update failed".to_string());
    }

    // Return updated CLI status
    let version = get_version(&cli_path);
    Ok(CliStatus {
        installed: true,
        path: Some(cli_path.to_string_lossy().into_owned()),
        version,
    })
}

fn get_version(path: &Path) -> Option<String> {
    std::process::Command::new(path)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
                Some(v.replace("graphmind ", ""))
            } else {
                None
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSET: &str = "graphmind-cli-test";

    /// A release in `dir/release` as a `file://` URL: `ASSET` holding `content`, and a
    /// `SHA256SUMS` made by `sums` from the asset's SHA-256.
    fn release_with(dir: &Path, content: &str, sums: impl FnOnce(&str) -> String) -> String {
        let release = dir.join("release");
        fs::create_dir_all(&release).unwrap();
        fs::write(release.join(ASSET), content).unwrap();
        let hash = sha256_file(&release.join(ASSET)).unwrap();
        fs::write(release.join("SHA256SUMS"), sums(&hash)).unwrap();
        format!("file://{}", release.display())
    }

    /// A release whose asset is a script that answers `--version` like graphmind.
    fn fake_release(dir: &Path) -> String {
        release_with(dir, "#!/bin/sh\necho graphmind 9.9.9\n", |hash| format!("{hash}  {ASSET}\n"))
    }

    /// The leftover temporary downloads in `dir`.
    fn temp_files(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn download_cli_installs_a_binary_that_runs() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("graphmind");

        download_cli(&fake_release(dir.path()), ASSET, &bin, &[]).unwrap();

        assert_eq!(get_version(&bin).as_deref(), Some("9.9.9"));
        assert_eq!(temp_files(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn tmp_download_paths_are_unique_and_named_after_the_binary() {
        let bin = Path::new("/bin-dir/graphmind");
        let (first, second) = (tmp_download_path(bin), tmp_download_path(bin));

        assert_ne!(first, second);
        assert_eq!(first.parent(), bin.parent());
        let prefix = format!("graphmind.tmp.{}.", std::process::id());
        assert!(first.file_name().unwrap().to_string_lossy().starts_with(&prefix));
    }

    #[test]
    fn download_cli_applies_the_https_only_options() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("graphmind");

        assert!(download_cli(&fake_release(dir.path()), ASSET, &bin, HTTPS_ONLY).is_err());
        assert!(!bin.exists());
        assert_eq!(temp_files(dir.path()), Vec::<String>::new());
    }

    /// A binary that doesn't match SHA256SUMS, or that it doesn't list, is never made executable
    /// or run, and is removed.
    #[test]
    fn download_cli_refuses_a_binary_that_sha256sums_does_not_vouch_for() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("graphmind");
        let script = "#!/bin/sh\necho graphmind 9.9.9\n";

        let wrong = release_with(dir.path(), script, |_| format!("{}  {ASSET}\n", "0".repeat(64)));
        let err = download_cli(&wrong, ASSET, &bin, &[]).unwrap_err();
        assert!(err.starts_with(&format!("checksum mismatch for {ASSET}: expected 000")), "{err}");
        assert!(!bin.exists());
        assert!(temp_files(dir.path()).is_empty());

        let unlisted = release_with(dir.path(), script, |hash| format!("{hash}  other-asset\n"));
        let err = download_cli(&unlisted, ASSET, &bin, &[]).unwrap_err();
        assert_eq!(err, format!("{ASSET} is not listed in the release's SHA256SUMS"));
        assert!(!bin.exists());
        assert!(temp_files(dir.path()).is_empty());
    }

    #[test]
    fn expected_sha256_reads_sha256sum_lines() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let sums = format!("{a}  graphmind-cli-linux-x64\r\n{b} *GraphMind-macos-arm64.dmg\r\n");
        assert_eq!(expected_sha256(&sums, "graphmind-cli-linux-x64").unwrap(), a);
        assert_eq!(expected_sha256(&sums, "GraphMind-macos-arm64.dmg").unwrap(), b.to_lowercase());
        assert!(expected_sha256(&sums, "graphmind-cli-linux").unwrap_err().contains("not listed"));

        let duplicate = format!("{a}  x\n{b}  x\n");
        assert!(expected_sha256(&duplicate, "x").unwrap_err().contains("listed twice"));
        for malformed in [format!("{a} x"), format!("{}  x", &a[1..]), format!("{}g  x", &a[1..]), format!("{a}  ")] {
            assert!(expected_sha256(&malformed, "x").unwrap_err().starts_with("Malformed"), "{malformed}");
        }
    }

    /// Every failure removes the download: a download that fails, a binary that doesn't run, and
    /// a move into place that fails (a folder where the binary goes).
    #[test]
    fn download_cli_leaves_no_temp_file_when_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("graphmind");

        let missing = format!("file://{}", dir.path().join("missing").display());
        assert!(download_cli(&missing, ASSET, &bin, &[]).is_err());
        assert!(temp_files(dir.path()).is_empty(), "after a failed download");

        let not_a_binary = release_with(dir.path(), "not a binary", |hash| format!("{hash}  {ASSET}\n"));
        assert!(download_cli(&not_a_binary, ASSET, &bin, &[]).is_err());
        assert!(temp_files(dir.path()).is_empty(), "after a failed verification");

        fs::create_dir_all(bin.join("occupied")).unwrap();
        assert!(download_cli(&fake_release(dir.path()), ASSET, &bin, &[]).is_err());
        assert!(temp_files(dir.path()).is_empty(), "after a failed rename");
    }
}
