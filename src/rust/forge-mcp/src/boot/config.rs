//! Pure startup configuration for `forge-mcp` consumers.

use super::error::BootError;

/// Pure startup configuration for `forge-mcp` consumers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub default_events_limit: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_events_limit: 50,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), BootError> {
        if !(1..=500).contains(&self.default_events_limit) {
            return Err(BootError::Configuration(
                "default_events_limit must be within 1..=500".into(),
            ));
        }
        Ok(())
    }
}
