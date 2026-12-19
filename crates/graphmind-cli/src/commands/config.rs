//! `graphmind config`: the global settings checks and scripts need, as JSON in config.json's own
//! layout, so they never open config.json (it holds the embedding API keys). Read-only.

use graphmind_config::{read_config, GlobalConfig};
use serde_json::{json, Map, Value};

pub fn run() {
    match read_config() {
        Ok(config) => match serde_json::to_string_pretty(&public_view(&config)) {
            Ok(text) => println!("{text}"),
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        },
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
    }
}

/// An allowlist of `config`'s settings, laid out as in config.json: the embedding mode, model and
/// endpoint (scheme, host and port only), the memory settings, and each project's path. Never the
/// API keys or the licence.
pub fn public_view(config: &GlobalConfig) -> Value {
    let projects: Map<String, Value> = config
        .projects
        .iter()
        .map(|(slug, p)| (slug.clone(), json!({ "path": p.path })))
        .collect();
    json!({
        "embedding": {
            "mode": config.embedding.mode,
            "model": config.embedding.model,
            "openai_base_url": config.embedding.openai_base_url.as_deref().map(origin),
        },
        "memory": {
            "auto_promote_min_recalls": config.memory.auto_promote_min_recalls,
        },
        "projects": projects,
    })
}

/// `scheme://host[:port]/` of a URL: a user, password, path or query in it can carry a token.
fn origin(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if scheme.is_empty() {
        format!("{host}/")
    } else {
        format!("{scheme}://{host}/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphmind_config::{EmbeddingMode, ProjectConfig};

    #[test]
    fn keeps_api_keys_and_url_secrets_out() {
        let mut config = GlobalConfig::default();
        config.embedding.mode = EmbeddingMode::Openai;
        config.embedding.api_keys.openai = Some("test-openai-key".into());
        config.embedding.api_keys.voyage = Some("test-voyage-key".into());
        config.embedding.openai_base_url =
            Some("https://user:pw@ai.example.com:8443/v1?key=tok".into());
        let text = public_view(&config).to_string();
        for secret in [
            "test-openai-key",
            "test-voyage-key",
            "user",
            "pw",
            "tok",
            "api_keys",
            "license",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        assert!(
            text.contains(r#""openai_base_url":"https://ai.example.com:8443/""#),
            "{text}"
        );
    }

    #[test]
    fn mirrors_config_json_paths() {
        let mut config = GlobalConfig::default();
        config.memory.auto_promote_min_recalls = Some(0);
        let project: ProjectConfig = serde_json::from_value(json!({
            "slug": "a", "path": "/tmp/a", "registered": "", "last_build": null,
            "auto_watch": false, "languages": [], "exclude": []
        }))
        .expect("minimal project");
        config.projects.insert("a".into(), project);
        let v = public_view(&config);
        assert_eq!(v["embedding"]["mode"], "disabled");
        assert_eq!(v["embedding"]["openai_base_url"], Value::Null);
        assert_eq!(v["memory"]["auto_promote_min_recalls"], 0);
        assert_eq!(v["projects"]["a"]["path"], "/tmp/a");
        let unset = public_view(&GlobalConfig::default());
        assert_eq!(unset["memory"]["auto_promote_min_recalls"], Value::Null);
    }

    #[test]
    fn origin_cuts_to_scheme_host_port() {
        assert_eq!(
            origin("http://localhost:11434/v1"),
            "http://localhost:11434/"
        );
        assert_eq!(origin("http://127.0.0.1:8080"), "http://127.0.0.1:8080/");
        assert_eq!(origin("https://u:p@h.example/x?y#z"), "https://h.example/");
    }
}
