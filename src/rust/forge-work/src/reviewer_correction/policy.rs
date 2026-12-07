use crate::retry_policy::AGENT_RETRY_LIMIT;

pub const CORRECTION_POLICY: &str = "forge-peer-reviewer-correction-v1";
pub const MAX_CORRECTIONS: i64 = AGENT_RETRY_LIMIT;
pub const LEGACY_REASON: &str = "Peer review could not safely continue: not_reviewable";
