//! Command-line interface and subcommand wiring.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use tokio::net::TcpListener;
use tracing::info;

use crate::api::chat_client::HubClient;
use crate::api::hub::{self, HubConfig, HubState};
use crate::api::llm::{OpenAiCompatClient, OpenAiCompatEmbedder};
use crate::config::{HubToken, Speed, Threshold};
use crate::core::agent::{Agent, AgentConfig};
use crate::core::domain::{Author, ChannelName};
use crate::core::scenario::{self, Scenario};
use crate::core::window::FlushPolicy;
use crate::tui::{self, TuiState};

#[derive(Debug, Parser)]
#[command(
    name = "cateye",
    version,
    about = "🐱 Cateye — clears the fog of war during incidents"
)]
pub struct Cli {
    /// Base URL of the chat hub.
    #[arg(
        long,
        env = "CATEYE_HUB_URL",
        default_value = "http://127.0.0.1:7878",
        global = true
    )]
    pub hub_url: String,

    /// Shared bearer token for the hub (>= 16 chars).
    #[arg(long, env = "CATEYE_HUB_TOKEN", hide_env_values = true, global = true)]
    pub hub_token: Option<HubToken>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the Slack-like chat hub.
    Hub(HubArgs),
    /// Replay an incident scenario into the hub.
    Simulate(SimulateArgs),
    /// Run the Cateye agent.
    Agent(AgentArgs),
    /// Open the terminal viewer.
    Tui(TuiArgs),
}

#[derive(Debug, Args)]
pub struct HubArgs {
    #[arg(long, env = "CATEYE_HUB_BIND", default_value = "127.0.0.1:7878")]
    pub bind: String,
    #[arg(long, default_value_t = 10_000)]
    pub max_messages: usize,
}

#[derive(Debug, Args)]
pub struct SimulateArgs {
    /// Scenario TOML file (defaults to the built-in `db_meltdown`).
    #[arg(long)]
    pub scenario: Option<PathBuf>,
    /// Time compression factor (2 = twice as fast).
    #[arg(long, default_value = "1.0")]
    pub speed: Speed,
}

#[derive(Debug, Args)]
pub struct AgentArgs {
    #[arg(
        long,
        env = "CATEYE_LLM_BASE_URL",
        default_value = "http://localhost:1234/v1"
    )]
    pub llm_base_url: String,
    #[arg(long, env = "CATEYE_LLM_MODEL", default_value = "google/gemma-4-31b")]
    pub llm_model: String,
    #[arg(
        long,
        env = "CATEYE_EMBED_MODEL",
        default_value = "text-embedding-nomic-embed-text-v1.5"
    )]
    pub embed_model: String,
    /// Optional API key for the LLM endpoint (LM Studio does not need one).
    #[arg(long, env = "CATEYE_LLM_API_KEY", hide_env_values = true)]
    pub llm_api_key: Option<String>,
    #[arg(long, env = "CATEYE_LLM_TIMEOUT_SECS", default_value_t = 300)]
    pub llm_timeout_secs: u64,
    #[arg(long, env = "CATEYE_SUMMARY_CHANNEL", default_value = "cateye-summary")]
    pub summary_channel: ChannelName,
    #[arg(long, env = "CATEYE_INTERVAL_SECS", default_value_t = 30)]
    pub interval_secs: u64,
    #[arg(long, env = "CATEYE_MAX_MESSAGES", default_value_t = 20)]
    pub max_messages: usize,
    #[arg(long, env = "CATEYE_DEDUPE_THRESHOLD", default_value = "0.85")]
    pub dedupe_threshold: Threshold,
    /// Prefix prepended to texts before embedding (nomic task prefix).
    #[arg(long, env = "CATEYE_EMBED_PREFIX", default_value = "clustering: ")]
    pub embed_prefix: String,
    /// Language for report statements.
    #[arg(long, env = "CATEYE_REPORT_LANGUAGE", default_value = "English")]
    pub language: String,
    /// Exit when the hub stream closes instead of reconnecting.
    #[arg(long)]
    pub once: bool,
}

#[derive(Debug, Args)]
pub struct TuiArgs {
    #[arg(long, env = "CATEYE_SUMMARY_CHANNEL", default_value = "cateye-summary")]
    pub summary_channel: ChannelName,
}

impl AgentArgs {
    /// Builds the agent configuration from CLI arguments.
    #[must_use]
    pub fn agent_config(&self) -> AgentConfig {
        AgentConfig {
            summary_channel: self.summary_channel.clone(),
            self_author: Author::parse("cateye").expect("static"),
            policy: FlushPolicy {
                interval: Duration::from_secs(self.interval_secs.max(1)),
                max_messages: self.max_messages.max(1),
                ..FlushPolicy::default()
            },
            dedupe_threshold: self.dedupe_threshold.get(),
            embed_prefix: self.embed_prefix.clone(),
            language: self.language.clone(),
            ..AgentConfig::default()
        }
    }
}

fn token(cli: &Cli) -> Result<&HubToken> {
    cli.hub_token
        .as_ref()
        .context("CATEYE_HUB_TOKEN (or --hub-token) is required")
}

/// Runs the hub until Ctrl-C.
///
/// # Errors
/// Bind or server errors.
pub async fn run_hub(args: &HubArgs, token: &HubToken) -> Result<()> {
    let listener = TcpListener::bind(&args.bind)
        .await
        .with_context(|| format!("binding {}", args.bind))?;
    let mut cfg = HubConfig::new(token.expose());
    cfg.max_messages = args.max_messages.max(1);
    hub::serve(listener, HubState::new(cfg), async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

/// Loads the scenario and replays it.
///
/// # Errors
/// File, parse or speed errors.
pub async fn run_simulate(args: &SimulateArgs, client: HubClient) -> Result<scenario::PlayStats> {
    let text = match &args.scenario {
        Some(p) => {
            std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?
        }
        None => scenario::DB_MELTDOWN.to_owned(),
    };
    let sc = Scenario::from_toml(&text)?;
    info!(
        name = %sc.name,
        events = sc.events.len(),
        secs = sc.duration_secs() / args.speed.get(),
        "playing scenario"
    );
    let stats = scenario::play(&sc, Arc::new(client), args.speed.get()).await?;
    info!(
        posted = stats.posted,
        failed = stats.failed,
        "scenario finished"
    );
    Ok(stats)
}

/// Runs the agent against the hub and LM Studio.
///
/// # Errors
/// Fails if the initial hub subscription cannot be established.
pub async fn run_agent(args: &AgentArgs, client: HubClient) -> Result<u64> {
    let timeout = Duration::from_secs(args.llm_timeout_secs.max(1));
    let llm = OpenAiCompatClient::new(
        &args.llm_base_url,
        &args.llm_model,
        args.llm_api_key.clone(),
        timeout,
    );
    let embedder = OpenAiCompatEmbedder::new(
        &args.llm_base_url,
        &args.embed_model,
        args.llm_api_key.clone(),
        timeout,
    );
    let rx = client
        .subscribe(None, !args.once)
        .await
        .context("subscribing to hub stream")?;
    let cfg = args.agent_config();
    info!(model = %args.llm_model, summary = %cfg.summary_channel, "cateye agent watching");
    let mut agent = Agent::new(llm, embedder, client, cfg);
    agent.run(rx, Duration::from_secs(1)).await;
    Ok(agent.reports_produced())
}

/// Opens the TUI, replaying history first.
///
/// # Errors
/// Hub connection or terminal errors.
pub async fn run_tui(args: &TuiArgs, client: HubClient) -> Result<()> {
    let rx = client
        .subscribe(Some(0), true)
        .await
        .context("subscribing to hub stream")?;
    let st = TuiState::new(args.summary_channel.clone());
    tokio::task::spawn_blocking(move || tui::run_loop(st, rx)).await??;
    Ok(())
}

/// Dispatches a parsed command line.
///
/// # Errors
/// Any subcommand error.
pub async fn run(cli: Cli) -> Result<()> {
    let tok = token(&cli)?;
    let client = HubClient::new(&cli.hub_url, tok.expose());
    match &cli.command {
        Command::Hub(a) => run_hub(a, tok).await,
        Command::Simulate(a) => run_simulate(a, client).await.map(|_| ()),
        Command::Agent(a) => run_agent(a, client).await.map(|_| ()),
        Command::Tui(a) => run_tui(a, client).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOK: &str = "0123456789abcdef";

    #[test]
    fn parses_agent_defaults() {
        let cli = Cli::try_parse_from(["cateye", "--hub-token", TOK, "agent"]).unwrap();
        let Command::Agent(a) = &cli.command else {
            panic!("expected agent")
        };
        let cfg = a.agent_config();
        assert_eq!(cfg.summary_channel.as_str(), "cateye-summary");
        assert_eq!(cfg.policy.max_messages, 20);
        assert_eq!(cfg.policy.interval, Duration::from_secs(30));
        assert!((cfg.dedupe_threshold - 0.85).abs() < 1e-6);
        assert_eq!(cfg.embed_prefix, "clustering: ");
        assert!(!a.once);
        assert_eq!(token(&cli).unwrap().expose(), TOK);
    }

    #[test]
    fn rejects_bad_values() {
        assert!(Cli::try_parse_from(["cateye", "--hub-token", "short", "hub"]).is_err());
        assert!(Cli::try_parse_from(["cateye", "agent", "--summary-channel", "Bad Name"]).is_err());
        assert!(Cli::try_parse_from(["cateye", "simulate", "--speed", "0"]).is_err());
        assert!(Cli::try_parse_from(["cateye", "agent", "--dedupe-threshold", "2"]).is_err());
    }

    #[test]
    fn agent_config_clamps_zero() {
        let cli = Cli::try_parse_from([
            "cateye",
            "agent",
            "--interval-secs",
            "0",
            "--max-messages",
            "0",
            "--language",
            "Japanese",
            "--once",
        ])
        .unwrap();
        let Command::Agent(a) = &cli.command else {
            panic!()
        };
        let cfg = a.agent_config();
        assert_eq!(cfg.policy.interval, Duration::from_secs(1));
        assert_eq!(cfg.policy.max_messages, 1);
        assert_eq!(cfg.language, "Japanese");
    }

    #[tokio::test]
    async fn run_requires_token() {
        // Ensure env does not leak a token into this test.
        let cli = Cli {
            hub_url: "http://127.0.0.1:1".into(),
            hub_token: None,
            command: Command::Tui(TuiArgs {
                summary_channel: ChannelName::parse("x").unwrap(),
            }),
        };
        let e = run(cli).await.unwrap_err();
        assert!(e.to_string().contains("CATEYE_HUB_TOKEN"));
    }

    #[tokio::test]
    async fn simulate_reports_missing_file() {
        let args = SimulateArgs {
            scenario: Some(PathBuf::from("does/not/exist.toml")),
            speed: "1".parse().unwrap(),
        };
        let e = run_simulate(&args, HubClient::new("http://127.0.0.1:1", TOK))
            .await
            .unwrap_err();
        assert!(e.to_string().contains("reading"));
    }

    #[tokio::test]
    async fn agent_and_tui_fail_without_hub() {
        let cli = Cli::try_parse_from(["cateye", "--hub-token", TOK, "agent", "--once"]).unwrap();
        let Command::Agent(a) = &cli.command else {
            panic!()
        };
        assert!(
            run_agent(a, HubClient::new("http://127.0.0.1:1", TOK))
                .await
                .is_err()
        );
        let t = TuiArgs {
            summary_channel: ChannelName::parse("cateye-summary").unwrap(),
        };
        assert!(
            run_tui(&t, HubClient::new("http://127.0.0.1:1", TOK))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn hub_bind_error() {
        let args = HubArgs {
            bind: "not-an-address".into(),
            max_messages: 10,
        };
        assert!(
            run_hub(&args, &HubToken::parse(TOK).unwrap())
                .await
                .is_err()
        );
    }
}
