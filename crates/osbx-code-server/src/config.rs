//! Server configuration loaded from environment variables.

use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;

use osbx_code_proto::{AuthMode, BrainLlmConfig, BrainLlmProvider};

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub database_url: String,
    pub falkordb_url: String,
    pub auth_mode: AuthMode,
    pub auth_token: Option<String>,
    pub web_dist_dir: PathBuf,
    pub fastembed_cache_dir: PathBuf,
    pub embedder_mode: String,
    pub embedding_model: String,
    pub default_llm: Option<BrainLlmConfig>,
    pub brain_mcp_local_url: String,
}

impl ServerConfig {
    /// Load configuration from environment variables with sensible local defaults.
    pub fn from_env() -> anyhow::Result<Self> {
        let bind_raw = env::var("OSBX_CODE_BIND")
            .or_else(|_| env::var("OSBX_CODE_BIND_ADDR"))
            .unwrap_or_else(|_| "0.0.0.0:4100".to_owned());
        let bind_addr: SocketAddr = bind_raw
            .parse()
            .map_err(|e| anyhow::anyhow!("invalid bind address '{bind_raw}': {e}"))?;

        let database_url = env::var("DATABASE_URL").unwrap_or_else(|_| {
            "postgres://osbx_code:osbx_code_dev_password@127.0.0.1:5432/osbx_code".to_owned()
        });

        let falkordb_url =
            env::var("FALKORDB_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".to_owned());

        let auth_mode = match env::var("OSBX_CODE_AUTH_MODE")
            .unwrap_or_else(|_| "local".to_owned())
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "token" => AuthMode::Token,
            "oidc" => AuthMode::Oidc,
            _ => AuthMode::Local,
        };

        let auth_token = env::var("OSBX_CODE_AUTH_TOKEN")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());

        let web_dist_dir = env::var("OSBX_CODE_WEB_DIST")
            .or_else(|_| env::var("OSBX_CODE_STATIC_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("./web/dist"));

        let fastembed_cache_dir = env::var("FASTEMBED_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(".fastembed_cache"));

        let embedder_mode = env::var("OSBX_CODE_EMBEDDER")
            .unwrap_or_else(|_| "auto".to_owned())
            .trim()
            .to_ascii_lowercase();

        let embedding_model = env::var("OSBX_CODE_EMBEDDING_MODEL")
            .unwrap_or_else(|_| "BAAI/bge-small-en-v1.5".to_owned());

        let default_llm = Self::llm_from_env();

        let brain_mcp_local_url = env::var("OSBX_CODE_BRAIN_MCP_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:7420/mcp".to_owned());

        Ok(Self {
            bind_addr,
            database_url,
            falkordb_url,
            auth_mode,
            auth_token,
            web_dist_dir,
            fastembed_cache_dir,
            embedder_mode,
            embedding_model,
            default_llm,
            brain_mcp_local_url,
        })
    }

    fn llm_from_env() -> Option<BrainLlmConfig> {
        let provider_str = env::var("OSBX_CODE_LLM_PROVIDER").ok();
        let base_url = env::var("OSBX_CODE_LLM_BASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let api_key = env::var("OSBX_CODE_LLM_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let model = env::var("OSBX_CODE_LLM_MODEL")
            .ok()
            .filter(|s| !s.trim().is_empty());

        if provider_str.is_none() && base_url.is_none() && api_key.is_none() && model.is_none() {
            return None;
        }

        let provider = match provider_str
            .as_deref()
            .unwrap_or("openai_compatible")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "anthropic" => BrainLlmProvider::Anthropic,
            "ollama" => BrainLlmProvider::Ollama,
            _ => BrainLlmProvider::OpenAiCompatible,
        };

        let default_model = match provider {
            BrainLlmProvider::Anthropic => "claude-3-5-haiku-latest",
            BrainLlmProvider::Ollama => "llama3.1:8b",
            BrainLlmProvider::OpenAiCompatible => "gpt-4o-mini",
        };

        Some(BrainLlmConfig {
            provider,
            base_url,
            model: model.unwrap_or_else(|| default_model.to_owned()),
            api_key_ref: None,
            api_key,
            temperature: Some(0.1),
            max_tokens: Some(4096),
        })
    }
}
