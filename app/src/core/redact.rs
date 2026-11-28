//! Secret redaction applied before text is sent to the LLM and before reports are posted.

use std::sync::LazyLock;

use regex::Regex;

pub const REDACTED: &str = "[REDACTED]";

struct Rule {
    re: Regex,
    /// Replacement template (may reference capture groups).
    replacement: &'static str,
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let r = |p: &str, replacement: &'static str| Rule {
        re: Regex::new(p).expect("static regex"),
        replacement,
    };
    vec![
        // PEM private key blocks (multi-line).
        r(
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----",
            REDACTED,
        ),
        // Authorization: Bearer xxx
        r(r"(?i)\b(bearer)\s+[A-Za-z0-9\-._~+/]+=*", "$1 [REDACTED]"),
        // key=value / key: value style credentials.
        r(
            r#"(?i)\b(password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|client[_-]?secret)(\s*[:=]\s*)("[^"]*"|'[^']*'|\S+)"#,
            "$1$2[REDACTED]",
        ),
        // URL embedded credentials: scheme://user:pass@host
        r(
            r"([a-zA-Z][a-zA-Z0-9+.-]*://[^\s:/@]+:)[^\s@/]+@",
            "$1[REDACTED]@",
        ),
        // AWS access key id.
        r(r"\b(AKIA|ASIA)[0-9A-Z]{16}\b", REDACTED),
        // GitHub tokens.
        r(r"\bgh[pousr]_[A-Za-z0-9]{20,}\b", REDACTED),
        // OpenAI / Anthropic style keys.
        r(r"\bsk-[A-Za-z0-9_\-]{16,}\b", REDACTED),
        // Slack tokens.
        r(r"\bxox[abprs]-[A-Za-z0-9\-]{10,}\b", REDACTED),
    ]
});

/// Replaces credentials and secrets found in `text` with `[REDACTED]`.
#[must_use]
pub fn redact(text: &str) -> String {
    RULES.iter().fold(text.to_owned(), |acc, rule| {
        rule.re.replace_all(&acc, rule.replacement).into_owned()
    })
}

/// Returns `true` if `text` contains something [`redact`] would mask.
#[must_use]
pub fn contains_secret(text: &str) -> bool {
    RULES.iter().any(|r| r.re.is_match(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_key_value_credentials() {
        let out = redact("try password=hunter2 and token: abc.def ok");
        assert_eq!(out, "try password=[REDACTED] and token: [REDACTED] ok");
        assert_eq!(redact(r#"API_KEY="a b c""#), "API_KEY=[REDACTED]");
        assert_eq!(redact("client-secret='zz'"), "client-secret=[REDACTED]");
    }

    #[test]
    fn redacts_bearer_and_url_credentials() {
        assert_eq!(
            redact("curl -H 'Authorization: Bearer eyJhbGci.OiJ=='"),
            "curl -H 'Authorization: Bearer [REDACTED]'"
        );
        assert_eq!(
            redact("psql postgres://admin:S3cr3t!@db-primary-01:5432/app"),
            "psql postgres://admin:[REDACTED]@db-primary-01:5432/app"
        );
    }

    #[test]
    fn redacts_vendor_tokens() {
        for s in [
            "AKIAABCDEFGHIJKLMNOP",
            "ghp_abcdefghijklmnopqrstuvwxyz0123",
            "sk-proj-abcdefghijklmnop1234",
            "xoxb-1234567890-abcdef",
        ] {
            let out = redact(&format!("key {s} here"));
            assert_eq!(out, "key [REDACTED] here", "{s}");
        }
    }

    #[test]
    fn redacts_private_key_block() {
        let pem = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIabc\nxyz\n-----END RSA PRIVATE KEY-----\nafter";
        assert_eq!(redact(pem), "before\n[REDACTED]\nafter");
    }

    #[test]
    fn leaves_normal_text_untouched() {
        let t = "DB primary disk 100% full; tokens per second dropped; skipping failover";
        assert_eq!(redact(t), t);
        assert!(!contains_secret(t));
        assert!(contains_secret("password=x"));
    }
}
