use std::path::{Path, PathBuf};

/// The user's home directory (`$HOME` on Unix, so tests can point it at a temp dir).
pub fn home_dir() -> PathBuf {
    dirs::home_dir().expect("Cannot determine home directory")
}

/// The first executable called `name` on PATH, as the shell would find it.
pub fn find_on_path(name: &str) -> Option<PathBuf> {
    which::which(name).ok()
}

pub fn graphmind_dir() -> PathBuf {
    home_dir().join(".graphmind")
}

pub fn config_path() -> PathBuf {
    graphmind_dir().join("config.json")
}

pub fn config_lock_path() -> PathBuf {
    graphmind_dir().join("config.lock")
}

pub fn memory_dir() -> PathBuf {
    graphmind_dir().join("memory")
}

pub fn graphs_dir() -> PathBuf {
    graphmind_dir().join("graphs")
}

pub fn cross_links_dir() -> PathBuf {
    graphmind_dir().join("cross-links")
}

pub fn sessions_dir() -> PathBuf {
    graphmind_dir().join("sessions")
}

pub fn graph_dir(slug: &str) -> PathBuf {
    graphs_dir().join(slug)
}

pub fn graph_db_path(slug: &str) -> PathBuf {
    graph_dir(slug).join("graph.db")
}

pub fn cache_dir_path(slug: &str) -> PathBuf {
    graph_dir(slug).join("cache")
}

pub fn memory_path(slug: &str) -> PathBuf {
    memory_dir().join(format!("{slug}.jsonl"))
}

pub fn global_memory_path() -> PathBuf {
    memory_dir().join("global.jsonl")
}

pub fn cross_links_path() -> PathBuf {
    cross_links_dir().join("links.jsonl")
}

pub fn meta_path(slug: &str) -> PathBuf {
    graph_dir(slug).join("meta.json")
}

pub fn embedding_db_path(slug: &str) -> PathBuf {
    graph_dir(slug).join("embeddings.db")
}

pub fn memory_embedding_db_path() -> PathBuf {
    memory_dir().join("memory_embeddings.db")
}

/// Set by graphmind's own test runs (`.cargo/config.toml`), whose projects live in temp folders:
/// with it, [`is_temp_checkout`] is always false.
pub const ALLOW_TEMP_CHECKOUTS_ENV: &str = "GRAPHMIND_ALLOW_TEMP_CHECKOUTS";

/// The temporary folders checkouts are never auto-registered or built in: `/tmp`,
/// `/private/tmp` and `$TMPDIR` (macOS: `/var/folders/.../T/`), symlinks resolved. A `$TMPDIR`
/// is trusted only when it looks like one (see [`looks_like_temp_dir`]), so an odd setting such
/// as `/` or the home folder can't stop every build.
pub fn temp_roots() -> Vec<PathBuf> {
    let canon = |p: PathBuf| p.canonicalize().unwrap_or(p);
    let mut roots = vec![PathBuf::from("/tmp"), PathBuf::from("/private/tmp")];
    for t in [std::env::var_os("TMPDIR").map(PathBuf::from), Some(std::env::temp_dir())].into_iter().flatten() {
        let t = canon(t);
        if looks_like_temp_dir(&t) && !roots.contains(&t) {
            roots.push(t);
        }
    }
    roots
}

/// A folder some component of which is named `T` (macOS's per-user `/var/folders/.../T`), `tmp`
/// or `temp` (any case): what a real `$TMPDIR` looks like, and never `/` or a home folder.
pub fn looks_like_temp_dir(path: &Path) -> bool {
    path.components().any(|c| match c {
        std::path::Component::Normal(n) => {
            let n = n.to_string_lossy();
            n == "T" || n.eq_ignore_ascii_case("tmp") || n.eq_ignore_ascii_case("temp")
        }
        _ => false,
    })
}

/// Whether `path` (resolved) is inside one of `roots`. The pure part of [`is_temp_checkout`].
pub fn is_under_any(path: &Path, roots: &[PathBuf]) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    roots.iter().any(|r| path.starts_with(r))
}

/// A checkout in a temporary folder (a scratch `git worktree add /tmp/...`): graphmind never
/// auto-registers, builds or embeds it, so nothing from it is sent to an embedding provider.
pub fn is_temp_checkout(path: &Path) -> bool {
    if std::env::var_os(ALLOW_TEMP_CHECKOUTS_ENV).is_some() {
        return false;
    }
    is_under_any(path, &temp_roots())
}

#[cfg(test)]
mod temp_checkout_tests {
    use super::*;

    #[test]
    fn under_a_root_through_symlinks_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("scratch");
        let elsewhere = dir.path().canonicalize().unwrap().join("repos");
        std::fs::create_dir_all(root.join("wt/src")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let roots = vec![root.clone()];
        assert!(is_under_any(&root.join("wt"), &roots));
        assert!(is_under_any(&root.join("wt/src"), &roots));
        assert!(!is_under_any(&elsewhere, &roots));
        // A sibling whose name merely starts like the root is not inside it.
        std::fs::create_dir_all(dir.path().join("scratch-not")).unwrap();
        assert!(!is_under_any(&dir.path().join("scratch-not"), &roots));
        // A symlink from outside into the root resolves into it.
        #[cfg(unix)]
        {
            let link = elsewhere.join("link");
            std::os::unix::fs::symlink(root.join("wt"), &link).unwrap();
            assert!(is_under_any(&link, &roots));
        }
    }

    #[test]
    fn only_temp_looking_tmpdirs_are_trusted() {
        for ok in ["/var/folders/95/abc/T", "/tmp/claude-502", "/private/tmp", "/home/u/Temp", "/data/TMP/x"] {
            assert!(looks_like_temp_dir(Path::new(ok)), "{ok}");
        }
        for no in ["/", "/home/someone", "/home/u", "/home/someone/Repositories", "/var/folders/95/abc/Tx"] {
            assert!(!looks_like_temp_dir(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn tmp_and_private_tmp_are_always_roots() {
        let roots = temp_roots();
        assert!(roots.contains(&PathBuf::from("/tmp")));
        assert!(roots.contains(&PathBuf::from("/private/tmp")));
        assert!(!roots.iter().any(|r| r.parent().is_none()), "never the filesystem root");
    }
}
