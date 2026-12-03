//! Portable coding-task contracts. Values carry no credentials or runtime paths.
use super::{valid_chat_id, valid_chat_text};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
mod cicd;
mod delivery;
mod retry;
mod workflow;
pub use cicd::*;
pub use delivery::*;
pub use retry::*;
pub use workflow::*;

pub const MAX_WORK_PROMPT_BYTES: usize = 8192;
pub const MAX_WORK_CRITERIA_BYTES: usize = 2048;
pub const MAX_WORK_RESULT_PAGE_BYTES: usize = 16384;
pub const MAX_WORK_RESULT_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_WORK_INTEGER: u64 = 9_007_199_254_740_991;
pub const MAX_AGENT_RETRIES: u32 = 20;

pub fn valid_work_name(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
pub fn valid_work_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn valid_gate_reference(value: &str) -> bool {
    if valid_work_hex(value, 64) {
        return true;
    }
    let Some((profile, scope)) = value.split_once(':') else {
        return false;
    };
    if !matches!(
        profile,
        "forge-sdlc-jenkins-v1"
            | "forge-sdlc-jenkins-v2"
            | "forge-sdlc-jenkins-v3"
            | "forge-sdlc-jenkins-v4"
    ) {
        return false;
    }
    if matches!(scope, "main" | "detached") {
        return true;
    }
    let Some(slug) = scope.strip_prefix("branch/") else {
        return false;
    };
    let alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (1..=58).contains(&slug.len())
        && slug.bytes().next().is_some_and(alnum)
        && slug.bytes().next_back().is_some_and(alnum)
        && slug.bytes().all(|b| alnum(b) || b"._-".contains(&b))
}
pub fn valid_work_label(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
pub fn valid_work_request_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ',')
}
pub fn valid_work_revision(value: u64) -> bool {
    (1..=MAX_WORK_INTEGER).contains(&value)
}
pub(super) fn optional_text(value: &str, max: usize) -> bool {
    value.len() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !"\r\n\t".contains(c))
}

/// A comparable UTC key: trim trailing fractional zeros, not significant digits.
pub fn work_timestamp_key(value: &str) -> Option<(&str, &str)> {
    if value.len() > 80 || !value.is_ascii() {
        return None;
    }
    let local = value
        .strip_suffix('Z')
        .or_else(|| value.strip_suffix("+00:00"))?;
    let (whole, fraction) = local
        .split_once('.')
        .map_or((local, None), |(a, b)| (a, Some(b)));
    if whole.len() != 19
        || fraction.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
        || !whole.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        })
    {
        return None;
    }
    let number = |a, b| whole[a..b].parse::<u32>().unwrap_or(u32::MAX);
    let (year, month, day) = (number(0, 4), number(5, 7), number(8, 10));
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    (year > 0
        && day > 0
        && day <= days
        && number(11, 13) < 24
        && number(14, 16) < 60
        && number(17, 19) < 60)
        .then(|| (whole, fraction.unwrap_or("").trim_end_matches('0')))
}
pub fn valid_work_timestamp(value: &str) -> bool {
    work_timestamp_key(value).is_some()
}

mod catalog_schema;
mod detail_schema;
mod request;
mod response;
mod review_schema;

pub use catalog_schema::{
    valid_work_pr_url, McpConnection, McpConnectionState, McpPresence, McpPresenceReport,
    WorkAttemptPhase, WorkBackend, WorkCatalog, WorkEventKind, WorkListFilter, WorkListScope,
    WorkProfile, WorkProject, WorkPublication, WorkPublicationStatus, WorkScopeCounts, WorkStatus,
    WorkTransport, WorkWorkerStatus,
};
pub use detail_schema::{
    WorkAttempt, WorkDeadlineExtension, WorkDeadlineSignal, WorkEscalationCause, WorkEventActor,
    WorkEventAttribution, WorkEventFailure, WorkExternalProgress, WorkExternalResult,
    WorkFailureCause, WorkLogEvent, WorkProgress, WorkProgressStage, WorkResultManifest,
    WorkTaskDetail, WorkTaskSummary, WorkWorkflowProgress,
};
pub use request::{work_result_cursor, WorkRequest};
pub use response::{WorkFailure, WorkFailureReason, WorkReply, WorkResponse};
pub use review_schema::{
    PipelineAvailability, PipelinePhase, PipelineStageState, PipelineStageStatus, WorkDefect,
    WorkDefectLink, WorkDefectLocation, WorkDefectSeverity, WorkFinding, WorkFindingCategory,
    WorkFindingStatus, WorkMode, WorkPlanDecision, WorkReviewDecision, WorkReviewSummary,
    WorkTaskKind,
};

pub(super) fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod progress_tests;

#[cfg(test)]
mod plan_lifecycle_tests;

#[cfg(test)]
mod mcp_presence_tests;
