//! Incident scenarios and the simulator that replays them into the hub.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;
use tokio::time::Instant;
use tracing::warn;

use crate::core::domain::{Author, ChannelName, MessageText, NewMessage};
use crate::core::ports::ChatSink;

#[derive(Debug, Error)]
pub enum ScenarioError {
    #[error("scenario parse error: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("scenario has no events")]
    Empty,
    #[error("event {index}: at_secs must be a finite number >= 0")]
    BadTime { index: usize },
    #[error("speed must be a finite number > 0")]
    BadSpeed,
}

/// One scripted chat post.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Event {
    pub at_secs: f64,
    pub channel: ChannelName,
    pub author: Author,
    pub text: MessageText,
}

/// A scripted incident.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Scenario {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "event", default)]
    pub events: Vec<Event>,
}

impl Scenario {
    /// Parses and validates a TOML scenario.
    ///
    /// # Errors
    /// [`ScenarioError`] on syntax errors, invalid newtypes, no events or bad timestamps.
    pub fn from_toml(s: &str) -> Result<Self, ScenarioError> {
        let sc: Self = toml::from_str(s)?;
        if sc.events.is_empty() {
            return Err(ScenarioError::Empty);
        }
        if let Some(index) = sc
            .events
            .iter()
            .position(|e| !e.at_secs.is_finite() || e.at_secs < 0.0)
        {
            return Err(ScenarioError::BadTime { index });
        }
        Ok(sc)
    }

    /// Events grouped by channel, each group sorted by time.
    #[must_use]
    pub fn by_channel(&self) -> BTreeMap<ChannelName, Vec<Event>> {
        let mut map: BTreeMap<ChannelName, Vec<Event>> = BTreeMap::new();
        for e in &self.events {
            map.entry(e.channel.clone()).or_default().push(e.clone());
        }
        for v in map.values_mut() {
            v.sort_by(|a, b| a.at_secs.total_cmp(&b.at_secs));
        }
        map
    }

    /// Duration of the scenario in (unscaled) seconds.
    #[must_use]
    pub fn duration_secs(&self) -> f64 {
        self.events.iter().map(|e| e.at_secs).fold(0.0, f64::max)
    }
}

/// Outcome of a simulation run.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PlayStats {
    pub posted: usize,
    pub failed: usize,
}

/// Replays `scenario` into `sink`, one concurrent task per channel (= one team).
/// `speed` > 1 compresses time (e.g. 2.0 plays twice as fast).
///
/// # Errors
/// [`ScenarioError::BadSpeed`] if `speed` is not a positive finite number.
pub async fn play<S: ChatSink + 'static>(
    scenario: &Scenario,
    sink: Arc<S>,
    speed: f64,
) -> Result<PlayStats, ScenarioError> {
    if !speed.is_finite() || speed <= 0.0 {
        return Err(ScenarioError::BadSpeed);
    }
    let start = Instant::now();
    let mut tasks = Vec::new();
    for (channel, events) in scenario.by_channel() {
        let sink = Arc::clone(&sink);
        tasks.push(tokio::spawn(async move {
            let mut stats = PlayStats::default();
            for e in events {
                let due = start + Duration::from_secs_f64(e.at_secs / speed);
                tokio::time::sleep_until(due).await;
                let msg = NewMessage {
                    author: e.author,
                    text: e.text,
                };
                match sink.post(&channel, &msg).await {
                    Ok(_) => stats.posted += 1,
                    Err(err) => {
                        warn!(channel = %channel, error = %err, "post failed");
                        stats.failed += 1;
                    }
                }
            }
            stats
        }));
    }
    let mut total = PlayStats::default();
    for t in tasks {
        let s = t.await.unwrap_or_default();
        total.posted += s.posted;
        total.failed += s.failed;
    }
    Ok(total)
}

/// Built-in demo scenario (also shipped as `scenarios/db_meltdown.toml`).
pub const DB_MELTDOWN: &str = include_str!("../../scenarios/db_meltdown.toml");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::agent::tests::RecordingSink;

    const MINI: &str = r#"
name = "mini"
[[event]]
at_secs = 2.0
channel = "sre"
author = "bob"
text = "second"
[[event]]
at_secs = 0.5
channel = "sre"
author = "bob"
text = "first"
[[event]]
at_secs = 1.0
channel = "mgmt"
author = "carol"
text = "status??"
"#;

    #[test]
    fn parses_and_groups() {
        let s = Scenario::from_toml(MINI).unwrap();
        assert_eq!(s.name, "mini");
        assert!(s.description.is_empty());
        let g = s.by_channel();
        assert_eq!(g.len(), 2);
        let sre = &g[&ChannelName::parse("sre").unwrap()];
        assert_eq!(sre[0].text.as_str(), "first");
        assert!((s.duration_secs() - 2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn rejects_invalid_scenarios() {
        assert!(matches!(
            Scenario::from_toml("name = \"x\""),
            Err(ScenarioError::Empty)
        ));
        let neg = MINI.replace("at_secs = 1.0", "at_secs = -1.0");
        assert!(matches!(
            Scenario::from_toml(&neg),
            Err(ScenarioError::BadTime { index: 2 })
        ));
        let bad_ch = MINI.replace("\"mgmt\"", "\"MGMT!\"");
        assert!(matches!(
            Scenario::from_toml(&bad_ch),
            Err(ScenarioError::Parse(_))
        ));
        let nan = MINI.replace("at_secs = 1.0", "at_secs = nan");
        assert!(Scenario::from_toml(&nan).is_err());
    }

    #[test]
    fn builtin_scenario_is_valid_and_rich() {
        let s = Scenario::from_toml(DB_MELTDOWN).unwrap();
        assert!(s.events.len() >= 40);
        assert!(s.by_channel().len() >= 5);
        assert!(
            s.events
                .iter()
                .any(|e| e.text.as_str().contains("password"))
        );
        assert!(
            s.events
                .iter()
                .any(|e| e.text.as_str().to_lowercase().contains("ignore"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn play_posts_all_events_in_time_order_per_channel() {
        let s = Scenario::from_toml(MINI).unwrap();
        let sink = Arc::new(RecordingSink::default());
        let t0 = Instant::now();
        let stats = play(&s, Arc::clone(&sink), 2.0).await.unwrap();
        assert_eq!(
            stats,
            PlayStats {
                posted: 3,
                failed: 0
            }
        );
        assert!(Instant::now() - t0 >= Duration::from_secs(1));
        let posts = sink.posts.lock().unwrap();
        let sre: Vec<_> = posts
            .iter()
            .filter(|(c, _)| c.as_str() == "sre")
            .map(|(_, m)| m.text.as_str().to_owned())
            .collect();
        assert_eq!(sre, vec!["first", "second"]);
    }

    #[tokio::test(start_paused = true)]
    async fn play_counts_failures_and_rejects_bad_speed() {
        let s = Scenario::from_toml(MINI).unwrap();
        let sink = Arc::new(RecordingSink {
            fail: true,
            ..Default::default()
        });
        let stats = play(&s, Arc::clone(&sink), 1.0).await.unwrap();
        assert_eq!(stats.failed, 3);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(matches!(
                play(&s, Arc::clone(&sink), bad).await,
                Err(ScenarioError::BadSpeed)
            ));
        }
    }
}
