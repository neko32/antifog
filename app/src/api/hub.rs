//! Slack-like chat hub: in-memory channels, REST API and a WebSocket firehose.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, broadcast, watch};
use tracing::{info, warn};

use crate::core::domain::{ChannelName, ChatMessage, MessageId, NewMessage};

/// Hub limits and credentials.
#[derive(Debug, Clone)]
pub struct HubConfig {
    pub token: String,
    pub max_messages: usize,
    pub broadcast_capacity: usize,
    pub max_body_bytes: usize,
}

impl HubConfig {
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            max_messages: 10_000,
            broadcast_capacity: 1024,
            max_body_bytes: 16 * 1024,
        }
    }
}

/// Shared hub state.
pub struct HubState {
    cfg: HubConfig,
    store: RwLock<VecDeque<ChatMessage>>,
    next_id: AtomicU64,
    tx: broadcast::Sender<ChatMessage>,
    /// Flipped to `true` on shutdown so WebSocket streams close (upgraded connections are
    /// not tracked by axum's graceful shutdown).
    closing: watch::Sender<bool>,
}

impl HubState {
    #[must_use]
    pub fn new(cfg: HubConfig) -> Arc<Self> {
        let (tx, _) = broadcast::channel(cfg.broadcast_capacity);
        Arc::new(Self {
            cfg,
            store: RwLock::new(VecDeque::new()),
            next_id: AtomicU64::new(1),
            tx,
            closing: watch::channel(false).0,
        })
    }

    /// Stores and broadcasts a new message.
    pub async fn append(&self, channel: ChannelName, msg: NewMessage) -> ChatMessage {
        let mut store = self.store.write().await;
        // id allocation under the write lock keeps the store strictly ordered by id.
        let m = ChatMessage {
            id: MessageId(self.next_id.fetch_add(1, Ordering::Relaxed)),
            channel,
            author: msg.author,
            text: msg.text,
            ts: Timestamp::now(),
        };
        store.push_back(m.clone());
        while store.len() > self.cfg.max_messages {
            store.pop_front();
        }
        drop(store);
        let _ = self.tx.send(m.clone());
        m
    }

    /// Messages with id > `since`, optionally filtered by channel, at most `limit` (oldest first).
    pub async fn list(
        &self,
        channel: Option<&ChannelName>,
        since: u64,
        limit: usize,
    ) -> Vec<ChatMessage> {
        self.store
            .read()
            .await
            .iter()
            .filter(|m| m.id.0 > since && channel.is_none_or(|c| &m.channel == c))
            .take(limit)
            .cloned()
            .collect()
    }
}

/// Constant-time byte comparison (length is not secret).
#[must_use]
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn auth(State(state): State<Arc<HubState>>, req: Request, next: Next) -> Response {
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| ct_eq(t.as_bytes(), state.cfg.token.as_bytes()));
    if ok {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(ApiError::new("unauthorized")),
        )
            .into_response()
    }
}

/// JSON error body.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiError {
    pub error: String,
}

impl ApiError {
    fn new(s: impl Into<String>) -> Self {
        Self { error: s.into() }
    }
}

/// Lightweight handler error rendered as a JSON [`ApiError`].
#[derive(Debug)]
struct Failure(StatusCode, String);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(ApiError::new(self.1))).into_response()
    }
}

fn parse_channel(raw: &str) -> Result<ChannelName, Failure> {
    ChannelName::parse(raw).map_err(|e| Failure(StatusCode::BAD_REQUEST, e.to_string()))
}

/// Query string for list endpoints.
#[derive(Debug, Deserialize, Default)]
pub struct ListQuery {
    pub since: Option<u64>,
    pub limit: Option<usize>,
}

const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 1000;

impl ListQuery {
    fn bounds(&self) -> (u64, usize) {
        (
            self.since.unwrap_or(0),
            self.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
        )
    }
}

/// Channel summary returned by `GET /api/channels`.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelInfo {
    pub name: ChannelName,
    pub messages: usize,
    pub last_id: MessageId,
}

async fn health() -> &'static str {
    "ok"
}

async fn channels(State(state): State<Arc<HubState>>) -> Json<Vec<ChannelInfo>> {
    let store = state.store.read().await;
    let mut map: BTreeMap<&ChannelName, (usize, MessageId)> = BTreeMap::new();
    for m in store.iter() {
        let e = map.entry(&m.channel).or_insert((0, m.id));
        e.0 += 1;
        e.1 = m.id;
    }
    Json(
        map.into_iter()
            .map(|(name, (messages, last_id))| ChannelInfo {
                name: name.clone(),
                messages,
                last_id,
            })
            .collect(),
    )
}

async fn list_all(
    State(state): State<Arc<HubState>>,
    Query(q): Query<ListQuery>,
) -> Json<Vec<ChatMessage>> {
    let (since, limit) = q.bounds();
    Json(state.list(None, since, limit).await)
}

async fn list_channel(
    State(state): State<Arc<HubState>>,
    Path(channel): Path<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<ChatMessage>>, Failure> {
    let ch = parse_channel(&channel)?;
    let (since, limit) = q.bounds();
    Ok(Json(state.list(Some(&ch), since, limit).await))
}

async fn post_message(
    State(state): State<Arc<HubState>>,
    Path(channel): Path<String>,
    Json(body): Json<NewMessage>,
) -> Result<(StatusCode, Json<ChatMessage>), Failure> {
    let ch = parse_channel(&channel)?;
    Ok((StatusCode::CREATED, Json(state.append(ch, body).await)))
}

/// Query for the stream: replay backlog with id > `since` before going live.
#[derive(Debug, Deserialize, Default)]
pub struct StreamQuery {
    pub since: Option<u64>,
}

async fn stream(
    State(state): State<Arc<HubState>>,
    Query(q): Query<StreamQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| stream_socket(socket, state, q.since))
}

async fn stream_socket(mut socket: WebSocket, state: Arc<HubState>, since: Option<u64>) {
    // Subscribe first, then snapshot: no gap and duplicates are filtered by id.
    let mut rx = state.tx.subscribe();
    let mut closing = state.closing.subscribe();
    if *closing.borrow_and_update() {
        let _ = socket.send(WsMessage::Close(None)).await;
        return;
    }
    let mut last = since.unwrap_or(u64::MAX);
    if let Some(s) = since {
        last = s;
        for m in state.list(None, s, usize::MAX).await {
            last = m.id.0;
            if send_json(&mut socket, &m).await.is_err() {
                return;
            }
        }
    }
    loop {
        tokio::select! {
            r = rx.recv() => match r {
                Ok(m) => {
                    if last != u64::MAX && m.id.0 <= last {
                        continue;
                    }
                    if send_json(&mut socket, &m).await.is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    warn!(skipped = n, "websocket subscriber lagged");
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = closing.changed() => {
                let _ = socket.send(WsMessage::Close(None)).await;
                return;
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(WsMessage::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

async fn send_json(socket: &mut WebSocket, m: &ChatMessage) -> Result<(), axum::Error> {
    let text = serde_json::to_string(m).expect("ChatMessage serialises");
    socket.send(WsMessage::Text(text.into())).await
}

/// Builds the hub router.
pub fn router(state: Arc<HubState>) -> Router {
    let api = Router::new()
        .route("/api/channels", get(channels))
        .route("/api/messages", get(list_all))
        .route(
            "/api/channels/{channel}/messages",
            get(list_channel).post(post_message),
        )
        .route("/api/stream", get(stream))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth));
    Router::new()
        .route("/health", get(health))
        .merge(api)
        .layer(DefaultBodyLimit::max(state.cfg.max_body_bytes))
        .with_state(state)
}

/// Serves the hub on `listener` until `shutdown` resolves.
///
/// # Errors
/// Propagates I/O errors from the server.
pub async fn serve(
    listener: TcpListener,
    state: Arc<HubState>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    info!(addr = ?listener.local_addr().ok(), "chat hub listening");
    let closing = state.closing.clone();
    closing.send_replace(false);
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async move {
            shutdown.await;
            let _ = closing.send(true);
            info!("chat hub shutting down");
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ct_eq_works() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn list_query_bounds() {
        assert_eq!(ListQuery::default().bounds(), (0, DEFAULT_LIMIT));
        let q = ListQuery {
            since: Some(5),
            limit: Some(0),
        };
        assert_eq!(q.bounds(), (5, 1));
        let q = ListQuery {
            since: None,
            limit: Some(99_999),
        };
        assert_eq!(q.bounds().1, MAX_LIMIT);
    }

    #[tokio::test]
    async fn store_rotates_and_filters() {
        let mut cfg = HubConfig::new("t");
        cfg.max_messages = 3;
        let st = HubState::new(cfg);
        let sre = ChannelName::parse("sre").unwrap();
        let mg = ChannelName::parse("mgmt").unwrap();
        for i in 0..5 {
            let ch = if i % 2 == 0 { sre.clone() } else { mg.clone() };
            st.append(ch, NewMessage::new("bob", &format!("m{i}")).unwrap())
                .await;
        }
        let all = st.list(None, 0, 100).await;
        assert_eq!(
            all.iter().map(|m| m.id.0).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(st.list(Some(&sre), 0, 100).await.len(), 2);
        assert_eq!(st.list(None, 4, 100).await.len(), 1);
        assert_eq!(st.list(None, 0, 1).await.len(), 1);
    }
}
