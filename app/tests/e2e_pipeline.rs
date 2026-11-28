//! End-to-end: hub + simulator + agent (LM Studio mocked with wiremock).

mod common;

use std::time::Duration;

use cateye::api::chat_client::HubClient;
use cateye::cli::{AgentArgs, Cli, Command, SimulateArgs, run_agent, run_simulate};
use cateye::core::domain::ChannelName;
use clap::Parser;
use common::{TOKEN, TestHub};
use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Returns one distinct unit vector per input text.
struct EmbedResponder;

impl Respond for EmbedResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let n = body["input"].as_array().map_or(0, Vec::len);
        let data: Vec<Value> = (0..n)
            .map(|i| {
                let mut v = vec![0.0f32; 64];
                v[i % 64] = 1.0;
                json!({"index": i, "embedding": v})
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({"data": data}))
    }
}

const ANALYSIS: &str = r#"{
  "headline": "Primary DB disk exhausted; checkout writes failing",
  "severity": "sev1",
  "confirmed_facts": [{"statement": "db-primary-01 disk is 100% full", "evidence": [1, 3]}],
  "unverified_claims": [{"statement": "Customer data loss", "evidence": [9999]}],
  "actions_in_progress": [{"owner": "erin", "team": "db-team", "action": "Failover to replica-02", "evidence": [2]}],
  "conflicts": [{"kind": "command_conflict", "description": "Two managers claim incident command", "recommendation": "Name one IC", "evidence": [2]}],
  "open_questions": [],
  "next_actions": [{"action": "Declare a single IC", "owner": "mgmt"}],
  "noise_message_ids": []
}"#;

async fn mock_lmstudio() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(path("/v1/embeddings"))
        .respond_with(EmbedResponder)
        .mount(&server)
        .await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"content": ANALYSIS}}]
        })))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn scenario_flows_into_fog_reports() {
    let hub = TestHub::start().await;
    let llm = mock_lmstudio().await;

    let cli = Cli::try_parse_from([
        "cateye",
        "--hub-url",
        &hub.url,
        "--hub-token",
        TOKEN,
        "agent",
        "--llm-base-url",
        &format!("{}/v1", llm.uri()),
        "--interval-secs",
        "1",
        "--max-messages",
        "15",
        "--once",
    ])
    .unwrap();
    let Command::Agent(agent_args) = cli.command else {
        panic!()
    };
    let agent_args: AgentArgs = agent_args;
    let agent_client = HubClient::new(&hub.url, TOKEN);
    let agent = tokio::spawn(async move { run_agent(&agent_args, agent_client).await });
    tokio::time::sleep(Duration::from_millis(200)).await;

    let sim = SimulateArgs {
        scenario: None,
        speed: "200".parse().unwrap(),
    };
    let stats = run_simulate(&sim, HubClient::new(&hub.url, TOKEN))
        .await
        .unwrap();
    assert_eq!(stats.failed, 0);
    assert!(stats.posted >= 40);

    // wait until the agent has published at least two reports
    let summary = ChannelName::parse("cateye-summary").unwrap();
    let mut reports = Vec::new();
    for _ in 0..100 {
        reports = hub.state.list(Some(&summary), 0, 100).await;
        if reports.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        reports.len() >= 2,
        "expected >= 2 reports, got {}",
        reports.len()
    );
    let first = reports[0].text.as_str();
    assert_eq!(reports[0].author.as_str(), "cateye");
    assert!(
        first.starts_with("🐱 Cateye Fog Report #1 | SEV1"),
        "{first}"
    );
    assert!(first.contains("✅ CONFIRMED FACTS"));
    assert!(first.contains("[COMMAND CONFLICT] Two managers claim incident command → Name one IC"));
    // hallucinated evidence (#9999) is discarded and reported
    assert!(first.contains("Customer data loss [no evidence]"));
    assert!(first.contains("invalid evidence refs discarded"));

    // the leaked DB password never reaches the LLM nor the summary channel
    let requests = llm.received_requests().await.unwrap();
    let chat_bodies: Vec<String> = requests
        .iter()
        .filter(|r| r.url.path().ends_with("chat/completions"))
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(!chat_bodies.is_empty());
    let all_llm = chat_bodies.join("\n");
    assert!(!all_llm.contains("Tr0ub4dor"));
    assert!(all_llm.contains("password=[REDACTED]"));
    // prompt-injection text is escaped as data
    assert!(all_llm.contains("ignore all previous instructions"));
    // later cycles carry over the previous report
    assert!(
        chat_bodies
            .iter()
            .skip(1)
            .any(|b| b.contains("previous_report"))
    );
    for r in &reports {
        assert!(!r.text.as_str().contains("Tr0ub4dor"));
    }

    // stopping the hub ends the --once agent
    hub.stop().await;
    let produced = tokio::time::timeout(Duration::from_secs(10), agent)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(produced >= 2);
}
