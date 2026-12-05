//! Local 384-dimensional text embeddings via `fastembed` with a deterministic
//! offline hash/TF-IDF fallback embedder.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fastembed::{EmbeddingModel, InitOptions, TextEmbedding};
use sha2::{Digest, Sha256};

/// Vector dimensionality matching `vector(384)` in `migrations/0001_init.sql`.
pub const EMBEDDING_DIM: usize = 384;

#[async_trait]
pub trait Embedder: Send + Sync {
    fn model_name(&self) -> &str;
    fn dim(&self) -> usize {
        EMBEDDING_DIM
    }
    async fn embed_batch(&self, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>>;

    async fn embed_one(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let mut batch = self.embed_batch(&[text.to_owned()]).await?;
        batch
            .pop()
            .ok_or_else(|| anyhow::anyhow!("embedder returned empty batch"))
    }
}

/// Format a 384-dim f32 slice as a Postgres `pgvector` text literal (`[0.123,0.456,...]`).
pub fn format_pgvector(vec: &[f32]) -> String {
    let mut out = String::with_capacity(vec.len() * 11 + 2);
    out.push('[');
    for (i, val) in vec.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let clean = if val.is_finite() { *val } else { 0.0 };
        out.push_str(&format!("{clean:.6}"));
    }
    out.push(']');
    out
}

/// Cosine similarity between two equal-length vectors.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom == 0.0 { 0.0 } else { dot / denom }
}

/// Local ONNX embedder backed by `fastembed-rs` (384-dim `BAAI/bge-small-en-v1.5` or `AllMiniLML6V2`).
pub struct FastEmbedder {
    model_name: String,
    inner: Arc<Mutex<TextEmbedding>>,
}

impl FastEmbedder {
    pub fn try_new(model_name: &str, cache_dir: PathBuf) -> anyhow::Result<Self> {
        let model_enum = match model_name.trim().to_ascii_lowercase().as_str() {
            "allminilml6v2"
            | "all-minilm-l6-v2"
            | "sentence-transformers/all-minilm-l6-v2"
            | "minilm" => EmbeddingModel::AllMiniLML6V2,
            _ => EmbeddingModel::BGESmallENV15,
        };

        let opts = InitOptions::new(model_enum)
            .with_cache_dir(cache_dir)
            .with_show_download_progress(false);

        // Guard against dynamic ONNX Runtime library loading panics when libonnxruntime is absent.
        let init_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            TextEmbedding::try_new(opts)
        }));
        let engine = match init_result {
            Ok(Ok(engine)) => engine,
            Ok(Err(err)) => return Err(anyhow::anyhow!("fastembed init error: {err}")),
            Err(_) => {
                return Err(anyhow::anyhow!(
                    "fastembed ONNX runtime panicked during initialization (libonnxruntime unavailable)"
                ));
            }
        };

        Ok(Self {
            model_name: model_name.to_owned(),
            inner: Arc::new(Mutex::new(engine)),
        })
    }
}

#[async_trait]
impl Embedder for FastEmbedder {
    fn model_name(&self) -> &str {
        &self.model_name
    }

    async fn embed_batch(&self, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let owned = texts.to_vec();
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || {
            let guard = inner
                .lock()
                .map_err(|_| anyhow::anyhow!("fastembed mutex poisoned"))?;
            let vecs = guard.embed(owned, None)?;
            Ok(vecs)
        })
        .await
        .map_err(|e| anyhow::anyhow!("fastembed join error: {e}"))?
    }
}

/// Deterministic local 384-dimensional feature-hashing / TF-IDF-weighted fallback embedder.
/// Produces L2-normalized 384-dim vectors with strong lexical overlap similarity and zero
/// external runtime or network dependencies.
#[derive(Debug, Clone)]
pub struct HashEmbedder {
    model_name: String,
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self::new()
    }
}

impl HashEmbedder {
    pub fn new() -> Self {
        Self {
            model_name: "local-hash-tfidf-384".to_owned(),
        }
    }

    pub fn embed_sync(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0f32; EMBEDDING_DIM];
        let normalized = text.to_ascii_lowercase();
        let tokens: Vec<&str> = normalized
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .filter(|t| t.len() >= 2)
            .collect();

        if tokens.is_empty() {
            return vec;
        }

        // Token unigrams (weight 2.0) + bigrams (weight 1.5) + char trigrams (weight 0.5)
        for token in &tokens {
            let weight = 2.0 * (1.0 + (token.len().min(16) as f32).ln());
            accumulate_feature(&mut vec, b"tok:", token.as_bytes(), weight);

            let bytes = token.as_bytes();
            if bytes.len() >= 3 {
                for window in bytes.windows(3) {
                    accumulate_feature(&mut vec, b"tri:", window, 0.5);
                }
            }
        }

        for pair in tokens.windows(2) {
            let bigram = format!("{}_{}", pair[0], pair[1]);
            accumulate_feature(&mut vec, b"bi:", bigram.as_bytes(), 1.5);
        }

        // L2 normalize so cosine distance in pgvector behaves cleanly.
        let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > 0.0 {
            for v in &mut vec {
                *v /= norm;
            }
        }
        vec
    }
}

fn accumulate_feature(vec: &mut [f32], prefix: &[u8], feature: &[u8], weight: f32) {
    let mut hasher = Sha256::new();
    hasher.update(prefix);
    hasher.update(feature);
    let digest = hasher.finalize();

    // Project into two orthogonal signed buckets for smoother cosine geometry.
    let idx1 = u16::from_le_bytes([digest[0], digest[1]]) as usize % EMBEDDING_DIM;
    let sign1 = if digest[2] & 1 == 0 { 1.0 } else { -1.0 };
    vec[idx1] += sign1 * weight;

    let idx2 = u16::from_le_bytes([digest[3], digest[4]]) as usize % EMBEDDING_DIM;
    let sign2 = if digest[5] & 1 == 0 { 1.0 } else { -1.0 };
    vec[idx2] += sign2 * (weight * 0.5);
}

#[async_trait]
impl Embedder for HashEmbedder {
    fn model_name(&self) -> &str {
        &self.model_name
    }

    async fn embed_batch(&self, texts: &[String]) -> anyhow::Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|t| self.embed_sync(t)).collect())
    }
}

/// Build an `Embedder` based on `OSBX_CODE_EMBEDDER` (`mock` / `hash` / `fastembed` / `auto`).
/// Falls back automatically to `HashEmbedder` when `mock`/`hash` is requested or when
/// `fastembed` model download/runtime initialization is unavailable offline.
pub fn create_embedder(mode: &str, model_name: &str, cache_dir: PathBuf) -> Arc<dyn Embedder> {
    if matches!(mode, "mock" | "hash" | "fallback" | "offline") {
        tracing::info!(mode, "using deterministic local HashEmbedder (384-dim)");
        return Arc::new(HashEmbedder::new());
    }

    match FastEmbedder::try_new(model_name, cache_dir) {
        Ok(fe) => {
            tracing::info!(
                model = fe.model_name(),
                dim = EMBEDDING_DIM,
                "initialized FastEmbedder"
            );
            Arc::new(fe)
        }
        Err(err) => {
            tracing::warn!(
                error = %err,
                model = model_name,
                "FastEmbedder unavailable; falling back to deterministic 384-dim HashEmbedder"
            );
            Arc::new(HashEmbedder::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hash_embedder_is_deterministic_and_normalized() {
        let embedder = HashEmbedder::new();
        let v1 = embedder
            .embed_one("Axum WebSocket server for osbx-code")
            .await
            .unwrap();
        let v2 = embedder
            .embed_one("Axum WebSocket server for osbx-code")
            .await
            .unwrap();
        assert_eq!(v1.len(), EMBEDDING_DIM);
        assert_eq!(v1, v2);

        let norm: f32 = v1.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-4, "expected unit norm, got {norm}");
    }

    #[tokio::test]
    async fn hash_embedder_ranks_similar_texts_higher() {
        let embedder = HashEmbedder::new();
        let q = embedder
            .embed_one("FalkorDB OpenCypher graph query")
            .await
            .unwrap();
        let related = embedder
            .embed_one("FalkorDB Cypher knowledge graph query engine")
            .await
            .unwrap();
        let unrelated = embedder
            .embed_one("banana smoothie recipe with strawberries")
            .await
            .unwrap();

        let sim_related = cosine_similarity(&q, &related);
        let sim_unrelated = cosine_similarity(&q, &unrelated);
        assert!(
            sim_related > sim_unrelated + 0.2,
            "expected related ({sim_related}) > unrelated ({sim_unrelated})"
        );
    }

    #[test]
    fn pgvector_formatting_produces_bracketed_floats() {
        let formatted = format_pgvector(&[0.5, -0.25, f32::NAN]);
        assert_eq!(formatted, "[0.500000,-0.250000,0.000000]");
    }

    #[tokio::test]
    async fn create_embedder_mock_mode_works_offline() {
        let embedder = create_embedder("mock", "BAAI/bge-small-en-v1.5", PathBuf::from("/tmp"));
        assert_eq!(embedder.dim(), 384);
        let v = embedder.embed_one("hello world").await.unwrap();
        assert_eq!(v.len(), 384);
    }
}
