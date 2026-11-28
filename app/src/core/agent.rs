//! The Cateye agent: ingest → redact → dedupe → analyse → validate → publish.

use std::collections::HashSet;
use std::time::Duration;

use jiff::Timestamp;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::{info, warn};

use crate::core::dedupe::{self, Cluster};
use crate::core::domain::{Author, ChannelName, ChatMessage, MessageId, MessageText, NewMessage};
use crate::core::ports::{ChatSink, Embedder, JsonRequest, LlmClient, PortError};
use crate::core::prompt;
use crate::core::redact::{contains_secret, redact};
use crate::core::report::{self, FogReport, ReportError, ReportStats};
use crate::core::window::{Batch, FlushPolicy, Window};

/// Agent configuration.
#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub summary_channel: ChannelName,
    pub self_author: Author,
    pub policy: FlushPolicy,
    /// Cosine similarity at or above which two messages are near-duplicates.
    pub dedupe_threshold: f32,
    /// Task prefix prepended before embedding (nomic-embed expects `clustering: `).
    pub embed_prefix: String,
    pub max_retries: u32,
    pub max_items: usize,
    pub language: String,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            summary_channel: ChannelName::parse("cateye-summary").expect("static"),
            self_author: Author::parse("cateye").expect("static"),
            policy: FlushPolicy::default(),
            // Tuned on db_meltdown with nomic-embed-text-v1.5 + "clustering: " prefix:
            // paraphrased duplicates score 0.80-0.96, unrelated messages <= 0.78.
            dedupe_threshold: 0.85,
            embed_prefix: "clustering: ".into(),
            max_retries: 2,
            max_items: 8,
            language: "English".into(),
        }
    }
}

/// Errors from one analysis cycle.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("nothing to analyse")]
    Empty,
    #[error("LLM call failed: {0}")]
    Llm(PortError),
    #[error("LLM output rejected: {0}")]
    Report(ReportError),
    #[error("publishing failed: {0}")]
    Publish(PortError),
}

/// The Cateye agent, generic over its ports for testability.
pub struct Agent<L, E, S> {
    llm: L,
    embedder: E,
    sink: S,
    cfg: AgentConfig,
    seq: u64,
    previous: Option<String>,
}

impl<L: LlmClient, E: Embedder, S: ChatSink> Agent<L, E, S> {
    pub fn new(llm: L, embedder: E, sink: S, cfg: AgentConfig) -> Self {
        Self {
            llm,
            embedder,
            sink,
            cfg,
            seq: 0,
            previous: None,
        }
    }

    #[must_use]
    pub fn config(&self) -> &AgentConfig {
        &self.cfg
    }

    /// Number of reports produced so far.
    #[must_use]
    pub fn reports_produced(&self) -> u64 {
        self.seq
    }

    async fn cluster(&self, msgs: &[ChatMessage]) -> Vec<Cluster> {
        let ids: Vec<MessageId> = msgs.iter().map(|m| m.id).collect();
        let texts: Vec<String> = msgs
            .iter()
            .map(|m| format!("{}{}", self.cfg.embed_prefix, m.text.as_str()))
            .collect();
        match self.embedder.embed(&texts).await {
            Ok(vecs) if vecs.len() == msgs.len() => {
                let items: Vec<(MessageId, Vec<f32>)> = ids.into_iter().zip(vecs).collect();
                dedupe::cluster(&items, self.cfg.dedupe_threshold)
            }
            Ok(_) => {
                warn!("embedding count mismatch; continuing without dedupe");
                dedupe::singletons(&ids)
            }
            Err(e) => {
                warn!(error = %e, "embedding failed; continuing without dedupe");
                dedupe::singletons(&ids)
            }
        }
    }

    /// Analyses one batch and returns a validated report (does not publish).
    ///
    /// # Errors
    /// [`AgentError::Empty`] for an empty batch; otherwise the last LLM / validation error
    /// after `max_retries` retries.
    pub async fn analyze(&mut self, batch: &Batch) -> Result<FogReport, AgentError> {
        if batch.messages.is_empty() {
            return Err(AgentError::Empty);
        }
        // 1. redact
        let mut redacted_messages = 0usize;
        let msgs: Vec<ChatMessage> = batch
            .messages
            .iter()
            .map(|m| {
                if contains_secret(m.text.as_str()) {
                    redacted_messages += 1;
                    let mut c = m.clone();
                    c.text = MessageText::parse(redact(m.text.as_str())).unwrap_or(c.text);
                    c
                } else {
                    m.clone()
                }
            })
            .collect();

        // 2. dedupe
        let clusters = self.cluster(&msgs).await;
        let duplicates = clusters.iter().map(|c| c.duplicates.len()).sum();

        // 3. analyse (with retries)
        let known: HashSet<MessageId> = msgs.iter().map(|m| m.id).collect();
        let req = JsonRequest {
            system: prompt::system_prompt(&self.cfg.language),
            user: prompt::user_prompt(&msgs, &clusters, self.previous.as_deref()),
            schema_name: "fog_report".into(),
            schema: report::analysis_schema(),
        };
        let mut last_err = AgentError::Empty;
        let mut analysis = None;
        for attempt in 0..=self.cfg.max_retries {
            match self.llm.complete_json(&req).await {
                Ok(content) => {
                    match report::parse_analysis(&content)
                        .and_then(|raw| report::validate(raw, &known, self.cfg.max_items))
                    {
                        Ok(a) => {
                            analysis = Some(a);
                            break;
                        }
                        Err(e) => {
                            warn!(attempt, error = %e, "LLM output rejected");
                            last_err = AgentError::Report(e);
                        }
                    }
                }
                Err(e) => {
                    warn!(attempt, error = %e, "LLM call failed");
                    last_err = AgentError::Llm(e);
                }
            }
        }
        let analysis = analysis.ok_or(last_err)?;

        // 4. assemble
        let channels: HashSet<&ChannelName> = msgs.iter().map(|m| &m.channel).collect();
        self.seq += 1;
        let report = FogReport {
            seq: self.seq,
            generated_at: Timestamp::now(),
            stats: ReportStats {
                messages: msgs.len(),
                duplicates,
                noise: analysis.noise.len(),
                dropped: batch.dropped,
                hallucinated_refs: analysis.hallucinated_refs,
                redacted_messages,
                channels: channels.len(),
            },
            analysis,
        };
        self.previous = Some(report.carry_over());
        Ok(report)
    }

    /// Posts a report to the summary channel.
    ///
    /// # Errors
    /// [`AgentError::Publish`] when the hub rejects the post.
    pub async fn publish(&self, report: &FogReport) -> Result<ChatMessage, AgentError> {
        self.post_text(&report.render()).await
    }

    async fn post_text(&self, text: &str) -> Result<ChatMessage, AgentError> {
        // Final defence: redact once more and clamp to the hub's max length.
        let mut body: String = redact(text);
        if body.chars().count() > MessageText::MAX_CHARS {
            body = body.chars().take(MessageText::MAX_CHARS - 1).collect();
            body.push('…');
        }
        let msg = NewMessage {
            author: self.cfg.self_author.clone(),
            text: MessageText::parse(body)
                .map_err(|e| AgentError::Publish(PortError::Decode(e.to_string())))?,
        };
        self.sink
            .post(&self.cfg.summary_channel, &msg)
            .await
            .map_err(AgentError::Publish)
    }

    /// Runs the ingest loop until `rx` closes, then flushes whatever remains.
    ///
    /// Failed analyses are re-queued and retried no sooner than one `policy.interval` later;
    /// a single degraded-mode notice is posted per failure streak.
    pub async fn run(&mut self, mut rx: mpsc::Receiver<ChatMessage>, tick: Duration) {
        let mut window = Window::new(
            self.cfg.policy.clone(),
            self.cfg.summary_channel.clone(),
            self.cfg.self_author.clone(),
        );
        let mut ticker = tokio::time::interval(tick);
        let mut retry_after: Option<Instant> = None;
        let mut notified = false;
        loop {
            let open = tokio::select! {
                m = rx.recv() => match m {
                    Some(m) => { window.push(m, Instant::now().into_std()); true }
                    None => false,
                },
                _ = ticker.tick() => true,
            };
            let now = Instant::now();
            let due = window.should_flush(now.into_std()) || (!open && !window.is_empty());
            let backoff = retry_after.is_some_and(|t| now < t) && open;
            if due && !backoff {
                let batch = window.drain();
                info!(messages = batch.messages.len(), "analysing batch");
                match self.cycle(&batch).await {
                    Ok(()) => {
                        retry_after = None;
                        notified = false;
                    }
                    Err(e) => {
                        warn!(error = %e, "cycle failed; re-queueing");
                        if !notified {
                            let _ = self
                                .post_text(&format!(
                                    "🐱 Cateye: analysis temporarily unavailable ({e}). {} messages queued for the next cycle.",
                                    batch.messages.len()
                                ))
                                .await;
                            notified = true;
                        }
                        if !open {
                            break;
                        }
                        window.requeue(batch, now.into_std());
                        retry_after = Some(now + self.cfg.policy.interval);
                    }
                }
            }
            if !open && window.is_empty() {
                break;
            }
        }
    }

    async fn cycle(&mut self, batch: &Batch) -> Result<(), AgentError> {
        let report = self.analyze(batch).await?;
        self.publish(&report).await?;
        info!(seq = report.seq, "fog report published");
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core::domain::MessageId;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    /// LLM mock returning scripted responses in order (last one repeats).
    #[derive(Clone, Default)]
    pub struct ScriptedLlm {
        pub responses: Arc<Mutex<VecDeque<Result<String, PortError>>>>,
        pub requests: Arc<Mutex<Vec<JsonRequest>>>,
    }

    impl ScriptedLlm {
        pub fn new(rs: Vec<Result<String, PortError>>) -> Self {
            Self {
                responses: Arc::new(Mutex::new(rs.into())),
                requests: Arc::default(),
            }
        }
    }

    impl LlmClient for ScriptedLlm {
        async fn complete_json(&self, req: &JsonRequest) -> Result<String, PortError> {
            self.requests.lock().unwrap().push(req.clone());
            let mut q = self.responses.lock().unwrap();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front()
                    .cloned()
                    .unwrap_or(Err(PortError::Transport("no script".into())))
            }
        }
    }

    /// Embedder mock: messages containing the same first word get identical vectors.
    #[derive(Clone, Default)]
    pub struct FakeEmbedder {
        pub fail: bool,
        pub short: bool,
    }

    impl Embedder for FakeEmbedder {
        async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, PortError> {
            if self.fail {
                return Err(PortError::Transport("down".into()));
            }
            let mut out: Vec<Vec<f32>> = texts
                .iter()
                .map(|t| {
                    let w = t
                        .trim_start_matches("clustering: ")
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_lowercase();
                    let h = w
                        .bytes()
                        .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)));
                    let mut v = vec![0.0f32; 16];
                    v[(h % 16) as usize] = 1.0;
                    v
                })
                .collect();
            if self.short {
                out.pop();
            }
            Ok(out)
        }
    }

    /// Sink mock recording posts.
    #[derive(Clone, Default)]
    pub struct RecordingSink {
        pub posts: Arc<Mutex<Vec<(ChannelName, NewMessage)>>>,
        pub fail: bool,
    }

    impl ChatSink for RecordingSink {
        async fn post(
            &self,
            channel: &ChannelName,
            msg: &NewMessage,
        ) -> Result<ChatMessage, PortError> {
            if self.fail {
                return Err(PortError::Status {
                    status: 500,
                    body: "boom".into(),
                });
            }
            let mut p = self.posts.lock().unwrap();
            p.push((channel.clone(), msg.clone()));
            Ok(ChatMessage {
                id: MessageId(1000 + p.len() as u64),
                channel: channel.clone(),
                author: msg.author.clone(),
                text: msg.text.clone(),
                ts: Timestamp::now(),
            })
        }
    }

    pub fn msg(id: u64, ch: &str, author: &str, text: &str) -> ChatMessage {
        ChatMessage {
            id: MessageId(id),
            channel: ChannelName::parse(ch).unwrap(),
            author: Author::parse(author).unwrap(),
            text: MessageText::parse(text).unwrap(),
            ts: Timestamp::now(),
        }
    }

    pub const GOOD: &str = r#"{"headline":"Disk full on primary","severity":"sev1",
      "confirmed_facts":[{"statement":"disk 100%","evidence":[1]}],
      "unverified_claims":[],"actions_in_progress":[],"conflicts":[],
      "open_questions":[],"next_actions":[],"noise_message_ids":[3]}"#;

    fn batch() -> Batch {
        Batch {
            messages: vec![
                msg(1, "sre", "bob", "disk full on primary"),
                msg(2, "db-team", "alice", "disk is 100% here too"),
                msg(3, "mgmt", "carol", "password=hunter2 PANIC"),
            ],
            dropped: 4,
        }
    }

    fn agent(
        llm: ScriptedLlm,
        emb: FakeEmbedder,
        sink: RecordingSink,
    ) -> Agent<ScriptedLlm, FakeEmbedder, RecordingSink> {
        Agent::new(llm, emb, sink, AgentConfig::default())
    }

    #[tokio::test]
    async fn analyze_happy_path() {
        let llm = ScriptedLlm::new(vec![Ok(GOOD.into())]);
        let mut a = agent(
            llm.clone(),
            FakeEmbedder::default(),
            RecordingSink::default(),
        );
        let r = a.analyze(&batch()).await.unwrap();
        assert_eq!(r.seq, 1);
        assert_eq!(r.stats.messages, 3);
        assert_eq!(r.stats.duplicates, 1); // "disk ..." twice
        assert_eq!(r.stats.redacted_messages, 1);
        assert_eq!(r.stats.noise, 1);
        assert_eq!(r.stats.dropped, 4);
        assert_eq!(r.stats.channels, 3);
        assert_eq!(a.reports_produced(), 1);
        let req = llm.requests.lock().unwrap()[0].clone();
        assert!(!req.user.contains("hunter2"));
        assert!(req.user.contains("dups=\"2\""));
        assert!(!req.user.contains("previous_report"));

        // second cycle carries over the previous report
        let _ = a.analyze(&batch()).await.unwrap();
        let req2 = llm.requests.lock().unwrap()[1].clone();
        assert!(req2.user.contains("<previous_report>"));
        assert!(req2.user.contains("Disk full on primary"));
    }

    #[tokio::test]
    async fn analyze_retries_then_succeeds() {
        let llm = ScriptedLlm::new(vec![
            Err(PortError::Transport("timeout".into())),
            Ok("not json".into()),
            Ok(GOOD.into()),
        ]);
        let mut a = agent(
            llm.clone(),
            FakeEmbedder::default(),
            RecordingSink::default(),
        );
        assert!(a.analyze(&batch()).await.is_ok());
        assert_eq!(llm.requests.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn analyze_gives_up_after_retries() {
        let llm = ScriptedLlm::new(vec![Ok(r#"{"headline":"","severity":"sev1"}"#.into())]);
        let mut a = agent(
            llm.clone(),
            FakeEmbedder::default(),
            RecordingSink::default(),
        );
        let e = a.analyze(&batch()).await.unwrap_err();
        assert!(matches!(e, AgentError::Report(_)));
        assert_eq!(llm.requests.lock().unwrap().len(), 3);
        assert_eq!(a.reports_produced(), 0);

        let llm = ScriptedLlm::new(vec![Err(PortError::Transport("down".into()))]);
        let mut a = agent(llm, FakeEmbedder::default(), RecordingSink::default());
        assert!(matches!(a.analyze(&batch()).await, Err(AgentError::Llm(_))));
    }

    #[tokio::test]
    async fn analyze_empty_batch() {
        let mut a = agent(
            ScriptedLlm::default(),
            FakeEmbedder::default(),
            RecordingSink::default(),
        );
        let e = a
            .analyze(&Batch {
                messages: vec![],
                dropped: 0,
            })
            .await
            .unwrap_err();
        assert!(matches!(e, AgentError::Empty));
        assert_eq!(e.to_string(), "nothing to analyse");
    }

    #[tokio::test]
    async fn embedding_failures_degrade_gracefully() {
        for emb in [
            FakeEmbedder {
                fail: true,
                short: false,
            },
            FakeEmbedder {
                fail: false,
                short: true,
            },
        ] {
            let llm = ScriptedLlm::new(vec![Ok(GOOD.into())]);
            let mut a = agent(llm, emb, RecordingSink::default());
            let r = a.analyze(&batch()).await.unwrap();
            assert_eq!(r.stats.duplicates, 0);
        }
    }

    #[tokio::test]
    async fn publish_posts_to_summary_channel() {
        let sink = RecordingSink::default();
        let llm = ScriptedLlm::new(vec![Ok(GOOD.into())]);
        let mut a = agent(llm, FakeEmbedder::default(), sink.clone());
        let r = a.analyze(&batch()).await.unwrap();
        a.publish(&r).await.unwrap();
        let posts = sink.posts.lock().unwrap();
        assert_eq!(posts[0].0.as_str(), "cateye-summary");
        assert_eq!(posts[0].1.author.as_str(), "cateye");
        assert!(posts[0].1.text.as_str().contains("Cateye Fog Report #1"));
        assert_eq!(a.config().max_items, 8);
    }

    #[tokio::test]
    async fn publish_truncates_and_reports_errors() {
        let sink = RecordingSink::default();
        let a = agent(
            ScriptedLlm::default(),
            FakeEmbedder::default(),
            sink.clone(),
        );
        a.post_text(&"x".repeat(5000)).await.unwrap();
        assert_eq!(
            sink.posts.lock().unwrap()[0]
                .1
                .text
                .as_str()
                .chars()
                .count(),
            MessageText::MAX_CHARS
        );
        assert!(matches!(
            a.post_text("   ").await,
            Err(AgentError::Publish(PortError::Decode(_)))
        ));
        let failing = agent(
            ScriptedLlm::default(),
            FakeEmbedder::default(),
            RecordingSink {
                fail: true,
                ..Default::default()
            },
        );
        let e = failing.post_text("hi").await.unwrap_err();
        assert!(e.to_string().starts_with("publishing failed"));
    }

    #[tokio::test(start_paused = true)]
    async fn run_flushes_on_close_and_ignores_own_posts() {
        let sink = RecordingSink::default();
        let llm = ScriptedLlm::new(vec![Ok(GOOD.into())]);
        let mut a = agent(llm.clone(), FakeEmbedder::default(), sink.clone());
        let (tx, rx) = mpsc::channel(16);
        tx.send(msg(1, "sre", "bob", "disk full")).await.unwrap();
        tx.send(msg(2, "cateye-summary", "cateye", "old report"))
            .await
            .unwrap();
        drop(tx);
        a.run(rx, Duration::from_secs(1)).await;
        assert_eq!(sink.posts.lock().unwrap().len(), 1);
        let req = &llm.requests.lock().unwrap()[0];
        assert!(!req.user.contains("old report"));
    }

    #[tokio::test(start_paused = true)]
    async fn run_flushes_on_count_and_backs_off_after_failure() {
        let sink = RecordingSink::default();
        let llm = ScriptedLlm::new(vec![
            Err(PortError::Transport("down".into())),
            Err(PortError::Transport("down".into())),
            Err(PortError::Transport("down".into())),
            Ok(GOOD.into()),
        ]);
        let mut cfg = AgentConfig::default();
        cfg.policy.max_messages = 2;
        cfg.policy.interval = Duration::from_secs(30);
        cfg.max_retries = 2;
        let mut a = Agent::new(llm.clone(), FakeEmbedder::default(), sink.clone(), cfg);
        let (tx, rx) = mpsc::channel(16);
        let handle = tokio::spawn(async move {
            a.run(rx, Duration::from_secs(1)).await;
            a
        });
        tx.send(msg(1, "sre", "bob", "disk full")).await.unwrap();
        tx.send(msg(2, "sre", "bob", "still full")).await.unwrap();
        // first cycle fails (3 attempts) -> degraded notice, backoff
        tokio::time::sleep(Duration::from_secs(5)).await;
        tx.send(msg(3, "sre", "bob", "more")).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(llm.requests.lock().unwrap().len(), 3, "backoff respected");
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(tx);
        let a = handle.await.unwrap();
        assert_eq!(a.reports_produced(), 1);
        let posts = sink.posts.lock().unwrap();
        assert_eq!(posts.len(), 2);
        assert!(posts[0].1.text.as_str().contains("temporarily unavailable"));
        assert!(posts[1].1.text.as_str().contains("msgs 3"));
    }

    #[tokio::test(start_paused = true)]
    async fn run_stops_when_final_flush_fails() {
        let sink = RecordingSink::default();
        let llm = ScriptedLlm::new(vec![Err(PortError::Transport("down".into()))]);
        let mut a = agent(llm, FakeEmbedder::default(), sink.clone());
        let (tx, rx) = mpsc::channel(4);
        tx.send(msg(1, "sre", "bob", "x")).await.unwrap();
        drop(tx);
        a.run(rx, Duration::from_secs(1)).await;
        assert_eq!(sink.posts.lock().unwrap().len(), 1);
    }
}
