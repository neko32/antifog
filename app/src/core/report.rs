//! LLM output DTO, validation into a typed [`FogReport`], and rendering.

use std::collections::HashSet;
use std::fmt::Write as _;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::core::domain::{MessageId, Severity, Statement, ValidationError};
use crate::core::redact::redact;

/// Errors turning LLM output into a report. All of them trigger a retry.
#[derive(Debug, Error)]
pub enum ReportError {
    #[error("LLM output is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("LLM output failed validation: {0}")]
    Invalid(#[from] ValidationError),
}

// ---------------------------------------------------------------------------
// Raw DTO (lenient: everything optional, evidence accepts ints or "#12" strings)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RawClaim {
    pub statement: String,
    pub evidence: Vec<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RawAction {
    pub owner: String,
    pub team: String,
    pub action: String,
    pub evidence: Vec<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RawConflict {
    pub kind: String,
    pub description: String,
    pub recommendation: String,
    pub evidence: Vec<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RawNextAction {
    pub action: String,
    pub owner: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RawAnalysis {
    pub headline: String,
    pub severity: String,
    pub confirmed_facts: Vec<RawClaim>,
    pub unverified_claims: Vec<RawClaim>,
    pub actions_in_progress: Vec<RawAction>,
    pub conflicts: Vec<RawConflict>,
    pub open_questions: Vec<RawClaim>,
    pub next_actions: Vec<RawNextAction>,
    pub noise_message_ids: Vec<Value>,
}

/// Parses the LLM's message content. Tolerates Markdown code fences / prose around the JSON.
///
/// # Errors
/// Returns [`ReportError::Json`] when no JSON object can be parsed.
pub fn parse_analysis(content: &str) -> Result<RawAnalysis, ReportError> {
    let slice = match (content.find('{'), content.rfind('}')) {
        (Some(s), Some(e)) if e > s => &content[s..=e],
        _ => content,
    };
    Ok(serde_json::from_str(slice)?)
}

/// JSON schema handed to LM Studio's `response_format: json_schema`.
#[must_use]
pub fn analysis_schema() -> Value {
    let evidence = json!({"type": "array", "items": {"type": "integer", "minimum": 1}});
    let claim = json!({
        "type": "object",
        "properties": {"statement": {"type": "string"}, "evidence": evidence},
        "required": ["statement", "evidence"]
    });
    json!({
        "type": "object",
        "properties": {
            "headline": {"type": "string"},
            "severity": {"type": "string", "enum": Severity::ALL},
            "confirmed_facts": {"type": "array", "items": claim},
            "unverified_claims": {"type": "array", "items": claim},
            "actions_in_progress": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "owner": {"type": "string"}, "team": {"type": "string"},
                    "action": {"type": "string"}, "evidence": evidence
                },
                "required": ["owner", "team", "action", "evidence"]
            }},
            "conflicts": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "kind": {"type": "string", "enum": ConflictKind::ALL},
                    "description": {"type": "string"},
                    "recommendation": {"type": "string"},
                    "evidence": evidence
                },
                "required": ["kind", "description", "recommendation", "evidence"]
            }},
            "open_questions": {"type": "array", "items": claim},
            "next_actions": {"type": "array", "items": {
                "type": "object",
                "properties": {"action": {"type": "string"}, "owner": {"type": "string"}},
                "required": ["action", "owner"]
            }},
            "noise_message_ids": evidence
        },
        "required": [
            "headline", "severity", "confirmed_facts", "unverified_claims",
            "actions_in_progress", "conflicts", "open_questions", "next_actions",
            "noise_message_ids"
        ]
    })
}

// ---------------------------------------------------------------------------
// Validated model
// ---------------------------------------------------------------------------

/// Type of coordination problem detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    DuplicateWork,
    Contradiction,
    CommandConflict,
    Other,
}

impl ConflictKind {
    pub const ALL: [&'static str; 4] = [
        "duplicate_work",
        "contradiction",
        "command_conflict",
        "other",
    ];

    /// Lenient parse; unknown kinds become [`ConflictKind::Other`].
    #[must_use]
    pub fn parse_lenient(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "duplicate_work" => Self::DuplicateWork,
            "contradiction" => Self::Contradiction,
            "command_conflict" => Self::CommandConflict,
            _ => Self::Other,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::DuplicateWork => "DUPLICATE WORK",
            Self::Contradiction => "CONTRADICTION",
            Self::CommandConflict => "COMMAND CONFLICT",
            Self::Other => "OTHER",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub statement: Statement,
    pub evidence: Vec<MessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionItem {
    pub owner: Option<Statement>,
    pub team: Option<Statement>,
    pub action: Statement,
    pub evidence: Vec<MessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub kind: ConflictKind,
    pub description: Statement,
    pub recommendation: Option<Statement>,
    pub evidence: Vec<MessageId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextAction {
    pub action: Statement,
    pub owner: Option<Statement>,
}

/// Counters shown in the report header.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportStats {
    pub messages: usize,
    pub duplicates: usize,
    pub noise: usize,
    pub dropped: usize,
    pub hallucinated_refs: usize,
    pub redacted_messages: usize,
    pub channels: usize,
}

/// Validated analysis content (no metadata yet).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Analysis {
    pub headline: Statement,
    pub severity: Severity,
    pub confirmed_facts: Vec<Claim>,
    pub unverified_claims: Vec<Claim>,
    pub actions_in_progress: Vec<ActionItem>,
    pub conflicts: Vec<Conflict>,
    pub open_questions: Vec<Claim>,
    pub next_actions: Vec<NextAction>,
    pub noise: Vec<MessageId>,
    /// Evidence ids that referenced messages not in the analysed window.
    pub hallucinated_refs: usize,
}

/// The final report posted to the summary channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FogReport {
    pub seq: u64,
    pub generated_at: Timestamp,
    pub analysis: Analysis,
    pub stats: ReportStats,
}

struct EvidenceChecker<'a> {
    known: &'a HashSet<MessageId>,
    hallucinated: usize,
}

impl EvidenceChecker<'_> {
    fn check(&mut self, raw: &[Value]) -> Vec<MessageId> {
        let mut out: Vec<MessageId> = Vec::new();
        for v in raw {
            let id = match v {
                Value::Number(n) => n.as_u64(),
                Value::String(s) => s.trim().trim_start_matches('#').parse::<u64>().ok(),
                _ => None,
            };
            match id.map(MessageId) {
                Some(id) if self.known.contains(&id) => {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
                _ => self.hallucinated += 1,
            }
        }
        out
    }
}

fn opt_statement(s: &str) -> Option<Statement> {
    Statement::parse(redact(s)).ok()
}

/// Removes a leading `[sevN]` tag the model sometimes echoes from the carry-over context.
fn strip_severity_tag(s: &str) -> &str {
    let t = s.trim_start();
    let b = t.as_bytes();
    if b.len() >= 6 && b[..4].eq_ignore_ascii_case(b"[sev") && b[4].is_ascii_digit() && b[5] == b']'
    {
        t[6..].trim_start()
    } else {
        t
    }
}

/// Validates raw LLM output against the set of message ids that were actually analysed.
///
/// * unknown evidence ids are dropped and counted as hallucinations
/// * "confirmed facts" left without any valid evidence are demoted to unverified claims
/// * items with blank text are skipped; every list is truncated to `max_items`
/// * every string is redacted again (defence in depth)
///
/// # Errors
/// Returns [`ReportError::Invalid`] if the headline is blank or severity is unknown.
pub fn validate(
    raw: RawAnalysis,
    known: &HashSet<MessageId>,
    max_items: usize,
) -> Result<Analysis, ReportError> {
    let headline = Statement::parse(redact(strip_severity_tag(&raw.headline)))?;
    let severity = Severity::try_from(raw.severity)?;
    let mut ev = EvidenceChecker {
        known,
        hallucinated: 0,
    };

    let mut confirmed_facts = Vec::new();
    let mut unverified_claims = Vec::new();
    for c in raw.confirmed_facts {
        let evidence = ev.check(&c.evidence);
        let Some(statement) = opt_statement(&c.statement) else {
            continue;
        };
        let claim = Claim {
            statement,
            evidence,
        };
        if claim.evidence.is_empty() {
            unverified_claims.push(claim);
        } else {
            confirmed_facts.push(claim);
        }
    }
    for c in raw.unverified_claims {
        let evidence = ev.check(&c.evidence);
        if let Some(statement) = opt_statement(&c.statement) {
            unverified_claims.push(Claim {
                statement,
                evidence,
            });
        }
    }

    let actions_in_progress = raw
        .actions_in_progress
        .into_iter()
        .filter_map(|a| {
            let evidence = ev.check(&a.evidence);
            Some(ActionItem {
                action: opt_statement(&a.action)?,
                owner: opt_statement(&a.owner),
                team: opt_statement(&a.team),
                evidence,
            })
        })
        .take(max_items)
        .collect();

    let conflicts = raw
        .conflicts
        .into_iter()
        .filter_map(|c| {
            let evidence = ev.check(&c.evidence);
            Some(Conflict {
                kind: ConflictKind::parse_lenient(&c.kind),
                description: opt_statement(&c.description)?,
                recommendation: opt_statement(&c.recommendation),
                evidence,
            })
        })
        .take(max_items)
        .collect();

    let open_questions = raw
        .open_questions
        .into_iter()
        .filter_map(|q| {
            let evidence = ev.check(&q.evidence);
            Some(Claim {
                statement: opt_statement(&q.statement)?,
                evidence,
            })
        })
        .take(max_items)
        .collect();

    let next_actions = raw
        .next_actions
        .into_iter()
        .filter_map(|n| {
            Some(NextAction {
                action: opt_statement(&n.action)?,
                owner: opt_statement(&n.owner),
            })
        })
        .take(max_items)
        .collect();

    let noise = ev.check(&raw.noise_message_ids);
    confirmed_facts.truncate(max_items);
    unverified_claims.truncate(max_items);

    Ok(Analysis {
        headline,
        severity,
        confirmed_facts,
        unverified_claims,
        actions_in_progress,
        conflicts,
        open_questions,
        next_actions,
        noise,
        hallucinated_refs: ev.hallucinated,
    })
}

fn refs(ids: &[MessageId]) -> String {
    if ids.is_empty() {
        String::new()
    } else {
        let v: Vec<String> = ids.iter().map(ToString::to_string).collect();
        format!(" [{}]", v.join(" "))
    }
}

impl FogReport {
    /// Renders the report as Slack-style plain text.
    #[must_use]
    pub fn render(&self) -> String {
        let a = &self.analysis;
        let s = &self.stats;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "🐱 Cateye Fog Report #{} | {} | {} | msgs {} (dup {}, noise {}) from {} channels",
            self.seq,
            a.severity.as_str().to_ascii_uppercase(),
            self.generated_at.strftime("%H:%M:%S UTC"),
            s.messages,
            s.duplicates,
            s.noise,
            s.channels,
        );
        let _ = writeln!(out, "▶ {}", a.headline);

        let section = |out: &mut String, title: &str, lines: Vec<String>| {
            if !lines.is_empty() {
                let _ = writeln!(out, "{title}");
                for l in lines {
                    let _ = writeln!(out, "  • {l}");
                }
            }
        };
        section(
            &mut out,
            "✅ CONFIRMED FACTS",
            a.confirmed_facts
                .iter()
                .map(|c| format!("{}{}", c.statement, refs(&c.evidence)))
                .collect(),
        );
        section(
            &mut out,
            "❓ UNVERIFIED (needs confirmation)",
            a.unverified_claims
                .iter()
                .map(|c| {
                    let r = if c.evidence.is_empty() {
                        " [no evidence]".to_owned()
                    } else {
                        refs(&c.evidence)
                    };
                    format!("{}{r}", c.statement)
                })
                .collect(),
        );
        section(
            &mut out,
            "🔧 ACTIONS IN PROGRESS",
            a.actions_in_progress
                .iter()
                .map(|x| {
                    let who = match (&x.owner, &x.team) {
                        // LLMs often already write "erin (db-team)" as the owner.
                        (Some(o), Some(t)) if o.as_str().contains(t.as_str()) => format!("{o}: "),
                        (Some(o), Some(t)) => format!("{o} ({t}): "),
                        (Some(o), None) => format!("{o}: "),
                        (None, Some(t)) => format!("({t}): "),
                        (None, None) => String::new(),
                    };
                    format!("{who}{}{}", x.action, refs(&x.evidence))
                })
                .collect(),
        );
        section(
            &mut out,
            "⚠️ CONFLICTS",
            a.conflicts
                .iter()
                .map(|c| {
                    let rec = c
                        .recommendation
                        .as_ref()
                        .map(|r| format!(" → {r}"))
                        .unwrap_or_default();
                    format!(
                        "[{}] {}{rec}{}",
                        c.kind.label(),
                        c.description,
                        refs(&c.evidence)
                    )
                })
                .collect(),
        );
        section(
            &mut out,
            "📌 OPEN QUESTIONS",
            a.open_questions
                .iter()
                .map(|q| format!("{}{}", q.statement, refs(&q.evidence)))
                .collect(),
        );
        section(
            &mut out,
            "➡️ RECOMMENDED NEXT ACTIONS",
            a.next_actions
                .iter()
                .map(|n| match &n.owner {
                    Some(o) => format!("{} (owner: {o})", n.action),
                    None => n.action.to_string(),
                })
                .collect(),
        );
        let mut notes = Vec::new();
        if s.dropped > 0 {
            notes.push(format!("{} msgs dropped (overflow)", s.dropped));
        }
        if s.redacted_messages > 0 {
            notes.push(format!("{} msgs had secrets redacted", s.redacted_messages));
        }
        if a.hallucinated_refs > 0 {
            notes.push(format!(
                "{} invalid evidence refs discarded",
                a.hallucinated_refs
            ));
        }
        if !notes.is_empty() {
            let _ = writeln!(out, "ℹ️ {}", notes.join(" · "));
        }
        out.trim_end().to_owned()
    }

    /// Short carry-over context given to the next analysis cycle.
    #[must_use]
    pub fn carry_over(&self) -> String {
        let a = &self.analysis;
        let mut out = format!("[{}] {}", a.severity.as_str(), a.headline);
        for c in &a.confirmed_facts {
            let _ = write!(out, "\n- fact: {}", c.statement);
        }
        for x in &a.actions_in_progress {
            let _ = write!(out, "\n- action: {}", x.action);
        }
        for c in &a.conflicts {
            let _ = write!(out, "\n- conflict: {}", c.description);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(ids: &[u64]) -> HashSet<MessageId> {
        ids.iter().copied().map(MessageId).collect()
    }

    const SAMPLE: &str = r##"{
      "headline": "DB primary disk full; checkout failing",
      "severity": "sev1",
      "confirmed_facts": [
        {"statement": "db-primary-01 disk at 100%", "evidence": [1, "#2", 99]},
        {"statement": "Customers see checkout errors", "evidence": [42]}
      ],
      "unverified_claims": [{"statement": "Customer data lost", "evidence": [3]}],
      "actions_in_progress": [
        {"owner": "erin", "team": "db-team", "action": "Failover to replica", "evidence": [5]},
        {"owner": "", "team": "", "action": "Restart primary", "evidence": [4]},
        {"owner": "x", "team": "", "action": "   ", "evidence": []}
      ],
      "conflicts": [
        {"kind": "contradiction", "description": "Restart vs failover", "recommendation": "Stop restart", "evidence": [4, 5, 4]},
        {"kind": "weird", "description": "Two ICs", "recommendation": "", "evidence": [-7]}
      ],
      "open_questions": [{"statement": "Who is IC?", "evidence": []}],
      "next_actions": [{"action": "Declare a single IC", "owner": "mgmt"}, {"action": "Post status page", "owner": ""}],
      "noise_message_ids": [6, true]
    }"##;

    #[test]
    fn validate_full_sample() {
        let raw = parse_analysis(SAMPLE).unwrap();
        let a = validate(raw, &known(&[1, 2, 3, 4, 5, 6]), 8).unwrap();
        assert_eq!(a.severity, Severity::Sev1);
        assert_eq!(a.confirmed_facts.len(), 1);
        assert_eq!(
            a.confirmed_facts[0].evidence,
            vec![MessageId(1), MessageId(2)]
        );
        // fact with only hallucinated evidence is demoted
        assert_eq!(a.unverified_claims.len(), 2);
        assert_eq!(
            a.unverified_claims[0].statement.as_str(),
            "Customers see checkout errors"
        );
        assert_eq!(a.actions_in_progress.len(), 2);
        assert!(a.actions_in_progress[1].owner.is_none());
        assert_eq!(a.conflicts[0].evidence, vec![MessageId(4), MessageId(5)]);
        assert_eq!(a.conflicts[1].kind, ConflictKind::Other);
        assert!(a.conflicts[1].recommendation.is_none());
        assert_eq!(a.noise, vec![MessageId(6)]);
        // 99, 42, -7, true
        assert_eq!(a.hallucinated_refs, 4);
        assert_eq!(a.next_actions.len(), 2);
    }

    #[test]
    fn parse_tolerates_fences_and_rejects_garbage() {
        let fenced = format!("```json\n{SAMPLE}\n```");
        assert!(parse_analysis(&fenced).is_ok());
        assert!(matches!(
            parse_analysis("I cannot comply"),
            Err(ReportError::Json(_))
        ));
        assert!(parse_analysis("} oops {").is_err());
    }

    #[test]
    fn validate_rejects_bad_headline_or_severity() {
        let raw = RawAnalysis {
            headline: "  ".into(),
            severity: "sev1".into(),
            ..Default::default()
        };
        assert!(matches!(
            validate(raw, &known(&[]), 8),
            Err(ReportError::Invalid(_))
        ));
        let raw = RawAnalysis {
            headline: "ok".into(),
            severity: "apocalyptic".into(),
            ..Default::default()
        };
        assert!(validate(raw, &known(&[]), 8).is_err());
    }

    #[test]
    fn validate_truncates_and_redacts() {
        let raw = RawAnalysis {
            headline: "leak password=hunter2".into(),
            severity: "sev2".into(),
            confirmed_facts: (0..20)
                .map(|i| RawClaim {
                    statement: format!("fact {i}"),
                    evidence: vec![json!(1)],
                })
                .collect(),
            unverified_claims: vec![RawClaim {
                statement: String::new(),
                evidence: vec![],
            }],
            open_questions: vec![RawClaim::default()],
            ..Default::default()
        };
        let a = validate(raw, &known(&[1]), 3).unwrap();
        assert_eq!(a.headline.as_str(), "leak password=[REDACTED]");
        assert_eq!(a.confirmed_facts.len(), 3);
        assert!(a.unverified_claims.is_empty());
        assert!(a.open_questions.is_empty());
    }

    #[test]
    fn strips_echoed_severity_tag() {
        assert_eq!(strip_severity_tag(" [sev1] DB down"), "DB down");
        assert_eq!(strip_severity_tag("[SEV3]x"), "x");
        assert_eq!(strip_severity_tag("[sevX] keep"), "[sevX] keep");
        assert_eq!(strip_severity_tag("[sev"), "[sev");
        assert_eq!(strip_severity_tag("障害 [sev1]"), "障害 [sev1]");
        let raw = RawAnalysis {
            headline: "[sev1] DB disk full".into(),
            severity: "sev1".into(),
            ..Default::default()
        };
        assert_eq!(
            validate(raw, &known(&[]), 8).unwrap().headline.as_str(),
            "DB disk full"
        );
        let raw = RawAnalysis {
            headline: "[sev1]".into(),
            severity: "sev1".into(),
            ..Default::default()
        };
        assert!(validate(raw, &known(&[]), 8).is_err());
    }

    #[test]
    fn schema_has_required_fields() {
        let s = analysis_schema();
        let req = s["required"].as_array().unwrap();
        assert_eq!(req.len(), 9);
        assert_eq!(s["properties"]["severity"]["enum"][0], "sev1");
        assert_eq!(
            s["properties"]["conflicts"]["items"]["properties"]["kind"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn conflict_kind_labels() {
        for k in ConflictKind::ALL {
            let parsed = ConflictKind::parse_lenient(k);
            assert!(!parsed.label().is_empty());
        }
        assert_eq!(
            ConflictKind::parse_lenient("DUPLICATE_WORK"),
            ConflictKind::DuplicateWork
        );
        assert_eq!(
            ConflictKind::parse_lenient("command_conflict").label(),
            "COMMAND CONFLICT"
        );
    }

    fn report() -> FogReport {
        let raw = parse_analysis(SAMPLE).unwrap();
        let analysis = validate(raw, &known(&[1, 2, 3, 4, 5, 6]), 8).unwrap();
        FogReport {
            seq: 7,
            generated_at: "2026-11-29T14:32:05Z".parse().unwrap(),
            analysis,
            stats: ReportStats {
                messages: 18,
                duplicates: 5,
                noise: 1,
                dropped: 2,
                hallucinated_refs: 4,
                redacted_messages: 1,
                channels: 4,
            },
        }
    }

    #[test]
    fn render_contains_all_sections() {
        let text = report().render();
        assert!(text.starts_with(
            "🐱 Cateye Fog Report #7 | SEV1 | 14:32:05 UTC | msgs 18 (dup 5, noise 1) from 4 channels"
        ));
        for needle in [
            "▶ DB primary disk full; checkout failing",
            "✅ CONFIRMED FACTS",
            "  • db-primary-01 disk at 100% [#1 #2]",
            "❓ UNVERIFIED",
            "Customers see checkout errors [no evidence]",
            "Customer data lost [#3]",
            "  • erin (db-team): Failover to replica [#5]",
            "  • Restart primary [#4]",
            "[CONTRADICTION] Restart vs failover → Stop restart [#4 #5]",
            "[OTHER] Two ICs",
            "📌 OPEN QUESTIONS",
            "  • Who is IC?",
            "Declare a single IC (owner: mgmt)",
            "  • Post status page",
            "2 msgs dropped (overflow) · 1 msgs had secrets redacted · 4 invalid evidence refs discarded",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in\n{text}");
        }
    }

    #[test]
    fn render_owner_team_variants_and_minimal() {
        let mut r = report();
        r.analysis.actions_in_progress = vec![
            ActionItem {
                owner: None,
                team: Some(Statement::parse("sre").unwrap()),
                action: Statement::parse("a1").unwrap(),
                evidence: vec![],
            },
            ActionItem {
                owner: Some(Statement::parse("bob").unwrap()),
                team: None,
                action: Statement::parse("a2").unwrap(),
                evidence: vec![],
            },
            ActionItem {
                owner: Some(Statement::parse("erin (db-team)").unwrap()),
                team: Some(Statement::parse("db-team").unwrap()),
                action: Statement::parse("a3").unwrap(),
                evidence: vec![],
            },
        ];
        let t = r.render();
        assert!(t.contains("  • (sre): a1"));
        assert!(t.contains("  • bob: a2"));
        assert!(t.contains("  • erin (db-team): a3"));

        let mut minimal = report();
        minimal.analysis = Analysis {
            headline: Statement::parse("calm").unwrap(),
            severity: Severity::Sev4,
            confirmed_facts: vec![],
            unverified_claims: vec![],
            actions_in_progress: vec![],
            conflicts: vec![],
            open_questions: vec![],
            next_actions: vec![],
            noise: vec![],
            hallucinated_refs: 0,
        };
        minimal.stats = ReportStats::default();
        let t = minimal.render();
        assert_eq!(t.lines().count(), 2);
        assert!(!t.contains('ℹ'));
    }

    #[test]
    fn carry_over_summarises() {
        let c = report().carry_over();
        assert!(c.starts_with("[sev1] DB primary disk full"));
        assert!(c.contains("- fact: db-primary-01 disk at 100%"));
        assert!(c.contains("- action: Failover to replica"));
        assert!(c.contains("- conflict: Restart vs failover"));
    }
}
