//! Defect notice consumption, repair task submission via WorkService (`ide.work.submit`),
//! and lease settlement (`defect.dlq.settle@1`) owned by the coding worker.

use forge_core::io_client::IoClient;
use forge_postgres::{worker_composition::pg_config_for, PgConfig, PgDefectDlqStore};
use forge_work::branch_guardian::dlq::{
    is_valid_agent, DefectAck, DefectConsumeOutcome, DefectConsumer, DefectRepairTask, DefectTier,
    DlqError, DlqSettleReceipt, Uuid,
};
use forge_work::work_api::{self, WorkDestination};
use forge_work::worker::{config::WorkerConfig, runner::StopFlag};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const WORK_SUBMIT_DESTINATION: &str = "ide.work.submit";
const MAX_SUBMIT_RESPONSE_BYTES: u64 = 256 * 1024;
const DEFAULT_DISPATCH_PATH: &str = "/forge/v1/dispatch";

/// Typed configuration for submitting claimed defects to WorkService (`ide.work.submit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DefectSubmitConfig {
    pub dispatch_url: String,
    pub token_file: PathBuf,
    pub workflow_policy_digest: Option<String>,
}

impl DefectSubmitConfig {
    pub(super) fn validate(&self) -> Result<(), String> {
        let _ = normalize_dispatch_url(&self.dispatch_url)?;
        if self.token_file.as_os_str().is_empty()
            || !self.token_file.is_absolute()
            || self
                .token_file
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err("defect work-submit token_file must be a clean absolute path".into());
        }
        let _ = read_validated_token(&self.token_file)?;
        if let Some(digest) = &self.workflow_policy_digest {
            if !is_lower_hex(digest, 64) {
                return Err(
                    "FORGE_WORK_POLICY_DIGEST must be a 64-character lowercase hex digest".into(),
                );
            }
        }
        Ok(())
    }
}

/// Normalize `http(s)://host[:port]` or `http(s)://host[:port]/forge/v1/dispatch`
/// into the canonical `/forge/v1/dispatch` URL.
pub(super) fn normalize_dispatch_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let candidate = if trimmed.ends_with(DEFAULT_DISPATCH_PATH) {
        trimmed.to_string()
    } else {
        format!("{trimmed}{DEFAULT_DISPATCH_PATH}")
    };
    let uri = candidate
        .parse::<ureq::http::Uri>()
        .map_err(|_| "FORGE_DISPATCH_BASE_URL must be a valid http(s) URL".to_string())?;
    let scheme_ok = matches!(uri.scheme_str(), Some("http" | "https"));
    let host_ok = uri.host().is_some_and(|h| !h.is_empty());
    let path_ok = uri.path() == DEFAULT_DISPATCH_PATH;
    if !scheme_ok || !host_ok || !path_ok || uri.query().is_some() {
        return Err(
            "FORGE_DISPATCH_BASE_URL must be an http(s) origin or `/forge/v1/dispatch` URL".into(),
        );
    }
    Ok(candidate)
}

fn read_validated_token(path: &Path) -> Result<String, String> {
    let raw = std::fs::read_to_string(path).map_err(|err| {
        format!(
            "cannot read work-submit credential `{}`: {err}",
            path.display()
        )
    })?;
    let token = raw.trim();
    if !(32..=128).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(
            "work-submit credential file must contain 32..=128 ASCII hex characters".into(),
        );
    }
    Ok(token.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DefectScope {
    agent: String,
    project: String,
    agent_profile: String,
    submit_mode: String,
}

/// Prepared `ide.work.submit` payload for one claimed defect repair task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkRepairSubmitRequest {
    pub request_id: String,
    pub body: Value,
}

/// Confirmed submission receipt returned by WorkService (`202 work_submitted`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SubmittedRepairTask {
    pub task_id: Uuid,
}

/// Outcome of successfully handing off a claimed defect to WorkService and settling its DLQ lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DefectHandoffOutcome {
    pub task_id: Uuid,
    pub receipt: DlqSettleReceipt,
}

/// Failure modes during defect handoff; submission failures deliberately leave the DLQ lease
/// unsettled so it lapses naturally for retry without calling `release()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DefectHandoffError {
    BuildRequest(String),
    SubmitFailed(String),
    SettleFailed { task_id: Uuid, error: DlqError },
}

/// Canonical `/forge/v1/dispatch` (`ide.work.submit`) `IoClient` adapter for WorkService.
pub(super) struct HttpWorkSubmitClient {
    dispatch_url: String,
    token_file: PathBuf,
    agent: ureq::Agent,
}

impl HttpWorkSubmitClient {
    pub(super) fn new(dispatch_url: String, token_file: PathBuf) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        Self {
            dispatch_url,
            token_file,
            agent,
        }
    }
}

impl IoClient for HttpWorkSubmitClient {
    type Request = WorkRepairSubmitRequest;
    type Response = SubmittedRepairTask;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let token = read_validated_token(&self.token_file)?;
        let payload = serde_json::to_vec(&request.body)
            .map_err(|err| format!("failed to serialize work_submit request: {err}"))?;
        let mut response = self
            .agent
            .post(&self.dispatch_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Forge-Envelope-Version", "1")
            .header("Forge-Contract-Version", "1")
            .header("Forge-Destination", WORK_SUBMIT_DESTINATION)
            .header("Forge-Request-Id", &request.request_id)
            .send(payload.as_slice())
            .map_err(|err| format!("work_submit dispatch unreachable: {err}"))?;

        let status = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_SUBMIT_RESPONSE_BYTES)
            .read_to_vec()
            .map_err(|err| format!("cannot read work_submit response: {err}"))?;
        let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

        if status != 202 {
            let code = parsed
                .pointer("/event/code")
                .and_then(Value::as_str)
                .or_else(|| parsed.get("error").and_then(Value::as_str))
                .unwrap_or("rejected");
            return Err(format!("work_submit rejected with HTTP {status} ({code})"));
        }
        if parsed.pointer("/event/kind").and_then(Value::as_str) != Some("work_submitted") {
            return Err("work_submit returned unexpected response event kind".into());
        }
        let task_id_str = parsed
            .pointer("/event/task_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "work_submit response missing event.task_id".to_string())?;
        let task_id = Uuid::parse_str(task_id_str)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| "work_submit response returned invalid task_id".to_string())?;
        Ok(SubmittedRepairTask { task_id })
    }
}

pub(super) struct DefectLoop {
    database: PgConfig,
    scopes: Vec<DefectScope>,
    submit_config: DefectSubmitConfig,
}

// The PostgreSQL notice belongs to the relay. A committed claim prevents
// repeated delivery here, and expiry makes an interrupted claim recoverable.
struct RetainedNotice;
impl IoClient for RetainedNotice {
    type Request = DefectAck;
    type Response = ();
    type Error = DlqError;

    fn execute(&self, _: DefectAck) -> Result<(), DlqError> {
        Ok(())
    }
}

impl DefectLoop {
    pub(super) fn prepare(
        config: &WorkerConfig,
        submit_config: Option<DefectSubmitConfig>,
    ) -> Result<Option<Self>, String> {
        let mut scope_map: BTreeMap<(String, String), DefectScope> = BTreeMap::new();
        for profile in config.profiles.iter().filter(|profile| {
            config.allow_implement
                && profile.execution_enabled
                && profile.modes.iter().any(|mode| mode == "implement")
        }) {
            let Some(agent) = profile.branch.strip_prefix("feature/") else {
                continue;
            };
            if !is_valid_agent(agent) {
                continue;
            }
            let submit_mode = if profile.modes.iter().any(|mode| mode == "plan") {
                "plan"
            } else {
                "implement"
            };
            for (project, _) in &config.projects {
                scope_map
                    .entry((agent.to_owned(), project.clone()))
                    .or_insert_with(|| DefectScope {
                        agent: agent.to_owned(),
                        project: project.clone(),
                        agent_profile: profile.alias.clone(),
                        submit_mode: submit_mode.to_owned(),
                    });
            }
        }
        if scope_map.is_empty() {
            return Ok(None);
        }
        let Some(mut submit_config) = submit_config else {
            eprintln!(
                "forge-coding-worker: defect auto-enqueue disabled (FORGE_DISPATCH_BASE_URL not configured)"
            );
            return Ok(None);
        };
        submit_config.dispatch_url = normalize_dispatch_url(&submit_config.dispatch_url)?;
        submit_config.validate()?;
        Ok(Some(Self {
            database: pg_config_for(config, false),
            scopes: scope_map.into_values().collect(),
            submit_config,
        }))
    }

    pub(super) fn spawn(self, stop: StopFlag) -> JoinHandle<()> {
        thread::spawn(move || {
            let store = PgDefectDlqStore::new(self.database);
            let submitter = HttpWorkSubmitClient::new(
                self.submit_config.dispatch_url,
                self.submit_config.token_file,
            );
            let workflow_policy_digest = self.submit_config.workflow_policy_digest;
            let consumers = self
                .scopes
                .iter()
                .map(|scope| {
                    DefectConsumer::new(
                        &scope.agent,
                        Some(scope.project.clone()),
                        300,
                        &store,
                        RetainedNotice,
                    )
                    .map(|consumer| (scope, consumer))
                })
                .collect::<Result<Vec<_>, _>>();
            let Ok(consumers) = consumers else {
                eprintln!("forge-coding-worker: invalid defect consumer scope");
                stop.set();
                return;
            };
            while !stop.is_set() {
                for (scope, consumer) in &consumers {
                    if stop.is_set() {
                        break;
                    }
                    let notice = store.next_notice(
                        &scope.project,
                        &scope.agent,
                        &consumer.subscribed_subjects(),
                    );
                    match notice.and_then(|notice| {
                        notice
                            .map(|notice| consumer.consume(&notice.subject, &notice.payload))
                            .transpose()
                    }) {
                        Ok(Some(DefectConsumeOutcome::Claimed { task, .. })) => {
                            log_handoff_result(handoff(
                                consumer,
                                &submitter,
                                &scope.agent_profile,
                                &scope.submit_mode,
                                workflow_policy_digest.as_deref(),
                                task,
                            ));
                        }
                        Ok(_) => (),
                        Err(error) => {
                            eprintln!("forge-coding-worker: defect notice: {}", error.code())
                        }
                    }
                    if !stop.is_set() {
                        // Authoritative scan also recovers work after outbox pruning.
                        match consumer.claim_next() {
                            Ok(Some(task)) => {
                                log_handoff_result(handoff(
                                    consumer,
                                    &submitter,
                                    &scope.agent_profile,
                                    &scope.submit_mode,
                                    workflow_policy_digest.as_deref(),
                                    task,
                                ));
                            }
                            Ok(None) => (),
                            Err(error) => {
                                eprintln!("forge-coding-worker: defect scan: {}", error.code())
                            }
                        }
                    }
                }
                stop.wait_timeout(2.0);
            }
        })
    }
}

fn log_handoff_result(result: Result<DefectHandoffOutcome, DefectHandoffError>) {
    match result {
        Ok(_) => {}
        Err(DefectHandoffError::BuildRequest(msg)) => {
            eprintln!("forge-coding-worker: defect repair request build failed: {msg}");
        }
        Err(DefectHandoffError::SubmitFailed(msg)) => {
            eprintln!("forge-coding-worker: defect repair submission failed (lease left unsettled for retry): {msg}");
        }
        Err(DefectHandoffError::SettleFailed { task_id, error }) => {
            eprintln!(
                "forge-coding-worker: defect repair task {task_id} submitted but dlq settle failed: {}",
                error.code()
            );
        }
    }
}

/// Submit a claimed defect as a real WorkService repair task (`ide.work.submit`), then settle
/// its `FORGE_DEFECTS` lease via `defect.dlq.settle@1`.
///
/// If submission fails for any reason, the defect is NOT settled (and never released); its
/// lease lapses naturally for retry.
pub(super) fn handoff<A, S>(
    consumer: &DefectConsumer<'_, A>,
    submitter: &S,
    agent_profile: &str,
    mode: &str,
    workflow_policy_digest: Option<&str>,
    task: DefectRepairTask,
) -> Result<DefectHandoffOutcome, DefectHandoffError>
where
    A: IoClient<Request = DefectAck, Response = (), Error = DlqError>,
    S: IoClient<Request = WorkRepairSubmitRequest, Response = SubmittedRepairTask, Error = String>,
{
    let request = build_repair_submit_request(&task, agent_profile, mode, workflow_policy_digest)
        .map_err(DefectHandoffError::BuildRequest)?;
    let submitted = submitter
        .execute(request)
        .map_err(DefectHandoffError::SubmitFailed)?;

    let summary = sanitize_bounded(
        &format!(
            "submitted repair task {} (profile {}, mode {}) for defect {} on {}",
            submitted.task_id, agent_profile, mode, task.defect_id, task.target_branch
        ),
        4096,
        false,
    );
    let receipt = consumer
        .settle_repair(
            task.defect_id,
            task.lease_token,
            task.healthy_anchor_oid,
            task.healthy_tree_sha,
            Some(summary),
        )
        .map_err(|error| DefectHandoffError::SettleFailed {
            task_id: submitted.task_id,
            error,
        })?;
    Ok(DefectHandoffOutcome {
        task_id: submitted.task_id,
        receipt,
    })
}

/// Build and self-validate an `ide.work.submit` payload for a claimed `DefectRepairTask`.
pub(super) fn build_repair_submit_request(
    task: &DefectRepairTask,
    agent_profile: &str,
    mode: &str,
    workflow_policy_digest: Option<&str>,
) -> Result<WorkRepairSubmitRequest, String> {
    let request_id = format!("defect-repair-{}-{}", task.defect_id, task.repair_attempts);
    let idempotency_key = request_id.clone();

    let severity = match task.failed_tier {
        DefectTier::Rc => "critical",
        DefectTier::Main => "high",
    };
    let summary = non_blank_bounded(&task.failure_summary, 512, "Defect repair failure", false);
    let observed = non_blank_bounded(
        &task.failure_summary,
        4096,
        "Verification gate failed",
        false,
    );
    let expected = non_blank_bounded(
        &format!(
            "Target `{}` passes {} verification (order {}) on `{}`",
            task.repro_target,
            task.failed_tier.as_str(),
            task.required_order.rank(),
            task.target_branch,
        ),
        4096,
        "Verification gate passes",
        false,
    );
    let repo_path = valid_defect_repo_path(&task.repro_target);
    let function = non_blank_bounded(&task.repro_target, 512, "defect_repro", true);
    let evidence = non_blank_bounded(
        &format!(
            "defect_id={} failed_tier={} required_order={} source_branch={} target_branch={} author_agent={} assigned_agent={} culprit_oid={} healthy_anchor_oid={} healthy_tree_sha={} repro_target={} failure_artifact_sha256={} attempt={}/{}",
            task.defect_id,
            task.failed_tier.as_str(),
            task.required_order.rank(),
            task.source_branch,
            task.target_branch,
            task.author_agent,
            task.assigned_agent,
            task.culprit_oid,
            task.healthy_anchor_oid,
            task.healthy_tree_sha,
            task.repro_target,
            task.failure_artifact_sha256,
            task.repair_attempts.saturating_add(1),
            task.max_attempts,
        ),
        8192,
        "defect evidence",
        false,
    );
    let prompt = non_blank_bounded(
        &format!(
            "Repair filed {} defect {} (order {}, attempt {}/{}) on branch `{}`.\n\
             Repro target: {}\n\
             Culprit commit: {}\n\
             Healthy anchor commit: {}\n\
             Failure summary: {}\n\
             Failure artifact SHA-256: {}",
            task.failed_tier.as_str(),
            task.defect_id,
            task.required_order.rank(),
            task.repair_attempts.saturating_add(1),
            task.max_attempts,
            task.target_branch,
            task.repro_target,
            task.culprit_oid,
            task.healthy_anchor_oid,
            task.failure_summary,
            task.failure_artifact_sha256,
        ),
        8192,
        "Repair claimed defect",
        false,
    );
    let acceptance_criteria = non_blank_bounded(
        &format!(
            "Reproduce `{}` against culprit `{}` on `{}`, fix the root cause without weakening gates, pass order-{} verification, and preserve Forge boundaries.",
            task.repro_target,
            task.culprit_oid,
            task.target_branch,
            task.required_order.rank(),
        ),
        4096,
        "Reproduce and fix defect cleanly",
        false,
    );

    let mut body = json!({
        "kind": "work_submit",
        "request_id": request_id,
        "project_alias": task.project_alias,
        "base_revision": task.healthy_anchor_oid,
        "mode": mode,
        "agent_profile": agent_profile,
        "prompt": prompt,
        "acceptance_criteria": acceptance_criteria,
        "idempotency_key": idempotency_key,
        "auto_repair": true,
        "task_kind": "defect",
        "defect": {
            "summary": summary,
            "location": {
                "repo_path": repo_path,
                "function": function,
                "commit": task.culprit_oid,
            },
            "observed_behavior": observed,
            "expected_behavior": expected,
            "severity": severity,
            "evidence": evidence,
        },
    });
    if let Some(digest) = workflow_policy_digest {
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "workflow_policy_digest".to_string(),
                Value::String(digest.to_string()),
            );
        }
    }

    work_api::decode(WorkDestination::Submit, &request_id, &body)
        .map_err(|err| format!("generated work_submit body failed wire validation: {err:?}"))?;

    Ok(WorkRepairSubmitRequest { request_id, body })
}

fn valid_defect_repo_path(repro_target: &str) -> String {
    let cleaned = sanitize_bounded(repro_target.trim(), 1024, true);
    let ok = !cleaned.is_empty()
        && !cleaned.starts_with('/')
        && !cleaned.contains('\\')
        && cleaned
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."));
    if ok {
        cleaned
    } else {
        "src/rust".to_string()
    }
}

fn sanitize_bounded(raw: &str, max_bytes: usize, strip_newlines_and_tabs: bool) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        let mapped = if strip_newlines_and_tabs {
            if ch < ' ' || ('\u{7f}'..='\u{9f}').contains(&ch) {
                ' '
            } else {
                ch
            }
        } else if (ch < ' ' && ch != '\t' && ch != '\n') || ('\u{7f}'..='\u{9f}').contains(&ch) {
            ' '
        } else {
            ch
        };
        if out.len() + mapped.len_utf8() > max_bytes {
            break;
        }
        out.push(mapped);
    }
    out
}

fn non_blank_bounded(
    raw: &str,
    max_bytes: usize,
    fallback: &str,
    strip_newlines_and_tabs: bool,
) -> String {
    let cleaned = sanitize_bounded(raw, max_bytes, strip_newlines_and_tabs);
    if cleaned.trim().is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn is_lower_hex(raw: &str, len: usize) -> bool {
    raw.len() == len
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_host::runner_http::{serve_with_scoped_credentials, Services};
    use forge_work::branch_guardian::dlq::{DefectRecord, DefectStatus, MemoryDlqStore};
    use forge_work::catalog::WorkCatalog;
    use forge_work::decision_requests::{
        ExternalOverrideRequest, ExternalRecoveryRequest, HandoffAuthority, HandoffRequest,
        PlanDecideRequest, PublicationRetryRequest, RepairRequest, ReviewDecideRequest,
    };
    use forge_work::port_admission::WorkAdmissionPort;
    use forge_work::port_decision::WorkDecisionPort;
    use forge_work::port_read::WorkReadPort;
    use forge_work::work_api::{NoPolicyIdentity, WorkApiService, WorkCatalogPort};
    use forge_work::work_config::{parse_work_config, WorkApiConfig};
    use forge_work::work_error::WorkError;
    use forge_work::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
    use forge_work::work_types::{
        ControlOutcome, EventPage, PolicyIdentity, ResultChunk, StageLogView, TaskPage,
        TaskSummary, TaskView,
    };
    use forge_work::worker::config::parse_config;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    const OPERATOR_TOKEN: &str = "11111111111111111111111111111111";
    const SUBMIT_TOKEN: &str = "22222222222222222222222222222222";

    fn sample_defect(defect_id: Uuid) -> DefectRecord {
        DefectRecord {
            defect_id,
            owner_id: "mission-control".into(),
            project_alias: "homelab".into(),
            guardian_turn_id: Uuid::from_u128(500),
            failed_tier: DefectTier::Main,
            healthy_anchor_oid: "a".repeat(40),
            healthy_tree_sha: "1".repeat(40),
            culprit_oid: "b".repeat(40),
            author_agent: "agy".into(),
            source_branch: "refs/heads/feature/agy".into(),
            repro_target: "src/rust/runtime/forge-work".into(),
            failure_summary: "order-2 verification failed on main".into(),
            failure_artifact_sha256: "f".repeat(64),
            status: DefectStatus::Open,
            assigned_agent: None,
            lease_token: None,
            lease_expires_at_unix_ms: None,
            repair_attempts: 0,
            max_attempts: 3,
            no_progress_streak: 0,
            last_attempt_tree_sha: None,
            resolved_by_oid: None,
            created_at_unix_ms: 1_800_000_000_000,
        }
    }

    #[derive(Clone)]
    struct SpySubmitter {
        requests: Arc<Mutex<Vec<WorkRepairSubmitRequest>>>,
        next_result: Arc<Mutex<Result<Uuid, String>>>,
    }

    impl SpySubmitter {
        fn ok(task_id: Uuid) -> Self {
            Self {
                requests: Arc::new(Mutex::new(Vec::new())),
                next_result: Arc::new(Mutex::new(Ok(task_id))),
            }
        }

        fn fail(msg: &str) -> Self {
            Self {
                requests: Arc::new(Mutex::new(Vec::new())),
                next_result: Arc::new(Mutex::new(Err(msg.to_string()))),
            }
        }
    }

    impl IoClient for SpySubmitter {
        type Request = WorkRepairSubmitRequest;
        type Response = SubmittedRepairTask;
        type Error = String;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            self.requests.lock().unwrap().push(request);
            match &*self.next_result.lock().unwrap() {
                Ok(task_id) => Ok(SubmittedRepairTask { task_id: *task_id }),
                Err(msg) => Err(msg.clone()),
            }
        }
    }

    #[test]
    fn claimed_defect_submits_one_repair_task_and_settles_dlq_once() {
        let defect_id = Uuid::from_u128(1001);
        let submitted_task_id = Uuid::from_u128(2001);
        let store = MemoryDlqStore::new("mission-control", 1_800_000_000_000);
        store.insert(sample_defect(defect_id));

        let consumer =
            DefectConsumer::new("agy", Some("homelab".into()), 300, &store, RetainedNotice)
                .unwrap();
        let claimed = consumer.claim_next().unwrap().expect("claimed defect");
        assert_eq!(claimed.defect_id, defect_id);

        let submitter = SpySubmitter::ok(submitted_task_id);
        let outcome = handoff(&consumer, &submitter, "agy-primary", "plan", None, claimed)
            .expect("handoff should submit and settle");

        assert_eq!(outcome.task_id, submitted_task_id);
        assert_eq!(outcome.receipt.defect_id, defect_id);
        assert_eq!(outcome.receipt.status, DefectStatus::VerifyingHighOrder);
        assert_eq!(outcome.receipt.assigned_agent.as_deref(), Some("agy"));

        // Exactly one submitted repair task, matching the canonical ide.work.submit wire contract.
        let recorded = submitter.requests.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].body["kind"], "work_submit");
        assert_eq!(recorded[0].body["task_kind"], "defect");
        assert_eq!(recorded[0].body["auto_repair"], true);
        assert_eq!(recorded[0].body["agent_profile"], "agy-primary");
        assert_eq!(recorded[0].body["base_revision"], "a".repeat(40));
        assert!(work_api::decode(
            WorkDestination::Submit,
            &recorded[0].request_id,
            &recorded[0].body,
        )
        .is_ok());

        // Exactly one defect.dlq.settle@1 settlement committed; lease cleared and not reclaimable.
        let row = store.get(defect_id).unwrap();
        assert_eq!(row.status, DefectStatus::VerifyingHighOrder);
        assert_eq!(row.lease_token, None);
        assert_eq!(row.lease_expires_at_unix_ms, None);
        assert_eq!(store.repair_commits().len(), 1);
        assert_eq!(consumer.claim_next().unwrap(), None);
    }

    #[test]
    fn submission_failure_leaves_defect_unsettled_until_lease_expires_for_retry() {
        let defect_id = Uuid::from_u128(1002);
        let store = MemoryDlqStore::new("mission-control", 1_800_000_000_000);
        store.insert(sample_defect(defect_id));

        let consumer =
            DefectConsumer::new("agy", Some("homelab".into()), 300, &store, RetainedNotice)
                .unwrap();
        let claimed = consumer.claim_next().unwrap().expect("claimed defect");
        let original_lease_token = claimed.lease_token;

        let failing_submitter = SpySubmitter::fail("runner unavailable");
        let err = handoff(
            &consumer,
            &failing_submitter,
            "agy-primary",
            "plan",
            None,
            claimed,
        )
        .unwrap_err();
        assert!(matches!(err, DefectHandoffError::SubmitFailed(_)));
        assert_eq!(failing_submitter.requests.lock().unwrap().len(), 1);

        // Defect remains Claimed with its original lease token (never settled, never released).
        let row = store.get(defect_id).unwrap();
        assert_eq!(row.status, DefectStatus::Claimed);
        assert_eq!(row.lease_token, Some(original_lease_token));
        assert!(store.repair_commits().is_empty());
        assert_eq!(consumer.claim_next().unwrap(), None);

        // Once the lease TTL lapses, the defect becomes reclaimable for retry.
        store.advance_ms(301_000);
        let reclaimed = consumer
            .claim_next()
            .unwrap()
            .expect("expired defect lease must become reclaimable");
        assert_eq!(reclaimed.defect_id, defect_id);
        assert_ne!(reclaimed.lease_token, original_lease_token);
    }

    struct RecordingWorkPorts {
        submitted: Arc<Mutex<Vec<SubmitRequest>>>,
        fail_submit: Arc<AtomicBool>,
        task_id: Uuid,
    }

    impl WorkReadPort for RecordingWorkPorts {
        fn get(&self, _project_alias: &str, _task_id: Uuid) -> Result<TaskView, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn list_tasks(
            &self,
            _project_alias: &str,
            _status_filter: Option<&str>,
            _limit: i64,
            _cursor_task_id: Option<Uuid>,
            _delivery_visible: bool,
            _task_kind_filter: Option<&str>,
        ) -> Result<TaskPage, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn events(
            &self,
            _project_alias: &str,
            _task_id: Uuid,
            _after_sequence: i64,
            _limit: i64,
        ) -> Result<EventPage, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn result(
            &self,
            _project_alias: &str,
            _task_id: Uuid,
            _attempt_id: Uuid,
            _cursor: Option<&str>,
            _limit_bytes: i64,
        ) -> Result<ResultChunk, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn cicd_stage_log(
            &self,
            _project_alias: &str,
            _task_id: Uuid,
            _correlation_id: Uuid,
            _action_id: Uuid,
            _stage_id: &str,
            _view: &str,
            _cursor_token: Option<&str>,
            _delivery_enabled: bool,
        ) -> Result<StageLogView, WorkError> {
            Err(WorkError::store("unused"))
        }
    }

    impl WorkAdmissionPort for RecordingWorkPorts {
        fn submit(&self, request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
            if self.fail_submit.load(Ordering::SeqCst) {
                return Err(WorkError::rejected(503, "queue_full"));
            }
            self.submitted.lock().unwrap().push(request.clone());
            Ok(ControlOutcome {
                receipt_id: Uuid::from_u128(3001),
                task: TaskSummary {
                    task_id: self.task_id,
                    correlation_id: Uuid::from_u128(3002),
                    project_alias: request.project_alias.clone(),
                    base_revision: request.base_revision.clone(),
                    mode: request.mode.clone(),
                    agent_profile: request.agent_profile.clone(),
                    recipe_digest: request.recipe_digest.clone(),
                    status: "queued".into(),
                    revision: 1,
                    created_at: "2026-12-13T00:00:00Z".into(),
                    title: Some("Defect repair".into()),
                    task_kind: request.task_kind.clone(),
                    defect: request.defect.clone(),
                    filed_defects: Vec::new(),
                    workflow_required: None,
                    workflow_phase: None,
                    updated_at: None,
                    workflow_enabled: None,
                    delivery: None,
                    retry_event: None,
                },
                replayed: false,
                recorded_receipt: None,
            })
        }
        fn cancel(&self, _request: &CancelRequest) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn accept(&self, _request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn resume(&self, _request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn policy_identity(
            &self,
            _project_alias: &str,
            _kind: &str,
            _snapshot: &Value,
        ) -> Result<PolicyIdentity, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn policy_drifted(&self, _workflow_id: Uuid, _snapshot: &Value) -> Result<bool, WorkError> {
            Err(WorkError::store("unused"))
        }
    }

    impl WorkDecisionPort for RecordingWorkPorts {
        fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn review_decide(
            &self,
            _request: &ReviewDecideRequest,
        ) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn handoff_author(
            &self,
            _request: &HandoffRequest,
            _authority: &HandoffAuthority,
        ) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn repair(&self, _request: &RepairRequest) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn publication_retry(
            &self,
            _request: &PublicationRetryRequest,
        ) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn approve_external_plan_override(
            &self,
            _request: &ExternalOverrideRequest,
        ) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
        fn recover_external_review_infrastructure(
            &self,
            _request: &ExternalRecoveryRequest,
        ) -> Result<ControlOutcome, WorkError> {
            Err(WorkError::store("unused"))
        }
    }

    struct StubCatalog;
    impl WorkCatalogPort for StubCatalog {
        fn catalog(&self, _config: &WorkApiConfig) -> Result<Value, WorkError> {
            Ok(json!({"projects": [], "profiles": []}))
        }
    }

    #[test]
    fn http_work_submit_client_submits_through_runner_work_service_and_settles_defect() {
        let submitted = Arc::new(Mutex::new(Vec::new()));
        let fail_submit = Arc::new(AtomicBool::new(false));
        let expected_task_id = Uuid::from_u128(7777);
        let ports = Arc::new(RecordingWorkPorts {
            submitted: Arc::clone(&submitted),
            fail_submit: Arc::clone(&fail_submit),
            task_id: expected_task_id,
        });
        let work_cfg = parse_work_config(&json!({
            "owner": "mission-control",
            "allowed_projects": ["homelab"],
            "allowed_modes": ["plan", "review", "implement"],
            "profiles": {
                "agy-primary": {
                    "backend": "antigravity",
                    "model": "gemini-3-pro",
                    "resource_profile": "agy-default",
                    "execution_enabled": true,
                }
            }
        }))
        .unwrap();
        let catalog = WorkCatalog::new(Vec::new());
        let work_service = Arc::new(
            WorkApiService::new(
                work_cfg,
                ports.clone(),
                ports.clone(),
                ports,
                Arc::new(StubCatalog),
                catalog,
                None,
                None,
                Arc::new(NoPolicyIdentity),
            )
            .unwrap(),
        );

        let mut workspace = PgConfig::new("mission-control");
        workspace.host = "/nonexistent/coding-defects-http-test".into();
        let services = Arc::new(Services {
            release_publisher: None,
            service_stager: None,
            artifact_fetch: None,
            github_observer: None,
            defect_dlq: None,
            rc_smoke: None,
            workspace,
            work: Some(work_service),
            usage: None,
            drive_packets: None,
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let srv_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            serve_with_scoped_credentials(
                listener,
                services,
                Arc::new(OPERATOR_TOKEN.into()),
                Some(Arc::new(SUBMIT_TOKEN.into())),
                None,
                None,
                Arc::new(AtomicBool::new(true)),
                srv_stop,
            );
        });

        let tmp = std::env::temp_dir().join(format!("coding-defects-http-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let token_file = tmp.join("runner.token");
        std::fs::write(&token_file, format!("{OPERATOR_TOKEN}\n")).unwrap();
        let denied_token_file = tmp.join("task-submit.token");
        std::fs::write(&denied_token_file, format!("{SUBMIT_TOKEN}\n")).unwrap();

        let dispatch_url =
            normalize_dispatch_url(&format!("http://127.0.0.1:{}", addr.port())).unwrap();
        let client = HttpWorkSubmitClient::new(dispatch_url.clone(), token_file);
        let denied_client = HttpWorkSubmitClient::new(dispatch_url, denied_token_file);

        // 1. Success path: WorkService accepts `ide.work.submit` (202) and DLQ settles once.
        let defect_ok = Uuid::from_u128(8001);
        let defect_fail = Uuid::from_u128(8002);
        let defect_denied = Uuid::from_u128(8003);
        let store = MemoryDlqStore::new("mission-control", 1_800_000_000_000);
        store.insert(sample_defect(defect_ok));
        store.insert(sample_defect(defect_fail));
        store.insert(sample_defect(defect_denied));

        let consumer =
            DefectConsumer::new("agy", Some("homelab".into()), 300, &store, RetainedNotice)
                .unwrap();
        let claimed_ok = consumer.claim_next().unwrap().unwrap();
        let outcome = handoff(&consumer, &client, "agy-primary", "plan", None, claimed_ok).unwrap();
        assert_eq!(outcome.task_id, expected_task_id);
        assert_eq!(outcome.receipt.status, DefectStatus::VerifyingHighOrder);
        assert_eq!(submitted.lock().unwrap().len(), 1);
        assert_eq!(submitted.lock().unwrap()[0].task_kind, "defect");
        assert!(submitted.lock().unwrap()[0].defect.is_some());
        assert_eq!(
            store.get(defect_ok).unwrap().status,
            DefectStatus::VerifyingHighOrder
        );

        // 2. Failure path: WorkService returns 503 queue_full -> defect remains Claimed/unsettled.
        fail_submit.store(true, Ordering::SeqCst);
        let claimed_fail = consumer.claim_next().unwrap().unwrap();
        let fail_lease = claimed_fail.lease_token;
        let err = handoff(
            &consumer,
            &client,
            "agy-primary",
            "plan",
            None,
            claimed_fail,
        )
        .unwrap_err();
        assert!(matches!(err, DefectHandoffError::SubmitFailed(_)));
        let unsettled = store.get(defect_fail).unwrap();
        assert_eq!(unsettled.status, DefectStatus::Claimed);
        assert_eq!(unsettled.lease_token, Some(fail_lease));

        // 3. Denied credential path (403): defect remains Claimed/unsettled.
        fail_submit.store(false, Ordering::SeqCst);
        let claimed_denied = consumer.claim_next().unwrap().unwrap();
        let denied_lease = claimed_denied.lease_token;
        let denied_err = handoff(
            &consumer,
            &denied_client,
            "agy-primary",
            "plan",
            None,
            claimed_denied,
        )
        .unwrap_err();
        assert!(
            matches!(denied_err, DefectHandoffError::SubmitFailed(ref msg) if msg.contains("403"))
        );
        let still_claimed = store.get(defect_denied).unwrap();
        assert_eq!(still_claimed.status, DefectStatus::Claimed);
        assert_eq!(still_claimed.lease_token, Some(denied_lease));

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn prepare_does_not_create_defect_repairs_dir_and_validates_submit_config() {
        let tmp = std::env::temp_dir().join(format!("coding-defects-prep-{}", Uuid::new_v4()));
        let state_root = tmp.join("state");
        let workspace_root = tmp.join("ws");
        let project_root = tmp.join("repo");
        let home_dir = tmp.join("home");
        let bin_path = tmp.join("fake-agy");
        for dir in [&state_root, &workspace_root, &project_root, &home_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(&bin_path, "#!/bin/sh\nexit 0\n").unwrap();

        let cfg = parse_config(&json!({
            "worker_id": "worker-1",
            "owner": "mission-control",
            "database": {
                "host": "/var/run/postgresql",
                "port": 5432,
                "name": "forge_agent",
                "user": "forge_coding_worker",
                "reconciler_user": "forge_coding_reconciler"
            },
            "account": {
                "user": "lrocha",
                "uid": 1000,
                "gid": 1000,
                "home": home_dir.to_string_lossy()
            },
            "workspace_root": workspace_root.to_string_lossy(),
            "state_root": state_root.to_string_lossy(),
            "projects": { "homelab": project_root.to_string_lossy() },
            "profiles": {
                "agy-primary": {
                    "backend": "antigravity",
                    "model": "gemini-3-pro",
                    "modes": ["plan", "implement"],
                    "branch": "feature/agy"
                }
            },
            "binaries": { "antigravity": bin_path.to_string_lossy() },
            "allow_implement": true
        }))
        .unwrap();

        // Without submit config, defect loop is disabled and no defect-repairs directory is created.
        assert!(DefectLoop::prepare(&cfg, None).unwrap().is_none());
        assert!(!state_root.join("defect-repairs").exists());

        // With valid submit config, DefectLoop prepares cleanly and STILL creates no defect-repairs dir.
        let token_file = tmp.join("task-submit.token");
        std::fs::write(&token_file, SUBMIT_TOKEN).unwrap();
        let prepared = DefectLoop::prepare(
            &cfg,
            Some(DefectSubmitConfig {
                dispatch_url: "http://127.0.0.1:18083".into(),
                token_file,
                workflow_policy_digest: None,
            }),
        )
        .unwrap()
        .expect("prepared defect loop");
        assert_eq!(
            prepared.submit_config.dispatch_url,
            "http://127.0.0.1:18083/forge/v1/dispatch"
        );
        assert!(!state_root.join("defect-repairs").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
