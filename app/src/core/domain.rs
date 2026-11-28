//! Domain model and validated newtypes.
//!
//! Every value that crosses a trust boundary (HTTP body, WebSocket frame, LLM output)
//! is parsed into one of these newtypes so invalid data is rejected at the edge.

use std::fmt;
use std::sync::LazyLock;

use jiff::Timestamp;
use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Validation error for domain newtypes.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("invalid channel name: {0:?}")]
    ChannelName(String),
    #[error("invalid author: {0}")]
    Author(String),
    #[error("invalid message text: {0}")]
    MessageText(String),
    #[error("invalid severity: {0:?}")]
    Severity(String),
    #[error("invalid statement: {0}")]
    Statement(String),
}

static CHANNEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,31}$").expect("static regex"));

/// Slack-like channel name (`sre`, `db-team`, `cateye-summary`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ChannelName(String);

impl ChannelName {
    /// Parses and validates a channel name.
    ///
    /// # Errors
    /// Returns [`ValidationError::ChannelName`] if the name does not match `^[a-z0-9][a-z0-9_-]{0,31}$`.
    pub fn parse(s: impl Into<String>) -> Result<Self, ValidationError> {
        let s = s.into();
        if CHANNEL_RE.is_match(&s) {
            Ok(Self(s))
        } else {
            Err(ValidationError::ChannelName(s))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::str::FromStr for ChannelName {
    type Err = ValidationError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<String> for ChannelName {
    type Error = ValidationError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::parse(s)
    }
}

impl From<ChannelName> for String {
    fn from(c: ChannelName) -> Self {
        c.0
    }
}

impl fmt::Display for ChannelName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// Removes control characters except newline, used for all free text.
#[must_use]
pub fn strip_control(s: &str, keep_newline: bool) -> String {
    s.chars()
        .filter(|c| !c.is_control() || (keep_newline && *c == '\n'))
        .collect()
}

/// Message author (user handle).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Author(String);

impl Author {
    pub const MAX_CHARS: usize = 32;

    /// Parses an author handle: trimmed, 1..=32 chars, no control characters.
    ///
    /// # Errors
    /// Returns [`ValidationError::Author`] when empty, too long or containing control chars.
    pub fn parse(s: impl Into<String>) -> Result<Self, ValidationError> {
        let s = s.into();
        let t = s.trim();
        if t.is_empty() {
            return Err(ValidationError::Author("empty".into()));
        }
        if t.chars().any(char::is_control) {
            return Err(ValidationError::Author("control characters".into()));
        }
        if t.chars().count() > Self::MAX_CHARS {
            return Err(ValidationError::Author("too long".into()));
        }
        Ok(Self(t.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Author {
    type Error = ValidationError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::parse(s)
    }
}

impl From<Author> for String {
    fn from(a: Author) -> Self {
        a.0
    }
}

impl fmt::Display for Author {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Chat message body: 1..=4000 chars, control characters (except `\n`) stripped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct MessageText(String);

impl MessageText {
    pub const MAX_CHARS: usize = 4000;

    /// Parses message text.
    ///
    /// # Errors
    /// Returns [`ValidationError::MessageText`] when blank or longer than 4000 chars.
    pub fn parse(s: impl Into<String>) -> Result<Self, ValidationError> {
        let cleaned = strip_control(&s.into(), true);
        if cleaned.trim().is_empty() {
            return Err(ValidationError::MessageText("empty".into()));
        }
        if cleaned.chars().count() > Self::MAX_CHARS {
            return Err(ValidationError::MessageText("too long".into()));
        }
        Ok(Self(cleaned))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for MessageText {
    type Error = ValidationError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::parse(s)
    }
}

impl From<MessageText> for String {
    fn from(t: MessageText) -> Self {
        t.0
    }
}

/// Hub-assigned, monotonically increasing message id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageId(pub u64);

impl fmt::Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

/// A message stored in / broadcast by the hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: MessageId,
    pub channel: ChannelName,
    pub author: Author,
    pub text: MessageText,
    pub ts: Timestamp,
}

/// Body of a post request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewMessage {
    pub author: Author,
    pub text: MessageText,
}

impl NewMessage {
    /// Convenience constructor validating both fields.
    ///
    /// # Errors
    /// Propagates [`Author::parse`] / [`MessageText::parse`] errors.
    pub fn new(author: &str, text: &str) -> Result<Self, ValidationError> {
        Ok(Self {
            author: Author::parse(author)?,
            text: MessageText::parse(text)?,
        })
    }
}

/// Incident severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Severity {
    Sev1,
    Sev2,
    Sev3,
    Sev4,
}

impl Severity {
    pub const ALL: [&'static str; 4] = ["sev1", "sev2", "sev3", "sev4"];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sev1 => "sev1",
            Self::Sev2 => "sev2",
            Self::Sev3 => "sev3",
            Self::Sev4 => "sev4",
        }
    }
}

impl TryFrom<String> for Severity {
    type Error = ValidationError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sev1" => Ok(Self::Sev1),
            "sev2" => Ok(Self::Sev2),
            "sev3" => Ok(Self::Sev3),
            "sev4" => Ok(Self::Sev4),
            _ => Err(ValidationError::Severity(s)),
        }
    }
}

impl From<Severity> for String {
    fn from(s: Severity) -> Self {
        s.as_str().to_owned()
    }
}

/// Free-text produced by the LLM: control chars removed, trimmed, truncated to 500 chars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Statement(String);

impl Statement {
    pub const MAX_CHARS: usize = 500;

    /// Normalises an LLM-produced statement.
    ///
    /// # Errors
    /// Returns [`ValidationError::Statement`] if empty after normalisation.
    pub fn parse(s: impl Into<String>) -> Result<Self, ValidationError> {
        let cleaned = strip_control(&s.into(), false);
        let t = cleaned.trim();
        if t.is_empty() {
            return Err(ValidationError::Statement("empty".into()));
        }
        let truncated: String = if t.chars().count() > Self::MAX_CHARS {
            let mut v: String = t.chars().take(Self::MAX_CHARS - 1).collect();
            v.push('…');
            v
        } else {
            t.to_owned()
        };
        Ok(Self(truncated))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Statement {
    type Error = ValidationError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::parse(s)
    }
}

impl From<Statement> for String {
    fn from(s: Statement) -> Self {
        s.0
    }
}

impl fmt::Display for Statement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_name_accepts_valid() {
        for ok in [
            "sre",
            "db-team",
            "cateye-summary",
            "a",
            "x_1",
            &"a".repeat(32),
        ] {
            assert!(ChannelName::parse(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn channel_name_rejects_invalid() {
        for bad in [
            "",
            "-sre",
            "SRE",
            "db team",
            "#sre",
            "../etc",
            &"a".repeat(33),
            "ß",
        ] {
            assert!(ChannelName::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn channel_name_display_and_serde() {
        let c = ChannelName::parse("sre").unwrap();
        assert_eq!(c.to_string(), "#sre");
        assert_eq!(c.as_str(), "sre");
        assert_eq!(serde_json::to_string(&c).unwrap(), "\"sre\"");
        assert!(serde_json::from_str::<ChannelName>("\"BAD NAME\"").is_err());
        let s: String = c.into();
        assert_eq!(s, "sre");
    }

    #[test]
    fn author_trims_and_validates() {
        let a = Author::parse("  alice  ").unwrap();
        assert_eq!(a.as_str(), "alice");
        assert_eq!(a.to_string(), "alice");
        assert_eq!(
            Author::parse("   "),
            Err(ValidationError::Author("empty".into()))
        );
        assert!(Author::parse("al\u{0007}ice").is_err());
        assert!(Author::parse("a".repeat(33)).is_err());
        assert!(Author::parse("たぬまる").is_ok());
        assert!(serde_json::from_str::<Author>("\"\"").is_err());
        let s: String = a.into();
        assert_eq!(s, "alice");
    }

    #[test]
    fn message_text_strips_control_keeps_newline() {
        let t = MessageText::parse("line1\nline2\u{001b}[31m\r").unwrap();
        assert_eq!(t.as_str(), "line1\nline2[31m");
        assert!(MessageText::parse(" \n ").is_err());
        assert!(MessageText::parse("a".repeat(4001)).is_err());
        assert!(MessageText::parse("a".repeat(4000)).is_ok());
        let s: String = t.into();
        assert!(s.starts_with("line1"));
    }

    #[test]
    fn severity_roundtrip() {
        for (i, s) in Severity::ALL.iter().enumerate() {
            let v = Severity::try_from((*s).to_string()).unwrap();
            assert_eq!(v.as_str(), *s);
            assert_eq!(String::from(v), *s);
            let _ = i;
        }
        assert_eq!(Severity::try_from("SEV2".to_string()), Ok(Severity::Sev2));
        assert!(Severity::try_from("sev0".to_string()).is_err());
        assert!(serde_json::from_str::<Severity>("\"critical\"").is_err());
    }

    #[test]
    fn statement_truncates_and_cleans() {
        let s = Statement::parse("  hello\u{0000} world ").unwrap();
        assert_eq!(s.as_str(), "hello world");
        assert_eq!(s.to_string(), "hello world");
        let long = Statement::parse("あ".repeat(600)).unwrap();
        assert_eq!(long.as_str().chars().count(), Statement::MAX_CHARS);
        assert!(long.as_str().ends_with('…'));
        assert!(Statement::parse("\u{0001}").is_err());
        let st: String = s.into();
        assert_eq!(st, "hello world");
    }

    #[test]
    fn message_id_display_and_new_message() {
        assert_eq!(MessageId(42).to_string(), "#42");
        assert!(NewMessage::new("bob", "hi").is_ok());
        assert!(NewMessage::new("", "hi").is_err());
        assert!(NewMessage::new("bob", "").is_err());
    }

    #[test]
    fn chat_message_json_roundtrip_validates() {
        let json = r#"{"id":1,"channel":"sre","author":"bob","text":"disk full","ts":"2026-11-29T00:00:00Z"}"#;
        let m: ChatMessage = serde_json::from_str(json).unwrap();
        assert_eq!(m.id, MessageId(1));
        let back = serde_json::to_string(&m).unwrap();
        assert!(back.contains("\"channel\":\"sre\""));
        let bad = json.replace("\"sre\"", "\"S R E\"");
        assert!(serde_json::from_str::<ChatMessage>(&bad).is_err());
    }
}
