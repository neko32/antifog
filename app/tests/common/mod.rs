#![allow(dead_code)]

use std::sync::Arc;

use cateye::api::hub::{self, HubConfig, HubState};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub const TOKEN: &str = "integration-test-token-0001";

pub struct TestHub {
    pub url: String,
    pub state: Arc<HubState>,
    shutdown: Option<oneshot::Sender<()>>,
    pub handle: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl TestHub {
    pub async fn start() -> Self {
        Self::start_with(HubConfig::new(TOKEN)).await
    }

    pub async fn start_with(cfg: HubConfig) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = HubState::new(cfg);
        let (tx, rx) = oneshot::channel();
        let handle = tokio::spawn(hub::serve(listener, Arc::clone(&state), async {
            let _ = rx.await;
        }));
        Self {
            url,
            state,
            shutdown: Some(tx),
            handle,
        }
    }

    pub async fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        let _ = self.handle.await;
    }
}
