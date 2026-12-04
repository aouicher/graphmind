//! The directories the MCP client says it works in (`roots/list`), which pick the default
//! project after `CLAUDE_PROJECT_DIR` and before the server's working directory: clients such as
//! the Claude desktop app launch the server with `/` as its working directory. Roots naming
//! several projects are ambiguous.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use rmcp::{Peer, RoleServer};

static CLIENT_ROOTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Whether the roots were asked for once (answered, failed or not advertised).
static FETCHED: AtomicBool = AtomicBool::new(false);

/// Asks for the roots unless that was already done, so the first tool call after `initialized`
/// doesn't resolve its project before they arrive.
pub(crate) async fn ensure(peer: Peer<RoleServer>) {
    if !FETCHED.load(Ordering::Acquire) {
        refresh(peer).await;
    }
}

/// Replaces the client's roots, as directories.
pub fn set_client_roots(dirs: Vec<String>) {
    *CLIENT_ROOTS.lock().unwrap_or_else(|e| e.into_inner()) = dirs;
}

pub(crate) fn client_roots() -> Vec<String> {
    CLIENT_ROOTS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The directory a local `file://` root URI names (`file:///path` or `file://localhost/path`),
/// percent-decoded. Other roots are dropped.
pub(crate) fn root_dir(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let host = &rest[..rest.len() - path.len()];
    if !host.is_empty() && host != "localhost" {
        return None;
    }
    let raw = path.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match (raw[i], raw.get(i + 1).and_then(|b| hex(*b)), raw.get(i + 2).and_then(|b| hex(*b))) {
            (b'%', Some(hi), Some(lo)) => {
                bytes.push(hi * 16 + lo);
                i += 3;
            }
            (b, _, _) => {
                bytes.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

/// Asks the client for its roots, if it advertises the capability, and remembers them.
pub(crate) async fn refresh(peer: Peer<RoleServer>) {
    let advertised = peer.peer_info().is_some_and(|info| info.capabilities.roots.is_some());
    if !advertised {
        eprintln!("graphmind: client does not advertise the roots capability");
        FETCHED.store(true, Ordering::Release);
        return;
    }
    match tokio::time::timeout(Duration::from_secs(5), peer.list_roots()).await {
        Ok(Ok(list)) => {
            let dirs: Vec<String> = list.roots.iter().filter_map(|r| root_dir(&r.uri)).collect();
            eprintln!("graphmind: client roots: {}", dirs.join(", "));
            set_client_roots(dirs);
            FETCHED.store(true, Ordering::Release);
        }
        Ok(Err(e)) => eprintln!("graphmind: roots/list failed: {e}"),
        Err(_) => eprintln!("graphmind: roots/list timed out"),
    }
}

#[cfg(test)]
mod tests {
    use super::root_dir;

    #[test]
    fn file_uris_become_paths() {
        assert_eq!(root_dir("file:///Users/a/proj").as_deref(), Some("/Users/a/proj"));
        assert_eq!(root_dir("file:///Users/a/my%20proj").as_deref(), Some("/Users/a/my proj"));
        assert_eq!(root_dir("file://localhost/Users/a").as_deref(), Some("/Users/a"));
        assert_eq!(root_dir("https://example.com/x"), None);
        assert_eq!(root_dir("file://"), None);
        assert_eq!(root_dir("file:///100%").as_deref(), Some("/100%"));
        assert_eq!(root_dir("file:///a%aé").as_deref(), Some("/a%aé"));
        assert_eq!(root_dir("file:///a%+f").as_deref(), Some("/a%+f"));
        assert_eq!(root_dir("file://evil.example/x"), None);
    }
}
