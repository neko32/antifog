//! Client for the chat hub: HTTP posting/history and a WebSocket subscription.

use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest, http::HeaderValue};
use tracing::{debug, warn};

use crate::core::domain::{ChannelName, ChatMessage, NewMessage};
use crate::core::ports::{ChatSink, PortError};

/// HTTP + WebSocket client for the hub.
#[derive(Debug, Clone)]
pub struct HubClient {
    base_url: String,
    token: String,
    http: reqwest::Client,
}

fn transport(e: impl std::fmt::Display) -> PortError {
    PortError::Transport(e.to_string())
}

/// Converts `http(s)://host` to `ws(s)://host`.
#[must_use]
pub fn ws_url(base: &str, path_and_query: &str) -> String {
    let base = base.trim_end_matches('/');
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_owned()
    };
    format!("{ws}{path_and_query}")
}

impl HubClient {
    #[must_use]
    pub fn new(base_url: &str, token: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .expect("reqwest client builds with static config"),
        }
    }

    async fn check(resp: reqwest::Response) -> Result<reqwest::Response, PortError> {
        let status = resp.status();
        if status.is_success() {
            Ok(resp)
        } else {
            Err(PortError::Status {
                status: status.as_u16(),
                body: resp.text().await.unwrap_or_default(),
            })
        }
    }

    /// Fetches messages across all channels with id > `since`.
    ///
    /// # Errors
    /// Transport, status or decode errors.
    pub async fn history(&self, since: u64, limit: usize) -> Result<Vec<ChatMessage>, PortError> {
        let resp = self
            .http
            .get(format!(
                "{}/api/messages?since={since}&limit={limit}",
                self.base_url
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(transport)?;
        Self::check(resp)
            .await?
            .json()
            .await
            .map_err(|e| PortError::Decode(e.to_string()))
    }

    /// Opens a WebSocket subscription.
    ///
    /// * `since = Some(n)` replays messages with id > n first.
    /// * `reconnect = true` keeps reconnecting (resuming after the last seen id) until the
    ///   receiver is dropped; otherwise the receiver closes when the socket closes.
    ///
    /// # Errors
    /// Fails only if the *initial* connection cannot be established.
    pub async fn subscribe(
        &self,
        since: Option<u64>,
        reconnect: bool,
    ) -> Result<mpsc::Receiver<ChatMessage>, PortError> {
        let first = self.connect(since).await?;
        let (tx, rx) = mpsc::channel(1024);
        let me = self.clone();
        tokio::spawn(async move {
            let mut last = since;
            let mut ws = Some(first);
            let mut backoff = Duration::from_millis(500);
            loop {
                if let Some(stream) = ws.take()
                    && !pump(stream, &tx, &mut last).await
                {
                    return; // receiver dropped
                }
                if !reconnect || tx.is_closed() {
                    return;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(10));
                match me.connect(last.or(Some(0))).await {
                    Ok(s) => {
                        backoff = Duration::from_millis(500);
                        ws = Some(s);
                    }
                    Err(e) => warn!(error = %e, "hub reconnect failed"),
                }
            }
        });
        Ok(rx)
    }

    async fn connect(
        &self,
        since: Option<u64>,
    ) -> Result<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        PortError,
    > {
        let q = since.map(|s| format!("?since={s}")).unwrap_or_default();
        let mut req = ws_url(&self.base_url, &format!("/api/stream{q}"))
            .into_client_request()
            .map_err(transport)?;
        let auth = HeaderValue::from_str(&format!("Bearer {}", self.token)).map_err(transport)?;
        req.headers_mut().insert("Authorization", auth);
        let (stream, _) = tokio_tungstenite::connect_async(req)
            .await
            .map_err(|e| match e {
                tungstenite::Error::Http(resp) => PortError::Status {
                    status: resp.status().as_u16(),
                    body: String::new(),
                },
                other => transport(other),
            })?;
        Ok(stream)
    }
}

/// Forwards frames to `tx`. Returns `false` if the receiver was dropped.
async fn pump<S>(mut stream: S, tx: &mpsc::Sender<ChatMessage>, last: &mut Option<u64>) -> bool
where
    S: futures_util::Stream<Item = Result<tungstenite::Message, tungstenite::Error>> + Unpin,
{
    while let Some(frame) = stream.next().await {
        match frame {
            Ok(tungstenite::Message::Text(t)) => match serde_json::from_str::<ChatMessage>(&t) {
                Ok(m) => {
                    *last = Some(m.id.0);
                    if tx.send(m).await.is_err() {
                        return false;
                    }
                }
                Err(e) => warn!(error = %e, "invalid message frame dropped"),
            },
            Ok(tungstenite::Message::Close(_)) | Err(_) => break,
            Ok(other) => debug!(?other, "ignored frame"),
        }
    }
    true
}

impl ChatSink for HubClient {
    async fn post(
        &self,
        channel: &ChannelName,
        msg: &NewMessage,
    ) -> Result<ChatMessage, PortError> {
        let resp = self
            .http
            .post(format!(
                "{}/api/channels/{}/messages",
                self.base_url,
                channel.as_str()
            ))
            .bearer_auth(&self.token)
            .json(msg)
            .send()
            .await
            .map_err(transport)?;
        Self::check(resp)
            .await?
            .json()
            .await
            .map_err(|e| PortError::Decode(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;

    #[test]
    fn ws_url_conversion() {
        assert_eq!(ws_url("http://h:1/", "/x"), "ws://h:1/x");
        assert_eq!(ws_url("https://h", "/x"), "wss://h/x");
        assert_eq!(ws_url("ws://h", "/x"), "ws://h/x");
    }

    #[tokio::test]
    async fn pump_forwards_valid_frames_and_skips_bad() {
        let good =
            r#"{"id":5,"channel":"sre","author":"bob","text":"hi","ts":"2026-11-29T00:00:00Z"}"#;
        let frames: Vec<Result<tungstenite::Message, tungstenite::Error>> = vec![
            Ok(tungstenite::Message::Text("garbage".into())),
            Ok(tungstenite::Message::Ping(vec![].into())),
            Ok(tungstenite::Message::Text(good.into())),
            Ok(tungstenite::Message::Close(None)),
            Ok(tungstenite::Message::Text(good.into())),
        ];
        let (tx, mut rx) = mpsc::channel(8);
        let mut last = None;
        assert!(pump(stream::iter(frames), &tx, &mut last).await);
        assert_eq!(last, Some(5));
        assert_eq!(rx.recv().await.unwrap().id.0, 5);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn pump_reports_dropped_receiver() {
        let good =
            r#"{"id":1,"channel":"sre","author":"bob","text":"hi","ts":"2026-11-29T00:00:00Z"}"#;
        let frames: Vec<Result<tungstenite::Message, tungstenite::Error>> =
            vec![Ok(tungstenite::Message::Text(good.into()))];
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let mut last = None;
        assert!(!pump(stream::iter(frames), &tx, &mut last).await);
    }
}
