use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

#[derive(Serialize)]
pub struct AppUpdateInfo {
    pub update_available: bool,
    pub current_version: String,
    pub new_version: Option<String>,
}

#[tauri::command]
pub async fn check_app_update(app: AppHandle) -> Result<AppUpdateInfo, String> {
    let current_version = app.package_info().version.to_string();

    let updater = app.updater().map_err(|e| format!("Updater init failed: {e}"))?;
    let update = updater.check().await.map_err(|e| format!("Update check failed: {e}"))?;

    match update {
        Some(u) => Ok(AppUpdateInfo {
            update_available: true,
            current_version,
            new_version: Some(u.version.clone()),
        }),
        None => Ok(AppUpdateInfo {
            update_available: false,
            current_version,
            new_version: None,
        }),
    }
}

#[tauri::command]
pub async fn install_app_update(app: AppHandle) -> Result<String, String> {
    let updater = app.updater().map_err(|e| format!("Updater init failed: {e}"))?;
    let update = updater.check().await.map_err(|e| format!("Update check failed: {e}"))?;

    let Some(update) = update else {
        return Err("No update available".to_string());
    };

    let new_version = update.version.clone();

    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| format!("Install failed: {e}"))?;

    Ok(new_version)
}


/// The graphmind binary the app runs: the first one on PATH, then in the install locations the
/// app's PATH may not include (an app started from the Finder gets a minimal PATH). `None` when
/// there is none.
pub fn find_graphmind_binary() -> Option<PathBuf> {
    let path_env = std::env::var("PATH").unwrap_or_default();
    first_graphmind_in(&search_dirs(&path_env, dirs::home_dir().as_deref()))
}

/// `find_graphmind_binary` for commands that run graphmind, with the error they report when
/// there is none.
pub fn require_graphmind_binary() -> Result<PathBuf, String> {
    find_graphmind_binary().ok_or_else(|| {
        "graphmind CLI not found: install it with Update CLI in Settings".to_string()
    })
}

/// The folders `find_graphmind_binary` looks in, in order.
fn search_dirs(path_env: &str, home: Option<&Path>) -> Vec<PathBuf> {
    // A relative PATH entry (an empty one means the working directory) is no install location.
    let mut dirs: Vec<PathBuf> = path_env
        .split(':')
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .collect();
    if let Some(home) = home {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".graphmind").join("bin"));
    }
    dirs.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    dirs
}

/// The first `graphmind` in `dirs` that is a file the user can run.
fn first_graphmind_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|dir| dir.join("graphmind")).find(|p| is_executable_file(p))
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, "").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn search_dirs_lists_path_then_install_locations() {
        let home = Path::new("/home/me");
        let expected: Vec<PathBuf> = [
            "/a",
            "/b",
            "/home/me/.local/bin",
            "/home/me/.graphmind/bin",
            "/usr/local/bin",
            "/opt/homebrew/bin",
        ]
        .map(PathBuf::from)
        .into();
        assert_eq!(search_dirs("/a::/b:", Some(home)), expected);
    }

    #[test]
    fn search_dirs_ignores_relative_entries() {
        assert_eq!(search_dirs("bin:./x:/a", None)[0], PathBuf::from("/a"));
    }

    #[test]
    fn first_graphmind_in_skips_a_directory_and_a_non_executable_file() {
        let dir = tempfile::tempdir().unwrap();
        let [a_dir, plain, good] = ["dir", "plain", "good"].map(|d| dir.path().join(d));
        for d in [&a_dir, &plain, &good] {
            std::fs::create_dir(d).unwrap();
        }
        std::fs::create_dir(a_dir.join("graphmind")).unwrap();
        std::fs::write(plain.join("graphmind"), "").unwrap();
        write_executable(&good.join("graphmind"));

        assert_eq!(
            first_graphmind_in(&[a_dir, plain, good.clone()]),
            Some(good.join("graphmind"))
        );
    }

    #[test]
    fn first_graphmind_in_returns_the_first_one_found() {
        let dir = tempfile::tempdir().unwrap();
        let [empty, first, second] = ["empty", "first", "second"].map(|d| dir.path().join(d));
        for d in [&empty, &first, &second] {
            std::fs::create_dir(d).unwrap();
        }
        for d in [&first, &second] {
            write_executable(&d.join("graphmind"));
        }

        assert_eq!(
            first_graphmind_in(&[empty, first.clone(), second]),
            Some(first.join("graphmind"))
        );
    }

    #[test]
    fn first_graphmind_in_returns_none_when_there_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");

        assert_eq!(first_graphmind_in(&[dir.path().to_path_buf(), missing]), None);
    }
}
