//! Ports (traits) for every external dependency so the core can be tested with mocks.

use std::future::Future;

use serde_json::Value;
use thiserror::Error;

use crate::core::domain::{ChannelName, ChatMessage, NewMessage};

/// Error returned by any port implementation.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PortError {
    #[error("transport error: {0}")]
    Transport(String),
    #[error("unexpected status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("decode error: {0}")]
    Decode(String),
}

/// A structured-output completion request.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonRequest {
    pub system: String,
    pub user: String,
    pub schema_name: String,
    pub schema: Value,
}

/// Chat LLM that returns JSON text constrained by a schema.
pub trait LlmClient: Send + Sync {
    fn complete_json(
        &self,
        req: &JsonRequest,
    ) -> impl Future<Output = Result<String, PortError>> + Send;
}

/// Text embedding model.
pub trait Embedder: Send + Sync {
    fn embed(
        &self,
        texts: &[String],
    ) -> impl Future<Output = Result<Vec<Vec<f32>>, PortError>> + Send;
}

/// Something that accepts chat posts (the hub).
pub trait ChatSink: Send + Sync {
    fn post(
        &self,
        channel: &ChannelName,
        msg: &NewMessage,
    ) -> impl Future<Output = Result<ChatMessage, PortError>> + Send;
}
