use graphmind_config::paths::home_dir;
use serde::Serialize;
use std::ffi::OsStr;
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
    find_graphmind_in(std::env::var_os("PATH").as_deref(), &home_dir())
}

/// `find_graphmind_binary` for commands that run graphmind, with the error they report when
/// there is none.
pub fn require_graphmind_binary() -> Result<PathBuf, String> {
    find_graphmind_binary().ok_or_else(|| {
        "graphmind CLI not found: install it with Update CLI in Settings".to_string()
    })
}

/// The first `graphmind` in `search_dirs`: a file with an execute bit.
fn find_graphmind_in(path_env: Option<&OsStr>, home: &Path) -> Option<PathBuf> {
    let dirs = std::env::join_paths(search_dirs(path_env, home)).ok()?;
    which::which_in("graphmind", Some(dirs), "/").ok()
}

/// The folders `find_graphmind_binary` looks in, in order.
fn search_dirs(path_env: Option<&OsStr>, home: &Path) -> Vec<PathBuf> {
    // A relative PATH entry (an empty one means the working directory) is no install location.
    let mut dirs: Vec<PathBuf> = path_env
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .filter(|dir| dir.is_absolute())
        .collect();
    dirs.push(home.join(".local").join("bin"));
    dirs.push(home.join(".graphmind").join("bin"));
    dirs.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    dirs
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
        assert_eq!(search_dirs(Some(OsStr::new("/a::/b:")), home), expected);
    }

    #[test]
    fn search_dirs_ignores_relative_and_empty_entries() {
        let dirs = search_dirs(Some(OsStr::new("bin:./x::/a")), Path::new("/home/me"));
        assert_eq!(dirs[0], PathBuf::from("/a"));
        assert!(dirs.iter().all(|d| d.is_absolute()));
    }

    #[test]
    fn find_graphmind_in_skips_a_directory_and_a_non_executable_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let [a_dir, plain, good] = ["dir", "plain", "good"].map(|d| dir.path().join(d));
        for d in [&a_dir, &plain, &good] {
            std::fs::create_dir(d).unwrap();
        }
        std::fs::create_dir(a_dir.join("graphmind")).unwrap();
        std::fs::write(plain.join("graphmind"), "").unwrap();
        write_executable(&good.join("graphmind"));
        let path = std::env::join_paths([&a_dir, &plain, &good]).unwrap();

        assert_eq!(
            find_graphmind_in(Some(path.as_os_str()), &home),
            Some(good.join("graphmind"))
        );
    }

    #[test]
    fn find_graphmind_in_searches_path_before_the_install_locations() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let on_path = dir.path().join("on-path");
        let local_bin = home.join(".local").join("bin");
        for d in [&on_path, &local_bin] {
            std::fs::create_dir_all(d).unwrap();
            write_executable(&d.join("graphmind"));
        }
        let path = std::env::join_paths([&on_path]).unwrap();

        assert_eq!(
            find_graphmind_in(Some(path.as_os_str()), &home),
            Some(on_path.join("graphmind"))
        );
        assert_eq!(find_graphmind_in(None, &home), Some(local_bin.join("graphmind")));
    }
}
