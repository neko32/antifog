//! OpenAI-compatible (LM Studio) chat-completion and embedding clients.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::core::ports::{Embedder, JsonRequest, LlmClient, PortError};

fn endpoint(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path)
}

fn build_http(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .expect("reqwest client builds with static config")
}

async fn post_json<T: for<'de> Deserialize<'de>>(
    http: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
    body: &serde_json::Value,
) -> Result<T, PortError> {
    let mut req = http.post(url).json(body);
    if let Some(k) = api_key {
        req = req.bearer_auth(k);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| PortError::Transport(e.to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(PortError::Status {
            status: status.as_u16(),
            body: body.chars().take(500).collect(),
        });
    }
    resp.json::<T>()
        .await
        .map_err(|e| PortError::Decode(e.to_string()))
}

/// Chat completion client for LM Studio's `/v1/chat/completions`.
#[derive(Debug, Clone)]
pub struct OpenAiCompatClient {
    http: reqwest::Client,
    base_url: String,
    model: String,
    api_key: Option<String>,
    temperature: f32,
}

impl OpenAiCompatClient {
    #[must_use]
    pub fn new(base_url: &str, model: &str, api_key: Option<String>, timeout: Duration) -> Self {
        Self {
            http: build_http(timeout),
            base_url: base_url.to_owned(),
            model: model.to_owned(),
            api_key,
            temperature: 0.0,
        }
    }
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}
#[derive(Deserialize)]
struct Choice {
    message: ChoiceMessage,
}
#[derive(Deserialize)]
struct ChoiceMessage {
    content: Option<String>,
}

impl LlmClient for OpenAiCompatClient {
    async fn complete_json(&self, req: &JsonRequest) -> Result<String, PortError> {
        let body = json!({
            "model": self.model,
            "temperature": self.temperature,
            "messages": [
                {"role": "system", "content": req.system},
                {"role": "user", "content": req.user}
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": req.schema_name, "strict": true, "schema": req.schema}
            }
        });
        let url = endpoint(&self.base_url, "chat/completions");
        let resp: ChatResponse =
            post_json(&self.http, &url, self.api_key.as_deref(), &body).await?;
        resp.choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| PortError::Decode("empty completion".into()))
    }
}

/// Embedding client for `/v1/embeddings`.
#[derive(Debug, Clone)]
pub struct OpenAiCompatEmbedder {
    http: reqwest::Client,
    base_url: String,
    model: String,
    api_key: Option<String>,
}

impl OpenAiCompatEmbedder {
    #[must_use]
    pub fn new(base_url: &str, model: &str, api_key: Option<String>, timeout: Duration) -> Self {
        Self {
            http: build_http(timeout),
            base_url: base_url.to_owned(),
            model: model.to_owned(),
            api_key,
        }
    }
}

#[derive(Deserialize)]
struct EmbedResponse {
    data: Vec<EmbedItem>,
}
#[derive(Deserialize)]
struct EmbedItem {
    #[serde(default)]
    index: usize,
    embedding: Vec<f32>,
}

impl Embedder for OpenAiCompatEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, PortError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({"model": self.model, "input": texts});
        let url = endpoint(&self.base_url, "embeddings");
        let mut resp: EmbedResponse =
            post_json(&self.http, &url, self.api_key.as_deref(), &body).await?;
        if resp.data.len() != texts.len() {
            return Err(PortError::Decode(format!(
                "expected {} embeddings, got {}",
                texts.len(),
                resp.data.len()
            )));
        }
        resp.data.sort_by_key(|d| d.index);
        Ok(resp.data.into_iter().map(|d| d.embedding).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_joins_paths() {
        assert_eq!(
            endpoint("http://x/v1/", "embeddings"),
            "http://x/v1/embeddings"
        );
        assert_eq!(
            endpoint("http://x/v1", "chat/completions"),
            "http://x/v1/chat/completions"
        );
    }
}
