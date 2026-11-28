//! Integration tests: LM Studio clients against a wiremock server.

use std::time::Duration;

use cateye::api::llm::{OpenAiCompatClient, OpenAiCompatEmbedder};
use cateye::core::ports::{Embedder, JsonRequest, LlmClient, PortError};
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn req() -> JsonRequest {
    JsonRequest {
        system: "sys".into(),
        user: "usr".into(),
        schema_name: "fog_report".into(),
        schema: json!({"type": "object"}),
    }
}

fn client(server: &MockServer, key: Option<&str>) -> OpenAiCompatClient {
    OpenAiCompatClient::new(
        &format!("{}/v1/", server.uri()),
        "google/gemma-4-31b",
        key.map(str::to_owned),
        Duration::from_secs(2),
    )
}

#[tokio::test]
async fn chat_sends_structured_request_and_returns_content() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer k123"))
        .and(body_partial_json(json!({
            "model": "google/gemma-4-31b",
            "temperature": 0.0,
            "messages": [{"role": "system", "content": "sys"}, {"role": "user", "content": "usr"}],
            "response_format": {"type": "json_schema", "json_schema": {"name": "fog_report", "strict": true}}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": "{\"ok\":true}"}}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let out = client(&server, Some("k123"))
        .complete_json(&req())
        .await
        .unwrap();
    assert_eq!(out, "{\"ok\":true}");
}

#[tokio::test]
async fn chat_error_paths() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(503).set_body_string("model not loaded"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"choices": []})))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"choices": []}))
                .set_delay(Duration::from_secs(5)),
        )
        .mount(&server)
        .await;
    let c = client(&server, None);
    match c.complete_json(&req()).await {
        Err(PortError::Status { status, body }) => {
            assert_eq!(status, 503);
            assert_eq!(body, "model not loaded");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        c.complete_json(&req()).await,
        Err(PortError::Decode("empty completion".into()))
    );
    assert!(matches!(
        c.complete_json(&req()).await,
        Err(PortError::Decode(_))
    ));
    // timeout
    assert!(matches!(
        c.complete_json(&req()).await,
        Err(PortError::Transport(_))
    ));
}

#[tokio::test]
async fn embeddings_are_sorted_by_index() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(body_partial_json(
            json!({"model": "nomic", "input": ["a", "b"]}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [
                {"index": 1, "embedding": [0.0, 1.0]},
                {"index": 0, "embedding": [1.0, 0.0]}
            ]
        })))
        .mount(&server)
        .await;
    let e = OpenAiCompatEmbedder::new(
        &format!("{}/v1", server.uri()),
        "nomic",
        None,
        Duration::from_secs(2),
    );
    let v = e.embed(&["a".into(), "b".into()]).await.unwrap();
    assert_eq!(v, vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
    assert!(e.embed(&[]).await.unwrap().is_empty());
    // count mismatch
    let err = e.embed(&["a".into(), "b".into(), "c".into()]).await;
    assert!(err.is_err());
}

#[tokio::test]
async fn embeddings_count_mismatch_and_transport_error() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"index": 0, "embedding": [1.0]}]
        })))
        .mount(&server)
        .await;
    let e = OpenAiCompatEmbedder::new(
        &format!("{}/v1", server.uri()),
        "nomic",
        Some("key".into()),
        Duration::from_secs(2),
    );
    match e.embed(&["a".into(), "b".into()]).await {
        Err(PortError::Decode(msg)) => assert!(msg.contains("expected 2")),
        other => panic!("{other:?}"),
    }
    let dead =
        OpenAiCompatEmbedder::new("http://127.0.0.1:1/v1", "m", None, Duration::from_secs(2));
    assert!(matches!(
        dead.embed(&["a".into()]).await,
        Err(PortError::Transport(_))
    ));
}
