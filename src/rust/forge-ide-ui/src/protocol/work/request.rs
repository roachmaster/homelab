use super::review_schema::{
    deserialize_defect_metadata_version, deserialize_workflow_options_version,
    valid_defect_metadata,
};
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkRequest {
    WorkCatalog {
        request_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_workflow_options_version"
        )]
        workflow_options_version: Option<u8>,
    },
    WorkSubmit {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_defect_metadata_version"
        )]
        defect_metadata_version: Option<u8>,
        #[serde(default)]
        task_kind: WorkTaskKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        defect: Option<Box<WorkDefect>>,
        request_id: String,
        project_alias: String,
        base_revision: String,
        mode: WorkMode,
        agent_profile: String,
        prompt: String,
        acceptance_criteria: String,
        idempotency_key: String,
        #[serde(default)]
        auto_repair: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workflow_policy_digest: Option<String>,
        /// M44 catalog id of the presented policy; preferred over the digest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workflow_policy_id: Option<String>,
    },
    WorkGet {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_defect_metadata_version"
        )]
        defect_metadata_version: Option<u8>,
        request_id: String,
        project_alias: String,
        task_id: String,
    },
    WorkList {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_defect_metadata_version"
        )]
        defect_metadata_version: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_kind_filter: Option<WorkTaskKind>,
        request_id: String,
        project_alias: String,
        #[serde(default)]
        status_filter: Option<WorkListFilter>,
        #[serde(default = "list_limit")]
        limit: usize,
        #[serde(default)]
        cursor: Option<String>,
    },
    WorkEvents {
        request_id: String,
        project_alias: String,
        task_id: String,
        #[serde(default)]
        after_sequence: u64,
        #[serde(default = "event_limit")]
        limit: usize,
    },
    WorkCancel {
        request_id: String,
        project_alias: String,
        task_id: String,
        expected_revision: u64,
        idempotency_key: String,
    },
    WorkResult {
        request_id: String,
        project_alias: String,
        task_id: String,
        attempt_id: String,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default = "result_limit")]
        limit_bytes: usize,
    },
    WorkAccept {
        request_id: String,
        project_alias: String,
        task_id: String,
        expected_revision: u64,
        idempotency_key: String,
        #[serde(default)]
        review_note: String,
    },
    WorkPlanDecide {
        request_id: String,
        project_alias: String,
        task_id: String,
        expected_revision: u64,
        plan_attempt_id: String,
        plan_sha256: String,
        decision: WorkPlanDecision,
        agent_profile: String,
        idempotency_key: String,
        #[serde(default)]
        note: String,
        #[serde(default)]
        auto_repair: bool,
    },
    WorkResume {
        request_id: String,
        project_alias: String,
        task_id: String,
        expected_revision: u64,
        idempotency_key: String,
        agent_profile: String,
        reconciliation_receipt_id: String,
        #[serde(default)]
        note: String,
    },
    WorkReviewDecide {
        request_id: String,
        project_alias: String,
        task_id: String,
        expected_revision: u64,
        review_id: String,
        decision: WorkReviewDecision,
        agent_profile: String,
        #[serde(default)]
        note: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        findings: Vec<WorkFinding>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        verified_finding_ids: Vec<String>,
        idempotency_key: String,
    },
    WorkRepair {
        request_id: String,
        project_alias: String,
        task_id: String,
        expected_revision: u64,
        candidate_commit: String,
        agent_profile: String,
        #[serde(default)]
        note: String,
        #[serde(default)]
        findings: Vec<WorkFinding>,
        idempotency_key: String,
    },
    WorkPublicationRetry {
        request_id: String,
        project_alias: String,
        task_id: String,
        expected_revision: u64,
        publication_id: String,
        candidate_commit: String,
        #[serde(default)]
        note: String,
        idempotency_key: String,
    },
    WorkCicdStageLog {
        request_id: String,
        project_alias: String,
        task_id: String,
        correlation_id: String,
        action_id: String,
        stage_id: String,
        view: WorkCicdStageView,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
        #[serde(default = "cicd_stage_log_limit")]
        limit_bytes: usize,
    },
}
const fn list_limit() -> usize {
    20
}
const fn event_limit() -> usize {
    50
}
const fn result_limit() -> usize {
    MAX_WORK_RESULT_PAGE_BYTES
}
const fn cicd_stage_log_limit() -> usize {
    MAX_CICD_STAGE_LOG_PAGE_BYTES
}
impl WorkRequest {
    pub fn request_id(&self) -> &str {
        match self {
            Self::WorkCatalog { request_id, .. }
            | Self::WorkSubmit { request_id, .. }
            | Self::WorkGet { request_id, .. }
            | Self::WorkList { request_id, .. }
            | Self::WorkEvents { request_id, .. }
            | Self::WorkCancel { request_id, .. }
            | Self::WorkResult { request_id, .. }
            | Self::WorkAccept { request_id, .. }
            | Self::WorkResume { request_id, .. }
            | Self::WorkPlanDecide { request_id, .. }
            | Self::WorkReviewDecide { request_id, .. }
            | Self::WorkRepair { request_id, .. }
            | Self::WorkPublicationRetry { request_id, .. }
            | Self::WorkCicdStageLog { request_id, .. } => request_id,
        }
    }
    pub fn project_alias(&self) -> Option<&str> {
        match self {
            Self::WorkCatalog { .. } => None,
            Self::WorkSubmit { project_alias, .. }
            | Self::WorkGet { project_alias, .. }
            | Self::WorkList { project_alias, .. }
            | Self::WorkEvents { project_alias, .. }
            | Self::WorkCancel { project_alias, .. }
            | Self::WorkResult { project_alias, .. }
            | Self::WorkAccept { project_alias, .. }
            | Self::WorkResume { project_alias, .. }
            | Self::WorkPlanDecide { project_alias, .. }
            | Self::WorkReviewDecide { project_alias, .. }
            | Self::WorkRepair { project_alias, .. }
            | Self::WorkPublicationRetry { project_alias, .. }
            | Self::WorkCicdStageLog { project_alias, .. } => Some(project_alias),
        }
    }
    pub fn task_id(&self) -> Option<&str> {
        match self {
            Self::WorkGet { task_id, .. }
            | Self::WorkEvents { task_id, .. }
            | Self::WorkCancel { task_id, .. }
            | Self::WorkResult { task_id, .. }
            | Self::WorkAccept { task_id, .. }
            | Self::WorkResume { task_id, .. }
            | Self::WorkPlanDecide { task_id, .. }
            | Self::WorkReviewDecide { task_id, .. }
            | Self::WorkRepair { task_id, .. }
            | Self::WorkPublicationRetry { task_id, .. }
            | Self::WorkCicdStageLog { task_id, .. } => Some(task_id),
            _ => None,
        }
    }
    pub fn destination(&self) -> &'static str {
        match self {
            Self::WorkCatalog { .. } => "ide.work.catalog",
            Self::WorkSubmit { .. } => "ide.work.submit",
            Self::WorkGet { .. } => "ide.work.get",
            Self::WorkList { .. } => "ide.work.list",
            Self::WorkEvents { .. } => "ide.work.events",
            Self::WorkCancel { .. } => "ide.work.cancel",
            Self::WorkResult { .. } => "ide.work.result",
            Self::WorkAccept { .. } => "ide.work.accept",
            Self::WorkResume { .. } => "ide.work.resume",
            Self::WorkPlanDecide { .. } => "ide.work.plan.decide",
            Self::WorkReviewDecide { .. } => "ide.work.review.decide",
            Self::WorkRepair { .. } => "ide.work.repair",
            Self::WorkPublicationRetry { .. } => "ide.work.publication.retry",
            Self::WorkCicdStageLog { .. } => "ide.work.cicd.stage_log",
        }
    }
    pub fn is_destination(value: &str) -> bool {
        matches!(
            value,
            "ide.work.catalog"
                | "ide.work.submit"
                | "ide.work.get"
                | "ide.work.list"
                | "ide.work.events"
                | "ide.work.cancel"
                | "ide.work.result"
                | "ide.work.accept"
                | "ide.work.resume"
                | "ide.work.plan.decide"
                | "ide.work.review.decide"
                | "ide.work.repair"
                | "ide.work.publication.retry"
                | "ide.work.cicd.stage_log"
        )
    }
    pub fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::WorkSubmit { .. }
                | Self::WorkCancel { .. }
                | Self::WorkAccept { .. }
                | Self::WorkResume { .. }
                | Self::WorkPlanDecide { .. }
                | Self::WorkReviewDecide { .. }
                | Self::WorkRepair { .. }
                | Self::WorkPublicationRetry { .. }
        )
    }
    pub fn defect_metadata_version(&self) -> Option<u8> {
        match self {
            Self::WorkSubmit {
                defect_metadata_version,
                ..
            }
            | Self::WorkGet {
                defect_metadata_version,
                ..
            }
            | Self::WorkList {
                defect_metadata_version,
                ..
            } => *defect_metadata_version,
            _ => None,
        }
    }
    pub fn is_valid(&self) -> bool {
        valid_work_request_id(self.request_id())
            && self
                .defect_metadata_version()
                .is_none_or(|version| version == 1)
            && self.project_alias().is_none_or(|v| valid_work_name(v, 64))
            && self.task_id().is_none_or(valid_chat_id)
            && match self {
                Self::WorkCatalog {
                    workflow_options_version,
                    ..
                } => workflow_options_version.is_none_or(|v| v == 1),
                Self::WorkGet { .. } => true,
                Self::WorkSubmit {
                    task_kind,
                    defect,
                    mode,
                    auto_repair,
                    workflow_policy_digest,
                    workflow_policy_id,
                    base_revision,
                    agent_profile,
                    prompt,
                    acceptance_criteria,
                    idempotency_key,
                    ..
                } => {
                    valid_defect_metadata(*task_kind, defect.as_deref())
                        && valid_work_hex(base_revision, 40)
                        && workflow_policy_digest.as_deref().is_none_or(|digest| {
                            valid_work_hex(digest, 64) && *mode == WorkMode::Plan && !auto_repair
                        })
                        && workflow_policy_id.as_deref().is_none_or(|id| {
                            valid_chat_id(id) && *mode == WorkMode::Plan && !auto_repair
                        })
                        && (!auto_repair || *mode == WorkMode::Implement)
                        && valid_work_name(agent_profile, 64)
                        && valid_chat_text(prompt, MAX_WORK_PROMPT_BYTES)
                        && valid_chat_text(acceptance_criteria, MAX_WORK_CRITERIA_BYTES)
                        && valid_work_name(idempotency_key, 128)
                }
                Self::WorkList { limit, cursor, .. } => {
                    (1..=50).contains(limit) && cursor.as_deref().is_none_or(valid_chat_id)
                }
                Self::WorkEvents {
                    after_sequence,
                    limit,
                    ..
                } => *after_sequence <= MAX_WORK_INTEGER && (1..=100).contains(limit),
                Self::WorkCancel {
                    expected_revision,
                    idempotency_key,
                    ..
                } => {
                    valid_work_revision(*expected_revision) && valid_work_name(idempotency_key, 128)
                }
                Self::WorkResult {
                    attempt_id,
                    cursor,
                    limit_bytes,
                    ..
                } => {
                    valid_chat_id(attempt_id)
                        && (4..=MAX_WORK_RESULT_PAGE_BYTES).contains(limit_bytes)
                        && cursor
                            .as_deref()
                            .is_none_or(|s| work_result_cursor(s).is_some())
                }
                Self::WorkAccept {
                    expected_revision,
                    idempotency_key,
                    review_note,
                    ..
                } => {
                    valid_work_revision(*expected_revision)
                        && valid_work_name(idempotency_key, 128)
                        && optional_text(review_note, 2048)
                }
                Self::WorkPlanDecide {
                    expected_revision,
                    plan_attempt_id,
                    plan_sha256,
                    decision,
                    agent_profile,
                    idempotency_key,
                    note,
                    auto_repair,
                    ..
                } => {
                    valid_work_revision(*expected_revision)
                        && valid_chat_id(plan_attempt_id)
                        && valid_work_hex(plan_sha256, 64)
                        && valid_work_name(agent_profile, 64)
                        && valid_work_name(idempotency_key, 128)
                        && optional_text(note, 2048)
                        && (!auto_repair || *decision == WorkPlanDecision::Resume)
                        && (*decision != WorkPlanDecision::Revise || !note.trim().is_empty())
                }
                Self::WorkResume {
                    expected_revision,
                    idempotency_key,
                    agent_profile,
                    reconciliation_receipt_id,
                    note,
                    ..
                } => {
                    valid_work_revision(*expected_revision)
                        && valid_work_name(idempotency_key, 128)
                        && valid_work_name(agent_profile, 64)
                        && valid_chat_id(reconciliation_receipt_id)
                        && optional_text(note, 2048)
                }
                Self::WorkReviewDecide {
                    expected_revision,
                    review_id,
                    agent_profile,
                    note,
                    findings,
                    verified_finding_ids,
                    idempotency_key,
                    decision,
                    ..
                } => {
                    valid_work_revision(*expected_revision)
                        && valid_chat_id(review_id)
                        && valid_work_name(agent_profile, 64)
                        && optional_text(note, 2048)
                        && findings.len() <= 32
                        && findings
                            .iter()
                            .all(|f| f.is_valid() && f.status == WorkFindingStatus::Open)
                        && findings
                            .iter()
                            .map(|f| &f.finding_id)
                            .collect::<BTreeSet<_>>()
                            .len()
                            == findings.len()
                        && (verified_finding_ids.is_empty()
                            || *decision == WorkReviewDecision::Approve && !note.trim().is_empty())
                        && verified_finding_ids.len() <= 32
                        && verified_finding_ids
                            .iter()
                            .all(|id| valid_work_name(id, 64))
                        && verified_finding_ids.iter().collect::<BTreeSet<_>>().len()
                            == verified_finding_ids.len()
                        && valid_work_name(idempotency_key, 128)
                }
                Self::WorkRepair {
                    expected_revision,
                    candidate_commit,
                    agent_profile,
                    note,
                    findings,
                    idempotency_key,
                    ..
                } => {
                    valid_work_revision(*expected_revision)
                        && valid_work_hex(candidate_commit, 40)
                        && valid_work_name(agent_profile, 64)
                        && optional_text(note, 2048)
                        && (!note.trim().is_empty() || !findings.is_empty())
                        && findings.len() <= 32
                        && findings.iter().all(|finding| {
                            finding.is_valid() && finding.status == WorkFindingStatus::Open
                        })
                        && findings
                            .iter()
                            .map(|finding| &finding.finding_id)
                            .collect::<BTreeSet<_>>()
                            .len()
                            == findings.len()
                        && valid_work_name(idempotency_key, 128)
                }
                Self::WorkPublicationRetry {
                    expected_revision,
                    publication_id,
                    candidate_commit,
                    note,
                    idempotency_key,
                    ..
                } => {
                    valid_work_revision(*expected_revision)
                        && valid_chat_id(publication_id)
                        && valid_work_hex(candidate_commit, 40)
                        && optional_text(note, 2048)
                        && valid_work_name(idempotency_key, 128)
                }
                Self::WorkCicdStageLog {
                    correlation_id,
                    action_id,
                    stage_id,
                    cursor,
                    limit_bytes,
                    ..
                } => {
                    valid_chat_id(correlation_id)
                        && valid_chat_id(action_id)
                        && valid_work_name(stage_id, 64)
                        && (1..=MAX_CICD_STAGE_LOG_PAGE_BYTES).contains(limit_bytes)
                        && cursor
                            .as_deref()
                            .is_none_or(|c| work_result_cursor(c).is_some())
                }
            }
    }
}
pub fn work_result_cursor(value: &str) -> Option<(&str, u64)> {
    if value.len() > 86 {
        return None;
    }
    let (digest, offset) = value.split_once('.')?;
    if !valid_work_hex(digest, 64)
        || offset.is_empty()
        || !offset.bytes().all(|b| b.is_ascii_digit())
        || (offset.len() > 1 && offset.starts_with('0'))
    {
        return None;
    }
    let n = offset.parse().ok()?;
    (n <= MAX_WORK_RESULT_BYTES).then_some((digest, n))
}
