use crate::engine::{EmbedError, EmbeddingEngine, NoopEngine};
use graphmind_config::config::{EmbeddingConfig, EmbeddingMode, GlobalConfig};

pub fn create_engine(config: &EmbeddingConfig) -> Result<Box<dyn EmbeddingEngine>, EmbedError> {
    let engine = create_base_engine(config)?;
    Ok(match config.query_prefix.as_deref().filter(|p| !p.is_empty()) {
        Some(prefix) => Box::new(QueryPrefixed { inner: engine, prefix: prefix.to_string() }),
        None => engine,
    })
}

/// The engine `config` describes, or `None` when embeddings are disabled or the engine can't be
/// built (a missing API key, say). For callers where semantic search is optional and FTS is the
/// fallback: the MCP tools and the CLI's memory re-indexing.
/// The engine for memory text and memory search queries: `engine_from_config`, or `None` when
/// `memory.embed` is false, so no memory text leaves the machine. Every memory embedding goes
/// through here.
pub fn memory_engine_from_config(config: &GlobalConfig) -> Option<Box<dyn EmbeddingEngine>> {
    if !config.memory.embeds() {
        return None;
    }
    engine_from_config(&config.embedding)
}

pub fn engine_from_config(config: &EmbeddingConfig) -> Option<Box<dyn EmbeddingEngine>> {
    if config.mode == EmbeddingMode::Disabled {
        return None;
    }
    create_engine(config).ok()
}

/// Adds `embedding.query_prefix` in front of search queries; documents pass through unchanged.
struct QueryPrefixed {
    inner: Box<dyn EmbeddingEngine>,
    prefix: String,
}

impl EmbeddingEngine for QueryPrefixed {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbedError> {
        self.inner.embed(text)
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, EmbedError> {
        self.inner.embed_query(&format!("{}{}", self.prefix, text))
    }
    fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
        self.inner.embed_batch(texts)
    }
    fn dimensions(&self) -> usize {
        self.inner.dimensions()
    }
    fn model_id(&self) -> &str {
        self.inner.model_id()
    }
    fn provider_name(&self) -> &str {
        self.inner.provider_name()
    }
    fn is_available(&self) -> bool {
        self.inner.is_available()
    }
}

fn create_base_engine(config: &EmbeddingConfig) -> Result<Box<dyn EmbeddingEngine>, EmbedError> {
    match config.mode {
        EmbeddingMode::Disabled => Ok(Box::new(NoopEngine)),
        EmbeddingMode::Local => {
            #[cfg(feature = "local")]
            {
                let model = config.model.as_deref();
                Ok(Box::new(crate::local::LocalEngine::new(model)?))
            }
            #[cfg(not(feature = "local"))]
            {
                Err(EmbedError::NotConfigured(
                    "Local embeddings not available (compiled without 'local' feature)".into(),
                ))
            }
        }
        EmbeddingMode::Openai => {
            let key = config
                .api_keys
                .openai
                .as_deref()
                .ok_or_else(|| EmbedError::NotConfigured("OpenAI API key not set".into()))?;
            let model = config.model.as_deref().unwrap_or("text-embedding-3-small");
            let base_url = config.openai_base_url.as_deref();
            let timeout = request_timeout(config.request_timeout_secs, base_url);
            Ok(Box::new(crate::openai::OpenAiEngine::new(key, model, base_url).with_timeout(timeout)))
        }
        EmbeddingMode::Voyage => {
            let key = config
                .api_keys
                .voyage
                .as_deref()
                .ok_or_else(|| EmbedError::NotConfigured("Voyage API key not set".into()))?;
            let model = config.model.as_deref().unwrap_or("voyage-code-3");
            let timeout = request_timeout(config.request_timeout_secs, None);
            Ok(Box::new(crate::voyage::VoyageEngine::new(key, model).with_timeout(timeout)))
        }
    }
}

/// Explicit setting wins; otherwise 300 s for a server on this machine (local models answer a
/// 256-text batch far slower than cloud APIs, especially on older laptops) and 30 s for the cloud.
pub fn request_timeout(configured_secs: Option<u64>, base_url: Option<&str>) -> std::time::Duration {
    if let Some(secs) = configured_secs {
        return std::time::Duration::from_secs(secs.max(1));
    }
    let local = base_url
        .and_then(|u| u.split("://").nth(1))
        .map(|rest| {
            let host = rest.split(['/', ':']).next().unwrap_or("");
            let host = if rest.starts_with('[') { rest.split(']').next().unwrap_or("").trim_start_matches('[') } else { host };
            matches!(host, "localhost" | "127.0.0.1" | "::1" | "0.0.0.0") || host.ends_with(".localhost")
        })
        .unwrap_or(false);
    std::time::Duration::from_secs(if local { 300 } else { 30 })
}

#[cfg(test)]
mod timeout_tests {
    use super::request_timeout;
    use std::time::Duration;

    #[test]
    fn defaults_by_host() {
        assert_eq!(request_timeout(None, None), Duration::from_secs(30));
        assert_eq!(request_timeout(None, Some("https://ai.mongodb.com/v1")), Duration::from_secs(30));
        assert_eq!(request_timeout(None, Some("http://127.0.0.1:11434/v1")), Duration::from_secs(300));
        assert_eq!(request_timeout(None, Some("http://localhost:11434/v1")), Duration::from_secs(300));
        assert_eq!(request_timeout(None, Some("http://[::1]:11434/v1")), Duration::from_secs(300));
    }

    #[test]
    fn explicit_setting_wins() {
        assert_eq!(request_timeout(Some(90), Some("http://127.0.0.1:11434/v1")), Duration::from_secs(90));
        assert_eq!(request_timeout(Some(0), None), Duration::from_secs(1));
    }
}

#[cfg(test)]
mod engine_from_config_tests {
    use super::engine_from_config;
    use graphmind_config::config::{EmbeddingConfig, EmbeddingMode};

    #[test]
    fn none_when_disabled_or_unbuildable() {
        assert!(engine_from_config(&EmbeddingConfig::default()).is_none(), "disabled by default");
        let no_key = EmbeddingConfig { mode: EmbeddingMode::Openai, ..Default::default() };
        assert!(engine_from_config(&no_key).is_none(), "no API key");
        let mut configured = no_key.clone();
        configured.api_keys.openai = Some("key".into());
        let engine = engine_from_config(&configured).expect("configured engine");
        assert_eq!(engine.provider_name(), "openai");
    }
}

#[cfg(test)]
mod query_prefix_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Records what reached the model, tagged with how it was sent.
    struct Recorder(Arc<Mutex<Vec<String>>>);
    impl EmbeddingEngine for Recorder {
        fn embed(&self, t: &str) -> Result<Vec<f32>, EmbedError> {
            self.0.lock().unwrap().push(format!("doc:{t}"));
            Ok(vec![1.0])
        }
        fn embed_query(&self, t: &str) -> Result<Vec<f32>, EmbedError> {
            self.0.lock().unwrap().push(format!("query:{t}"));
            Ok(vec![1.0])
        }
        fn embed_batch(&self, ts: &[&str]) -> Result<Vec<Vec<f32>>, EmbedError> {
            ts.iter().map(|t| self.embed(t)).collect()
        }
        fn dimensions(&self) -> usize { 1 }
        fn model_id(&self) -> &str { "rec" }
        fn provider_name(&self) -> &str { "test" }
        fn is_available(&self) -> bool { true }
    }

    #[test]
    fn prefix_applies_to_queries_only() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let wrapped = QueryPrefixed { inner: Box::new(Recorder(log.clone())), prefix: "search_query: ".into() };
        wrapped.embed_query("wallet balance").unwrap();
        wrapped.embed("fn getBalance()").unwrap();
        wrapped.embed_batch(&["a"]).unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            ["query:search_query: wallet balance", "doc:fn getBalance()", "doc:a"]
        );
    }
}
