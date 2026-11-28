//! Integration tests: real hub server over HTTP and WebSocket.

mod common;

use std::time::Duration;

use cateye::api::chat_client::HubClient;
use cateye::api::hub::{ApiError, ChannelInfo, HubConfig};
use cateye::core::domain::{ChannelName, ChatMessage, NewMessage};
use cateye::core::ports::{ChatSink, PortError};
use common::{TOKEN, TestHub};
use serde_json::json;

fn ch(s: &str) -> ChannelName {
    ChannelName::parse(s).unwrap()
}

#[tokio::test]
async fn health_is_public_api_requires_token() {
    let hub = TestHub::start().await;
    let http = reqwest::Client::new();
    let r = http
        .get(format!("{}/health", hub.url))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.text().await.unwrap(), "ok");

    for auth in [None, Some("Bearer wrong-token-xxxxxxxxxxxx"), Some(TOKEN)] {
        let mut req = http.get(format!("{}/api/channels", hub.url));
        if let Some(a) = auth {
            req = req.header("Authorization", a);
        }
        let r = req.send().await.unwrap();
        assert_eq!(r.status(), 401, "{auth:?}");
        let e: ApiError = r.json().await.unwrap();
        assert_eq!(e.error, "unauthorized");
    }
    hub.stop().await;
}

#[tokio::test]
async fn post_list_and_channels() {
    let hub = TestHub::start().await;
    let c = HubClient::new(&hub.url, TOKEN);
    let m1 = c
        .post(&ch("sre"), &NewMessage::new("bob", "disk full").unwrap())
        .await
        .unwrap();
    let m2 = c
        .post(&ch("mgmt"), &NewMessage::new("carol", "status?").unwrap())
        .await
        .unwrap();
    c.post(&ch("sre"), &NewMessage::new("dave", "restarting").unwrap())
        .await
        .unwrap();
    assert!(m2.id > m1.id);

    let all = c.history(0, 100).await.unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(c.history(m1.id.0, 100).await.unwrap().len(), 2);
    assert_eq!(c.history(0, 1).await.unwrap().len(), 1);

    let http = reqwest::Client::new();
    let infos: Vec<ChannelInfo> = http
        .get(format!("{}/api/channels", hub.url))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(infos.len(), 2);
    assert_eq!(infos[0].name.as_str(), "mgmt");
    assert_eq!(infos[1].messages, 2);

    let sre: Vec<ChatMessage> = http
        .get(format!(
            "{}/api/channels/sre/messages?since=0&limit=10",
            hub.url
        ))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sre.len(), 2);
    hub.stop().await;
}

#[tokio::test]
async fn rejects_invalid_input() {
    let mut cfg = HubConfig::new(TOKEN);
    cfg.max_body_bytes = 1024;
    let hub = TestHub::start_with(cfg).await;
    let http = reqwest::Client::new();
    let post = |path: &str, body: serde_json::Value| {
        http.post(format!("{}{path}", hub.url))
            .bearer_auth(TOKEN)
            .json(&body)
            .send()
    };
    // invalid channel name
    let r = post(
        "/api/channels/BAD%20NAME/messages",
        json!({"author":"a","text":"b"}),
    )
    .await
    .unwrap();
    assert_eq!(r.status(), 400);
    let r = http
        .get(format!("{}/api/channels/BAD!/messages", hub.url))
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    // empty text / author fail newtype validation
    let r = post(
        "/api/channels/sre/messages",
        json!({"author":"a","text":"   "}),
    )
    .await
    .unwrap();
    assert_eq!(r.status(), 422);
    let r = post(
        "/api/channels/sre/messages",
        json!({"author":"","text":"x"}),
    )
    .await
    .unwrap();
    assert_eq!(r.status(), 422);
    // body too large
    let r = post(
        "/api/channels/sre/messages",
        json!({"author":"a","text":"x".repeat(3000)}),
    )
    .await
    .unwrap();
    assert_eq!(r.status(), 413);
    // client surfaces status errors
    let c = HubClient::new(&hub.url, "wrong-token-but-long-enough");
    let e = c
        .post(&ch("sre"), &NewMessage::new("a", "b").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(e, PortError::Status { status: 401, .. }));
    assert!(matches!(
        c.history(0, 1).await,
        Err(PortError::Status { status: 401, .. })
    ));
    assert!(matches!(
        c.subscribe(None, false).await,
        Err(PortError::Status { status: 401, .. })
    ));
    hub.stop().await;
}

#[tokio::test]
async fn websocket_replays_backlog_then_streams_live() {
    let hub = TestHub::start().await;
    let c = HubClient::new(&hub.url, TOKEN);
    for i in 0..3 {
        c.post(
            &ch("sre"),
            &NewMessage::new("bob", &format!("old {i}")).unwrap(),
        )
        .await
        .unwrap();
    }
    let mut replay = c.subscribe(Some(1), false).await.unwrap();
    let mut live = c.subscribe(None, false).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    c.post(&ch("db-team"), &NewMessage::new("alice", "new").unwrap())
        .await
        .unwrap();

    async fn recv(rx: &mut tokio::sync::mpsc::Receiver<ChatMessage>) -> ChatMessage {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap()
    }
    let a = recv(&mut replay).await;
    let b = recv(&mut replay).await;
    let n = recv(&mut replay).await;
    assert_eq!((a.id.0, b.id.0, n.id.0), (2, 3, 4));
    let l = recv(&mut live).await;
    assert_eq!(l.text.as_str(), "new");

    // closing the hub closes non-reconnecting subscriptions
    hub.stop().await;
    let end = tokio::time::timeout(Duration::from_secs(5), live.recv())
        .await
        .unwrap();
    assert!(end.is_none());
}

#[tokio::test]
async fn reconnecting_subscription_resumes_after_restart() {
    // Hub on a fixed port so we can restart it at the same address.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let start = |state: std::sync::Arc<cateye::api::hub::HubState>| async move {
        let l = tokio::net::TcpListener::bind(addr).await.unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let h = tokio::spawn(cateye::api::hub::serve(l, state, async {
            let _ = rx.await;
        }));
        (tx, h)
    };
    let state = cateye::api::hub::HubState::new(HubConfig::new(TOKEN));
    let (stop, h) = start(std::sync::Arc::clone(&state)).await;
    let url = format!("http://{addr}");
    let c = HubClient::new(&url, TOKEN);
    let mut rx = c.subscribe(None, true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    c.post(&ch("sre"), &NewMessage::new("bob", "one").unwrap())
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.text.as_str(), "one");

    let _ = stop.send(());
    let _ = h.await;
    // message stored while the server is down (same state) must be replayed after reconnect
    state
        .append(ch("sre"), NewMessage::new("bob", "two").unwrap())
        .await;
    let (stop2, h2) = start(std::sync::Arc::clone(&state)).await;
    let second = tokio::time::timeout(Duration::from_secs(15), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.text.as_str(), "two");
    drop(rx);
    let _ = stop2.send(());
    let _ = h2.await;
}
