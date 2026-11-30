pub const MAX_BUILD_NUMBER: i64 = (1 << 31) - 1;
pub const MAX_QUEUE_ID: i64 = i64::MAX;
pub const MAX_SEQUENCE: i64 = (1 << 53) - 1;
pub const MAX_BRANCH_BYTES: usize = 256;
pub const MAX_STAGE_NAME_BYTES: usize = 128;
pub const MAX_DURATION_MS: i64 = 86_400_000;
pub const MAX_BUILD_URL_BYTES: usize = 512;
pub const MAX_SUMMARY_BYTES: usize = 1024;
pub const MAX_ERROR_BYTES: usize = 1024;

pub const VALID_DELIVERY_STATUSES: [&str; 5] =
    ["pending", "leased", "consumed", "failed", "dead_lettered"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JenkinsEventKind {
    BuildQueued,
    BuildStarted,
    BuildCompleted,
    StageStarted,
    StageCompleted,
}

impl JenkinsEventKind {
    pub fn value(&self) -> &'static str {
        match self {
            JenkinsEventKind::BuildQueued => "build_queued",
            JenkinsEventKind::BuildStarted => "build_started",
            JenkinsEventKind::BuildCompleted => "build_completed",
            JenkinsEventKind::StageStarted => "stage_started",
            JenkinsEventKind::StageCompleted => "stage_completed",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "build_queued" => Ok(JenkinsEventKind::BuildQueued),
            "build_started" => Ok(JenkinsEventKind::BuildStarted),
            "build_completed" => Ok(JenkinsEventKind::BuildCompleted),
            "stage_started" => Ok(JenkinsEventKind::StageStarted),
            "stage_completed" => Ok(JenkinsEventKind::StageCompleted),
            _ => Err("Invalid Jenkins event_kind".to_string()),
        }
    }
}

/// Python jenkins_events.coerce_event_kind: an event-kind value string
/// maps to the enum; anything else is invalid.
pub fn coerce_event_kind(value: &str) -> Result<JenkinsEventKind, String> {
    JenkinsEventKind::parse(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JenkinsBuildResult {
    Success,
    Failure,
    Unstable,
    Aborted,
    NotBuilt,
}

impl JenkinsBuildResult {
    pub fn value(&self) -> &'static str {
        match self {
            JenkinsBuildResult::Success => "success",
            JenkinsBuildResult::Failure => "failure",
            JenkinsBuildResult::Unstable => "unstable",
            JenkinsBuildResult::Aborted => "aborted",
            JenkinsBuildResult::NotBuilt => "not_built",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "success" => Ok(JenkinsBuildResult::Success),
            "failure" => Ok(JenkinsBuildResult::Failure),
            "unstable" => Ok(JenkinsBuildResult::Unstable),
            "aborted" => Ok(JenkinsBuildResult::Aborted),
            "not_built" => Ok(JenkinsBuildResult::NotBuilt),
            _ => Err("Invalid Jenkins build_result".to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JenkinsStageStatus {
    Success,
    Failure,
    Unstable,
    Aborted,
    Skipped,
}

impl JenkinsStageStatus {
    pub fn value(&self) -> &'static str {
        match self {
            JenkinsStageStatus::Success => "success",
            JenkinsStageStatus::Failure => "failure",
            JenkinsStageStatus::Unstable => "unstable",
            JenkinsStageStatus::Aborted => "aborted",
            JenkinsStageStatus::Skipped => "skipped",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "success" => Ok(JenkinsStageStatus::Success),
            "failure" => Ok(JenkinsStageStatus::Failure),
            "unstable" => Ok(JenkinsStageStatus::Unstable),
            "aborted" => Ok(JenkinsStageStatus::Aborted),
            "skipped" => Ok(JenkinsStageStatus::Skipped),
            _ => Err("Invalid Jenkins stage_status".to_string()),
        }
    }
}
