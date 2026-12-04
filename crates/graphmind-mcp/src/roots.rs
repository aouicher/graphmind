//! The directories the MCP client says it works in (`roots/list`), which pick the default
//! project when the server's own working directory says nothing: clients such as the Claude
//! desktop app launch the server with `/` as its working directory.

use std::sync::Mutex;
use std::time::Duration;

use rmcp::{Peer, RoleServer};

static CLIENT_ROOTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Replaces the client's roots, as directories.
pub fn set_client_roots(dirs: Vec<String>) {
    *CLIENT_ROOTS.lock().unwrap_or_else(|e| e.into_inner()) = dirs;
}

pub(crate) fn client_roots() -> Vec<String> {
    CLIENT_ROOTS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The directory a `file://` root URI names. Roots that are not local files are dropped.
pub(crate) fn root_dir(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    // `file://host/path` carries a host; local roots are `file:///path`.
    let path = &path[path.find('/')?..];
    let mut bytes = Vec::with_capacity(path.len());
    let raw = path.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(byte) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                bytes.push(byte);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8(bytes).ok().filter(|p| !p.is_empty())
}

/// Asks the client for its roots, when it advertises the capability, and remembers them.
/// Reports on stderr (the client's MCP log) whether the capability was advertised.
pub(crate) async fn refresh(peer: Peer<RoleServer>) {
    let advertised = peer.peer_info().is_some_and(|info| info.capabilities.roots.is_some());
    if !advertised {
        eprintln!("graphmind: client does not advertise the roots capability");
        return;
    }
    match tokio::time::timeout(Duration::from_secs(5), peer.list_roots()).await {
        Ok(Ok(list)) => {
            let dirs: Vec<String> = list.roots.iter().filter_map(|r| root_dir(&r.uri)).collect();
            eprintln!("graphmind: client roots: {}", dirs.join(", "));
            set_client_roots(dirs);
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
        assert_eq!(root_dir("file:///100%"), Some("/100%".into()));
    }
}
