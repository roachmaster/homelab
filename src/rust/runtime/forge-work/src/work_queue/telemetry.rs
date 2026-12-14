//! Typed 0090 SDLC/FEBOK telemetry read views: DORA-5 metrics, TOC WIP aging,
//! authorization-gate wait dwell intervals, and defect escape distributions.
//!
//! Aligns 1:1 with the PG16 `security_invoker = true` views in migration
//! `0090_sdlc_febok_kernel.sql`:
//! - `forge_kernel.dora_metrics_v`
//! - `forge_kernel.toc_wip_aging_v`
//! - `forge_kernel.toc_authorization_gate_dwell_v`
//! - `forge_kernel.toc_authorization_gate_summary_v`
//! - `forge_kernel.defect_escape_distribution_v`
//!
//! Invariant (GOV-03): `authorization_wait` is NEVER a `WorkState`; gate wait
//! dwell is computed solely from `transition_block_decisions` intervals where
//! `block_kind = 'authorization_gate'`.

use super::types::{
    validate_project_alias, BlockKind, StageFact, StageFactRecord, TransitionBlockDecision,
    WorkItemKind, WorkItemRecord, WorkQueueError, WorkState,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

mod uuid_serde {
    use serde::{Deserialize, Deserializer, Serializer};
    use uuid::Uuid;

    pub(super) fn serialize<S: Serializer>(value: &Uuid, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Uuid, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Uuid::parse_str(&raw).map_err(serde::de::Error::custom)
    }
}

/// Request payload for reading DORA-5 metrics for one project within the store's RLS scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoraMetricsQuery {
    pub project_alias: String,
}

impl DoraMetricsQuery {
    pub fn new(project_alias: impl Into<String>) -> Self {
        Self {
            project_alias: project_alias.into(),
        }
    }

    pub fn validate(&self) -> Result<(), WorkQueueError> {
        validate_project_alias(&self.project_alias)
    }
}

/// Request payload for reading TOC WIP aging, authorization-gate dwell, and defect escapes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TocTelemetryQuery {
    pub project_alias: String,
    pub include_resolved_gates: bool,
    pub now_unix_ms: i64,
}

impl TocTelemetryQuery {
    pub fn new(
        project_alias: impl Into<String>,
        include_resolved_gates: bool,
        now_unix_ms: i64,
    ) -> Self {
        Self {
            project_alias: project_alias.into(),
            include_resolved_gates,
            now_unix_ms,
        }
    }

    pub fn validate(&self) -> Result<(), WorkQueueError> {
        validate_project_alias(&self.project_alias)
    }
}

/// Typed DORA-5 delivery metrics view matching `forge_kernel.dora_metrics_v`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoraMetricsView {
    pub owner_id: String,
    pub project_alias: String,
    pub deployment_count: i64,
    pub active_span_days: f64,
    pub deployment_frequency_per_day: f64,
    pub lead_time_seconds_avg: Option<f64>,
    pub lead_time_seconds_p50: Option<f64>,
    pub failed_deployment_count: i64,
    pub change_fail_percentage: Option<f64>,
    pub recovered_failure_count: i64,
    pub failed_deployment_recovery_seconds_avg: Option<f64>,
    pub failed_deployment_recovery_seconds_p50: Option<f64>,
    pub rework_deployment_count: i64,
    pub deployment_rework_rate_percentage: Option<f64>,
}

impl DoraMetricsView {
    pub fn empty(owner_id: impl Into<String>, project_alias: impl Into<String>) -> Self {
        Self {
            owner_id: owner_id.into(),
            project_alias: project_alias.into(),
            deployment_count: 0,
            active_span_days: 0.0,
            deployment_frequency_per_day: 0.0,
            lead_time_seconds_avg: None,
            lead_time_seconds_p50: None,
            failed_deployment_count: 0,
            change_fail_percentage: None,
            recovered_failure_count: 0,
            failed_deployment_recovery_seconds_avg: None,
            failed_deployment_recovery_seconds_p50: None,
            rework_deployment_count: 0,
            deployment_rework_rate_percentage: None,
        }
    }
}

/// Active WIP aging row matching `forge_kernel.toc_wip_aging_v`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TocWipAgingRow {
    pub owner_id: String,
    pub project_alias: String,
    pub work_state: WorkState,
    pub wip_count: i64,
    pub min_dwell_seconds: f64,
    pub avg_dwell_seconds: f64,
    pub max_dwell_seconds: f64,
    pub p95_dwell_seconds: f64,
    pub oldest_entered_at_unix_ms: i64,
}

/// Per-decision authorization-gate wait interval matching `forge_kernel.toc_authorization_gate_dwell_v`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TocAuthorizationGateDwellRow {
    #[serde(with = "uuid_serde")]
    pub decision_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    #[serde(with = "uuid_serde")]
    pub work_item_id: Uuid,
    pub transition: String,
    pub rule_id: String,
    pub policy_version: String,
    pub blocked_at_unix_ms: i64,
    pub resolved_at_unix_ms: Option<i64>,
    pub is_open: bool,
    pub wait_dwell_seconds: f64,
}

/// Aggregate authorization-gate wait summary matching `forge_kernel.toc_authorization_gate_summary_v`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TocAuthorizationGateSummaryView {
    pub owner_id: String,
    pub project_alias: String,
    pub total_gate_decisions: i64,
    pub open_gate_decisions: i64,
    pub resolved_gate_decisions: i64,
    pub total_wait_dwell_seconds: f64,
    pub avg_wait_dwell_seconds: Option<f64>,
    pub max_wait_dwell_seconds: Option<f64>,
    pub p95_wait_dwell_seconds: Option<f64>,
}

impl TocAuthorizationGateSummaryView {
    pub fn empty(owner_id: impl Into<String>, project_alias: impl Into<String>) -> Self {
        Self {
            owner_id: owner_id.into(),
            project_alias: project_alias.into(),
            total_gate_decisions: 0,
            open_gate_decisions: 0,
            resolved_gate_decisions: 0,
            total_wait_dwell_seconds: 0.0,
            avg_wait_dwell_seconds: None,
            max_wait_dwell_seconds: None,
            p95_wait_dwell_seconds: None,
        }
    }
}

/// Defect escape cluster matching `forge_kernel.defect_escape_distribution_v`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectEscapeRow {
    pub owner_id: String,
    pub project_alias: String,
    pub expected_catch_stage: String,
    pub caught_at_stage: String,
    pub defect_code: String,
    pub defect_category: String,
    pub defect_count: i64,
    pub escaped_count: i64,
}

/// Composite Theory-of-Constraints + defect-escape view over the 0090 schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TocTelemetryView {
    pub owner_id: String,
    pub project_alias: String,
    pub wip_aging: Vec<TocWipAgingRow>,
    pub authorization_gate_summary: TocAuthorizationGateSummaryView,
    pub authorization_gate_dwell: Vec<TocAuthorizationGateDwellRow>,
    pub defect_escapes: Vec<DefectEscapeRow>,
}

/// Minimal in-memory DefectRca projection used by `MemoryWorkQueueStore` to mirror
/// `forge_kernel.defect_rcas` joins inside `dora_metrics_v` and `defect_escape_distribution_v`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TelemetryDefectRcaRecord {
    pub owner_id: String,
    pub project_alias: String,
    pub work_item_id: Option<Uuid>,
    pub candidate_tree_sha: Option<String>,
    pub caught_at_stage: String,
    pub expected_catch_stage: String,
    pub defect_codes: Vec<String>,
}

/// PostgreSQL-compatible continuous percentile (`percentile_cont(p)`) over a non-empty slice.
pub fn percentile_cont(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    if sorted.len() == 1 {
        return Some(sorted[0]);
    }
    let clamped = p.clamp(0.0, 1.0);
    let pos = clamped * ((sorted.len() - 1) as f64);
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        Some(sorted[lo])
    } else {
        let frac = pos - (lo as f64);
        Some(sorted[lo] + frac * (sorted[hi] - sorted[lo]))
    }
}

/// Pure in-memory equivalent of `forge_kernel.dora_metrics_v`.
pub fn compute_dora_metrics(
    owner_id: &str,
    project_alias: &str,
    work_items: &[&WorkItemRecord],
    stage_facts: &[&StageFactRecord],
    block_decisions: &[&TransitionBlockDecision],
    defect_rcas: &[&TelemetryDefectRcaRecord],
) -> DoraMetricsView {
    struct DeployPoint {
        deployed_at_ms: i64,
        lead_time_secs: f64,
        failed: bool,
        rework: bool,
    }

    let items_by_id: BTreeMap<Uuid, &WorkItemRecord> =
        work_items.iter().map(|w| (w.work_item_id, *w)).collect();
    let merged_by_tree: BTreeMap<&str, i64> = stage_facts
        .iter()
        .filter(|f| f.stage_fact == StageFact::Merged)
        .map(|f| (f.candidate_tree_sha.as_str(), f.recorded_at_ms))
        .collect();

    let mut deploys = Vec::new();
    for fact in stage_facts
        .iter()
        .filter(|f| f.stage_fact == StageFact::Deployed)
    {
        let item = fact
            .work_item_id
            .and_then(|id| items_by_id.get(&id).copied());
        let origin_ms = merged_by_tree
            .get(fact.candidate_tree_sha.as_str())
            .copied()
            .or_else(|| item.map(|w| w.created_at_ms))
            .unwrap_or(fact.recorded_at_ms);
        let lead_time_secs = ((fact.recorded_at_ms - origin_ms) as f64) / 1000.0;

        let has_stage_failure = fact.work_item_id.is_some_and(|wi_id| {
            block_decisions.iter().any(|b| {
                b.work_item_id == wi_id
                    && b.block_kind == BlockKind::StageFailure
                    && b.blocked_at_ms >= fact.recorded_at_ms
            })
        });
        let rca_matches = |rca: &&TelemetryDefectRcaRecord| -> bool {
            (fact.work_item_id.is_some() && rca.work_item_id == fact.work_item_id)
                || rca.candidate_tree_sha.as_deref() == Some(fact.candidate_tree_sha.as_str())
        };
        let has_qa_or_prod_rca = defect_rcas.iter().any(|rca| {
            rca_matches(rca) && matches!(rca.caught_at_stage.as_str(), "stage4_qa" | "production")
        });
        let failed = has_stage_failure || has_qa_or_prod_rca;

        let is_rework = item
            .is_some_and(|w| matches!(w.work_kind, WorkItemKind::Defect | WorkItemKind::Incident))
            || defect_rcas.iter().any(rca_matches);

        deploys.push(DeployPoint {
            deployed_at_ms: fact.recorded_at_ms,
            lead_time_secs,
            failed,
            rework: is_rework,
        });
    }

    if deploys.is_empty() {
        return DoraMetricsView::empty(owner_id, project_alias);
    }

    let deployment_count = deploys.len() as i64;
    let min_ms = deploys.iter().map(|d| d.deployed_at_ms).min().unwrap();
    let max_ms = deploys.iter().map(|d| d.deployed_at_ms).max().unwrap();
    let span_days = (((max_ms - min_ms) as f64) / 1000.0 / 86_400.0).max(1.0);
    let deployment_frequency_per_day = (deployment_count as f64) / span_days;

    let lead_times: Vec<f64> = deploys.iter().map(|d| d.lead_time_secs).collect();
    let lead_time_seconds_avg = Some(lead_times.iter().sum::<f64>() / (lead_times.len() as f64));
    let lead_time_seconds_p50 = percentile_cont(&lead_times, 0.5);

    let failed_deployment_count = deploys.iter().filter(|d| d.failed).count() as i64;
    let change_fail_percentage =
        Some((failed_deployment_count as f64) * 100.0 / (deployment_count as f64));

    let rework_deployment_count = deploys.iter().filter(|d| d.rework).count() as i64;
    let deployment_rework_rate_percentage =
        Some((rework_deployment_count as f64) * 100.0 / (deployment_count as f64));

    let mut recovery_secs = Vec::new();
    for failed in deploys.iter().filter(|d| d.failed) {
        if let Some(recovered_ms) = deploys
            .iter()
            .filter(|ok| !ok.failed && ok.deployed_at_ms > failed.deployed_at_ms)
            .map(|ok| ok.deployed_at_ms)
            .min()
        {
            recovery_secs.push(((recovered_ms - failed.deployed_at_ms) as f64) / 1000.0);
        }
    }
    let recovered_failure_count = recovery_secs.len() as i64;
    let failed_deployment_recovery_seconds_avg = if recovery_secs.is_empty() {
        None
    } else {
        Some(recovery_secs.iter().sum::<f64>() / (recovery_secs.len() as f64))
    };
    let failed_deployment_recovery_seconds_p50 = percentile_cont(&recovery_secs, 0.5);

    DoraMetricsView {
        owner_id: owner_id.to_owned(),
        project_alias: project_alias.to_owned(),
        deployment_count,
        active_span_days: span_days,
        deployment_frequency_per_day,
        lead_time_seconds_avg,
        lead_time_seconds_p50,
        failed_deployment_count,
        change_fail_percentage,
        recovered_failure_count,
        failed_deployment_recovery_seconds_avg,
        failed_deployment_recovery_seconds_p50,
        rework_deployment_count,
        deployment_rework_rate_percentage,
    }
}

/// Pure in-memory equivalent of `toc_wip_aging_v`, `toc_authorization_gate_summary_v`,
/// `toc_authorization_gate_dwell_v`, and `defect_escape_distribution_v`.
pub fn compute_toc_telemetry(
    owner_id: &str,
    project_alias: &str,
    work_items: &[&WorkItemRecord],
    block_decisions: &[&TransitionBlockDecision],
    defect_rcas: &[&TelemetryDefectRcaRecord],
    include_resolved_gates: bool,
    now_unix_ms: i64,
) -> TocTelemetryView {
    // 1. WIP aging grouped strictly by locked non-terminal WorkState.
    let mut by_state: BTreeMap<WorkState, Vec<&WorkItemRecord>> = BTreeMap::new();
    for item in work_items.iter().filter(|w| !w.work_state.is_terminal()) {
        by_state.entry(item.work_state).or_default().push(*item);
    }
    let mut wip_aging = Vec::with_capacity(by_state.len());
    for (state, group) in by_state {
        let dwells: Vec<f64> = group
            .iter()
            .map(|w| ((now_unix_ms - w.state_entered_at_ms) as f64) / 1000.0)
            .collect();
        let min_dwell_seconds = dwells.iter().copied().fold(f64::INFINITY, f64::min);
        let max_dwell_seconds = dwells.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let avg_dwell_seconds = dwells.iter().sum::<f64>() / (dwells.len() as f64);
        let p95_dwell_seconds = percentile_cont(&dwells, 0.95).unwrap_or(0.0);
        let oldest_entered_at_unix_ms = group
            .iter()
            .map(|w| w.state_entered_at_ms)
            .min()
            .unwrap_or(now_unix_ms);
        wip_aging.push(TocWipAgingRow {
            owner_id: owner_id.to_owned(),
            project_alias: project_alias.to_owned(),
            work_state: state,
            wip_count: group.len() as i64,
            min_dwell_seconds,
            avg_dwell_seconds,
            max_dwell_seconds,
            p95_dwell_seconds,
            oldest_entered_at_unix_ms,
        });
    }

    // 2. Authorization-gate dwell intervals & summary (`block_kind = 'authorization_gate'`).
    let mut all_gate_rows: Vec<TocAuthorizationGateDwellRow> = block_decisions
        .iter()
        .filter(|b| b.block_kind == BlockKind::AuthorizationGate)
        .map(|b| {
            let end_ms = b.resolved_at_ms.unwrap_or(now_unix_ms);
            let wait_dwell_seconds = ((end_ms - b.blocked_at_ms) as f64) / 1000.0;
            TocAuthorizationGateDwellRow {
                decision_id: b.decision_id,
                owner_id: b.owner_id.clone(),
                project_alias: b.project_alias.clone(),
                work_item_id: b.work_item_id,
                transition: b.transition.clone(),
                rule_id: b.rule_id.clone(),
                policy_version: b.policy_version.clone(),
                blocked_at_unix_ms: b.blocked_at_ms,
                resolved_at_unix_ms: b.resolved_at_ms,
                is_open: b.resolved_at_ms.is_none(),
                wait_dwell_seconds,
            }
        })
        .collect();
    all_gate_rows.sort_by_key(|r| (r.blocked_at_unix_ms, r.decision_id));

    let authorization_gate_summary = if all_gate_rows.is_empty() {
        TocAuthorizationGateSummaryView::empty(owner_id, project_alias)
    } else {
        let total_gate_decisions = all_gate_rows.len() as i64;
        let open_gate_decisions = all_gate_rows.iter().filter(|r| r.is_open).count() as i64;
        let resolved_gate_decisions = total_gate_decisions - open_gate_decisions;
        let dwells: Vec<f64> = all_gate_rows.iter().map(|r| r.wait_dwell_seconds).collect();
        let total_wait_dwell_seconds = dwells.iter().sum::<f64>();
        let avg_wait_dwell_seconds = Some(total_wait_dwell_seconds / (dwells.len() as f64));
        let max_wait_dwell_seconds = Some(dwells.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        let p95_wait_dwell_seconds = percentile_cont(&dwells, 0.95);
        TocAuthorizationGateSummaryView {
            owner_id: owner_id.to_owned(),
            project_alias: project_alias.to_owned(),
            total_gate_decisions,
            open_gate_decisions,
            resolved_gate_decisions,
            total_wait_dwell_seconds,
            avg_wait_dwell_seconds,
            max_wait_dwell_seconds,
            p95_wait_dwell_seconds,
        }
    };

    let authorization_gate_dwell = if include_resolved_gates {
        all_gate_rows
    } else {
        all_gate_rows.into_iter().filter(|r| r.is_open).collect()
    };

    // 3. Defect escape distribution grouped by (expected, caught, code, category).
    let mut escape_map: BTreeMap<(String, String, String, String), (i64, i64)> = BTreeMap::new();
    for rca in defect_rcas {
        let escaped = i64::from(rca.caught_at_stage != rca.expected_catch_stage);
        for code in &rca.defect_codes {
            let category = code.split('-').next().unwrap_or("UNK").to_owned();
            let entry = escape_map
                .entry((
                    rca.expected_catch_stage.clone(),
                    rca.caught_at_stage.clone(),
                    code.clone(),
                    category,
                ))
                .or_insert((0, 0));
            entry.0 += 1;
            entry.1 += escaped;
        }
    }
    let defect_escapes = escape_map
        .into_iter()
        .map(
            |(
                (expected_catch_stage, caught_at_stage, defect_code, defect_category),
                (defect_count, escaped_count),
            )| DefectEscapeRow {
                owner_id: owner_id.to_owned(),
                project_alias: project_alias.to_owned(),
                expected_catch_stage,
                caught_at_stage,
                defect_code,
                defect_category,
                defect_count,
                escaped_count,
            },
        )
        .collect();

    TocTelemetryView {
        owner_id: owner_id.to_owned(),
        project_alias: project_alias.to_owned(),
        wip_aging,
        authorization_gate_summary,
        authorization_gate_dwell,
        defect_escapes,
    }
}
