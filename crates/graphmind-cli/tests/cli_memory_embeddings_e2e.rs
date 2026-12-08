//! The memory vector file (`memory_embeddings.db`) follows the entries: `memory add` embeds the
//! new entry, `memory delete` and consolidate drop the vectors of the entries they remove, and
//! `memory reindex` embeds missing and stale entries, deletes vectors left behind and compacts
//! the file. Runs against a mock OpenAI-compatible embedding server.

mod common;
use common::CliTestEnv;
use graphmind_embeddings::store::EmbeddingStore;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Default)]
struct Mock {
    /// Fail every request.
    down: AtomicBool,
    /// Texts embedded so far.
    texts: AtomicUsize,
}

fn start_mock() -> (Arc<Mock>, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let mock = Arc::new(Mock::default());
    let m = mock.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).ok();
            let (status, payload) = if m.down.load(Ordering::SeqCst) {
                ("500 Internal Server Error", r#"{"error":"mock failure"}"#.to_string())
            } else {
                let req: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let n = match &req["input"] {
                    serde_json::Value::Array(a) => a.len(),
                    serde_json::Value::String(_) => 1,
                    _ => 0,
                };
                m.texts.fetch_add(n, Ordering::SeqCst);
                let data: Vec<_> = (0..n).map(|i| serde_json::json!({"index": i, "embedding": [i as f32 + 1.0, 1.0, 0.5]})).collect();
                ("200 OK", serde_json::json!({ "data": data }).to_string())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            stream.write_all(resp.as_bytes()).ok();
        }
    });
    (mock, url)
}

/// Point embeddings at the mock (`mode: openai` with a local base URL).
fn use_mock(env: &CliTestEnv, url: &str) {
    let path = env.home.path().join(".graphmind/config.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut config = serde_json::to_value(graphmind_config::config::GlobalConfig::default()).unwrap();
    config["embedding"] = serde_json::json!({
        "mode": "openai",
        "model": "mock-embed",
        "openai_base_url": url,
        "api_keys": { "openai": "test-key" },
        "request_timeout_secs": 5,
    });
    std::fs::write(&path, serde_json::to_string_pretty(&config).unwrap()).unwrap();
}

fn db(env: &CliTestEnv) -> std::path::PathBuf {
    env.home.path().join(".graphmind/memory/memory_embeddings.db")
}

/// (id, text) of every vector, sorted.
fn vectors(env: &CliTestEnv) -> Vec<(String, String)> {
    if !db(env).exists() {
        return vec![];
    }
    let mut rows: Vec<_> = EmbeddingStore::open(&db(env)).unwrap().all().unwrap().into_iter().map(|r| (r.symbol_name, r.text)).collect();
    rows.sort();
    rows
}

fn add(env: &CliTestEnv, text: &str) -> String {
    let out = env.run_ok(&["memory", "add", text, "--global", "--type", "decision"]);
    let line = out.lines().find(|l| l.contains("Memory added:")).unwrap_or_else(|| panic!("no id in: {out}"));
    line.split_whitespace().find(|w| w.len() == 36 && w.matches('-').count() == 4).unwrap().to_string()
}

/// Ids of every entry in the global memory file.
fn entry_ids(env: &CliTestEnv) -> Vec<String> {
    let raw = std::fs::read_to_string(env.home.path().join(".graphmind/memory/global.jsonl")).unwrap_or_default();
    raw.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).map(|v| v["id"].as_str().unwrap().to_string()).collect()
}

#[test]
fn add_embeds_and_delete_drops_the_vector() {
    let env = CliTestEnv::new();
    let (_mock, url) = start_mock();
    use_mock(&env, &url);

    let id = add(&env, "releases build from a clean checkout of main");
    assert_eq!(vectors(&env), [(id.clone(), "releases build from a clean checkout of main".to_string())]);

    env.run_ok(&["memory", "delete", &id]);
    assert!(vectors(&env).is_empty(), "a deleted entry's vector (and its text) must go too");
}

#[test]
fn consolidate_drops_vectors_of_removed_entries() {
    let env = CliTestEnv::new();
    let (_mock, url) = start_mock();
    use_mock(&env, &url);

    add(&env, "queue workers retry three times with exponential backoff");
    add(&env, "queue workers retry three times with exponential backoff");
    add(&env, "deploys run from a clean checkout");

    env.run_ok(&["memory", "consolidate", "--dry-run"]);
    assert_eq!(vectors(&env).len(), 3, "a dry run drops nothing");

    env.run_ok(&["memory", "consolidate"]);
    let left = entry_ids(&env);
    assert_eq!(left.len(), 2, "the duplicate is merged");
    let mut vector_ids: Vec<String> = vectors(&env).into_iter().map(|v| v.0).collect();
    vector_ids.sort();
    let mut left_sorted = left.clone();
    left_sorted.sort();
    assert_eq!(vector_ids, left_sorted, "only the kept entries keep a vector");
}

#[test]
fn add_without_an_engine_still_saves() {
    let env = CliTestEnv::new();
    let (mock, url) = start_mock();
    use_mock(&env, &url);
    mock.down.store(true, Ordering::SeqCst);

    let id = add(&env, "saved even when the embedding server is down");
    assert_eq!(entry_ids(&env), [id]);
    assert!(vectors(&env).is_empty());
}

#[test]
fn reindex_fills_missing_refreshes_stale_and_deletes_orphans() {
    let env = CliTestEnv::new();
    let (mock, url) = start_mock();
    use_mock(&env, &url);

    // Saved while the server was down: no vector.
    mock.down.store(true, Ordering::SeqCst);
    let missing = add(&env, "saved while the embedding server was down");
    mock.down.store(false, Ordering::SeqCst);
    let stale = add(&env, "original wording");
    let gone = add(&env, "an entry removed behind the CLI's back");

    // Edit and delete in the file directly, as an older version would: a stale vector and an orphan.
    let path = env.home.path().join(".graphmind/memory/global.jsonl");
    let raw = std::fs::read_to_string(&path).unwrap();
    let kept: Vec<String> = raw
        .lines()
        .filter(|l| !l.contains(&gone))
        .map(|l| l.replace("original wording", "reworded text"))
        .collect();
    std::fs::write(&path, kept.join("\n") + "\n").unwrap();

    let dry = env.run_ok(&["memory", "reindex", "--dry-run"]);
    assert!(dry.contains("1 without a vector, 1 with a stale one"), "{dry}");
    assert!(dry.contains("1 vectors of deleted entries to delete"), "{dry}");
    assert_eq!(vectors(&env).len(), 2, "a dry run changes nothing");

    let before = mock.texts.load(Ordering::SeqCst);
    let out = env.run_ok(&["memory", "reindex"]);
    assert!(out.contains("2 embedded"), "{out}");
    assert!(out.contains("1 vectors of deleted entries deleted"), "{out}");
    assert!(out.contains("0 after"), "{out}");
    assert!(!out.contains("reworded text") && !out.contains("server was down"), "never prints entry text: {out}");
    assert_eq!(mock.texts.load(Ordering::SeqCst) - before, 2, "only the missing and stale entries are embedded");
    assert_eq!(
        vectors(&env),
        {
            let mut v = vec![(missing, "saved while the embedding server was down".to_string()), (stale, "reworded text".to_string())];
            v.sort();
            v
        }
    );
    let bytes = std::fs::read(db(&env)).unwrap();
    assert!(!bytes.windows(14).any(|w| w == b"behind the CLI"), "the orphan's text must not stay in free pages");

    let again = env.run_ok(&["memory", "reindex"]);
    assert!(again.contains("0 without a vector, 0 with a stale one"), "{again}");
}

#[test]
fn reindex_reports_failures_and_exits_1() {
    let env = CliTestEnv::new();
    let (mock, url) = start_mock();
    use_mock(&env, &url);
    mock.down.store(true, Ordering::SeqCst);
    add(&env, "never embedded");

    let out = env.run(&["memory", "reindex"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("0 embedded") && stdout.contains("1 failed"), "{stdout}");
}
