//! Domain logic. Depends on external systems only through [`ports`].

pub mod agent;
pub mod dedupe;
pub mod domain;
pub mod ports;
pub mod prompt;
pub mod redact;
pub mod report;
pub mod scenario;
pub mod window;
