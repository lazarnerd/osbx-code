//! Configurable async LLM client supporting OpenAI-compatible (`/v1/chat/completions`),
//! Anthropic (`/v1/messages`), and Ollama (`/api/chat`) APIs.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

use osbx_code_proto::{BrainLlmConfig, BrainLlmProvider};

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Clone)]
pub struct LlmClient {
    http: reqwest::Client,
    default_config: Option<BrainLlmConfig>,
}

impl LlmClient {
    pub fn new(default_config: Option<BrainLlmConfig>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            default_config,
        }
    }

    pub fn resolve_config<'a>(
        &'a self,
        override_cfg: Option<&'a BrainLlmConfig>,
    ) -> Option<BrainLlmConfig> {
        override_cfg
            .cloned()
            .or_else(|| self.default_config.clone())
    }

    /// Execute a chat completion request using either a Brain-specific LLM config
    /// or the server's default LLM config.
    pub async fn complete(
        &self,
        override_cfg: Option<&BrainLlmConfig>,
        system_prompt: &str,
        user_prompt: &str,
    ) -> AppResult<String> {
        let cfg = self
            .resolve_config(override_cfg)
            .ok_or_else(|| AppError::service_unavailable("no LLM provider configured"))?;

        match cfg.provider {
            BrainLlmProvider::OpenAiCompatible => {
                self.complete_openai(&cfg, system_prompt, user_prompt).await
            }
            BrainLlmProvider::Anthropic => {
                self.complete_anthropic(&cfg, system_prompt, user_prompt)
                    .await
            }
            BrainLlmProvider::Ollama => {
                self.complete_ollama(&cfg, system_prompt, user_prompt).await
            }
        }
    }

    async fn complete_openai(
        &self,
        cfg: &BrainLlmConfig,
        system_prompt: &str,
        user_prompt: &str,
    ) -> AppResult<String> {
        let base = cfg
            .base_url
            .as_deref()
            .unwrap_or("https://api.openai.com")
            .trim_end_matches('/');
        let url = if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        };

        let mut req = self.http.post(&url).json(&json!({
            "model": cfg.model,
            "temperature": cfg.temperature.unwrap_or(0.1),
            "max_tokens": cfg.max_tokens.unwrap_or(4096),
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt }
            ]
        }));

        if let Some(key) = resolve_api_key(cfg) {
            req = req.bearer_auth(key);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| AppError::bad_gateway(format!("OpenAI-compatible request failed: {e}")))?;

        let status = resp.status();
        let body: JsonValue = resp
            .json()
            .await
            .map_err(|e| AppError::bad_gateway(format!("invalid LLM JSON response: {e}")))?;

        if !status.is_success() {
            return Err(AppError::bad_gateway(format!(
                "OpenAI-compatible API returned {status}: {body}"
            )));
        }

        body.pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .ok_or_else(|| AppError::bad_gateway("missing choices[0].message.content in LLM reply"))
    }

    async fn complete_anthropic(
        &self,
        cfg: &BrainLlmConfig,
        system_prompt: &str,
        user_prompt: &str,
    ) -> AppResult<String> {
        let base = cfg
            .base_url
            .as_deref()
            .unwrap_or("https://api.anthropic.com")
            .trim_end_matches('/');
        let url = if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        };

        let api_key = resolve_api_key(cfg).ok_or_else(|| {
            AppError::service_unavailable("Anthropic API key missing in Brain LLM config")
        })?;

        let resp = self
            .http
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model": cfg.model,
                "max_tokens": cfg.max_tokens.unwrap_or(4096),
                "temperature": cfg.temperature.unwrap_or(0.1),
                "system": system_prompt,
                "messages": [
                    { "role": "user", "content": user_prompt }
                ]
            }))
            .send()
            .await
            .map_err(|e| AppError::bad_gateway(format!("Anthropic request failed: {e}")))?;

        let status = resp.status();
        let body: JsonValue = resp
            .json()
            .await
            .map_err(|e| AppError::bad_gateway(format!("invalid Anthropic JSON response: {e}")))?;

        if !status.is_success() {
            return Err(AppError::bad_gateway(format!(
                "Anthropic API returned {status}: {body}"
            )));
        }

        let mut out = String::new();
        if let Some(blocks) = body.get("content").and_then(|v| v.as_array()) {
            for block in blocks {
                if block.get("type").and_then(|t| t.as_str()) == Some("text")
                    && let Some(text) = block.get("text").and_then(|t| t.as_str())
                {
                    out.push_str(text);
                }
            }
        }
        if out.is_empty() {
            return Err(AppError::bad_gateway(
                "Anthropic API returned empty content blocks",
            ));
        }
        Ok(out)
    }

    async fn complete_ollama(
        &self,
        cfg: &BrainLlmConfig,
        system_prompt: &str,
        user_prompt: &str,
    ) -> AppResult<String> {
        let base = cfg
            .base_url
            .as_deref()
            .unwrap_or("http://127.0.0.1:11434")
            .trim_end_matches('/');
        let url = format!("{base}/api/chat");

        let resp = self
            .http
            .post(&url)
            .json(&json!({
                "model": cfg.model,
                "stream": false,
                "options": {
                    "temperature": cfg.temperature.unwrap_or(0.1)
                },
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_prompt }
                ]
            }))
            .send()
            .await
            .map_err(|e| AppError::bad_gateway(format!("Ollama request failed: {e}")))?;

        let status = resp.status();
        let body: JsonValue = resp
            .json()
            .await
            .map_err(|e| AppError::bad_gateway(format!("invalid Ollama JSON response: {e}")))?;

        if !status.is_success() {
            return Err(AppError::bad_gateway(format!(
                "Ollama API returned {status}: {body}"
            )));
        }

        body.pointer("/message/content")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .ok_or_else(|| AppError::bad_gateway("missing message.content in Ollama reply"))
    }
}

fn resolve_api_key(cfg: &BrainLlmConfig) -> Option<String> {
    if let Some(key) = cfg
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(key.to_owned());
    }
    if let Some(env_name) = cfg
        .api_key_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return std::env::var(env_name)
            .ok()
            .filter(|s| !s.trim().is_empty());
    }
    None
}

/// Extract a JSON value from an LLM reply that may wrap JSON in markdown code fences.
pub fn extract_json_from_llm(raw: &str) -> Option<JsonValue> {
    let trimmed = raw.trim();
    if let Ok(val) = serde_json::from_str::<JsonValue>(trimmed) {
        return Some(val);
    }

    // Look for ```json ... ``` or ``` ... ``` fenced blocks.
    if let Some(start) = trimmed.find("```") {
        let rest = &trimmed[start + 3..];
        let body = rest.find('\n').map(|idx| &rest[idx + 1..]).unwrap_or(rest);
        if let Some(end) = body.rfind("```") {
            let candidate = body[..end].trim();
            if let Ok(val) = serde_json::from_str::<JsonValue>(candidate) {
                return Some(val);
            }
        }
    }

    // Fallback: slice outermost `{ ... }`
    let first_brace = trimmed.find('{')?;
    let last_brace = trimmed.rfind('}')?;
    if last_brace > first_brace {
        return serde_json::from_str::<JsonValue>(&trimmed[first_brace..=last_brace]).ok();
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_json_from_fenced_llm_output() {
        let reply = "Here is the graph:\n```json\n{\"nodes\": [{\"id\": \"repo:app\"}], \"edges\": []}\n```\n";
        let val = extract_json_from_llm(reply).expect("should parse JSON");
        assert_eq!(val["nodes"][0]["id"], "repo:app");
    }

    #[test]
    fn extracts_raw_json_with_surrounding_prose() {
        let reply = "Summary: {\"ok\": true, \"count\": 3} done.";
        let val = extract_json_from_llm(reply).expect("should parse JSON");
        assert_eq!(val["count"], 3);
    }
}
