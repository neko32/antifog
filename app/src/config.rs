//! Configuration value types.

use std::fmt;
use std::str::FromStr;

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("hub token must be at least {min} characters", min = HubToken::MIN_LEN)]
    TokenTooShort,
    #[error("hub token must be printable ASCII without spaces")]
    TokenCharset,
    #[error("value must be in range {0}")]
    OutOfRange(&'static str),
}

/// Shared secret for the hub. Never printed by `Debug`/`Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct HubToken(String);

impl HubToken {
    pub const MIN_LEN: usize = 16;

    /// # Errors
    /// [`ConfigError`] if shorter than 16 chars or containing non-printable / non-ASCII chars.
    pub fn parse(s: &str) -> Result<Self, ConfigError> {
        if !s.chars().all(|c| c.is_ascii_graphic()) {
            return Err(ConfigError::TokenCharset);
        }
        if s.len() < Self::MIN_LEN {
            return Err(ConfigError::TokenTooShort);
        }
        Ok(Self(s.to_owned()))
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl FromStr for HubToken {
    type Err = ConfigError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Debug for HubToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HubToken(***)")
    }
}

impl fmt::Display for HubToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// Cosine-similarity threshold in (0, 1].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Threshold(f32);

impl Threshold {
    #[must_use]
    pub fn get(self) -> f32 {
        self.0
    }
}

impl FromStr for Threshold {
    type Err = ConfigError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().parse::<f32>() {
            Ok(v) if v > 0.0 && v <= 1.0 => Ok(Self(v)),
            _ => Err(ConfigError::OutOfRange("(0, 1]")),
        }
    }
}

/// Simulation speed multiplier in (0, 1000].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Speed(f64);

impl Speed {
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

impl FromStr for Speed {
    type Err = ConfigError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().parse::<f64>() {
            Ok(v) if v > 0.0 && v <= 1000.0 => Ok(Self(v)),
            _ => Err(ConfigError::OutOfRange("(0, 1000]")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_validation_and_masking() {
        let t: HubToken = "0123456789abcdef".parse().unwrap();
        assert_eq!(t.expose(), "0123456789abcdef");
        assert_eq!(format!("{t:?}"), "HubToken(***)");
        assert_eq!(t.to_string(), "***");
        assert_eq!(HubToken::parse("short"), Err(ConfigError::TokenTooShort));
        assert_eq!(
            HubToken::parse("0123456789 abcdef"),
            Err(ConfigError::TokenCharset)
        );
        assert_eq!(
            HubToken::parse("0123456789abcdefあ"),
            Err(ConfigError::TokenCharset)
        );
        assert!(ConfigError::TokenTooShort.to_string().contains("16"));
    }

    #[test]
    fn threshold_and_speed_ranges() {
        assert!(("0.9".parse::<Threshold>().unwrap().get() - 0.9).abs() < 1e-6);
        assert!("0".parse::<Threshold>().is_err());
        assert!("1.1".parse::<Threshold>().is_err());
        assert!("abc".parse::<Threshold>().is_err());
        assert!(("2.5".parse::<Speed>().unwrap().get() - 2.5).abs() < 1e-9);
        assert!("0".parse::<Speed>().is_err());
        assert!("1001".parse::<Speed>().is_err());
        assert_eq!(
            "x".parse::<Speed>().unwrap_err().to_string(),
            "value must be in range (0, 1000]"
        );
    }
}
