//! The CodingWorker loop (work_worker): advertise cadence,
//! claim -> execute -> publish, reconcile_pending, and the
//! reviewer verdict self-check. Owned collaborators are supplied
//! by the factory; no global lookups.

use crate::worker::config::WorkerConfig;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::{GitRunner, RunnerPort, SupervisorPort, WorkspacePort};
use crate::worker::ports_store::{
    ExecutionContextPort, ReconcilerPort, WorkDeliveryPort, WorkerStorePort,
};
use crate::worker::ports_worker::{
    CooldownPort, ExternalContextPort, PeerContextPort, PeerReviewValidatorPort, ReviewContextPort,
    UsageCollectorPort, UsageNormalizerPort,
};
use crate::worker::runner::StopFlag;
use crate::worker::types::{AdvertisedProject, RecoveryLease, RenewStatus, StopProof};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const SCAN_SECONDS: f64 = 5.0;
pub const ADVERTISE_SECONDS: f64 = 30.0;
pub const VERDICT_SELF_CHECK_RETRIES: usize = 2;
pub const FEEDBACK_INTEGRITY_SUMMARY: &str =
    "Review feedback integrity could not be verified; explicit review is required.";
pub const RECOVERY_SUMMARY: &str = "Trusted build feedback is temporarily unavailable.";
pub const CANCELLED_STOP_SUMMARY: &str =
    "The task or its workflow was cancelled; the agent scope was stopped.";
pub const DEADLINE_STOP_SUMMARY: &str =
    "The attempt reached its deadline without recent progress; the agent scope was stopped.";
pub(super) const RENEW_STATUSES: [&str; 5] = [
    "renewed",
    "lease_expired",
    "deadline_exceeded",
    "task_cancelled",
    "task_gone",
];

pub type ClockFn = Arc<dyn Fn() -> f64 + Send + Sync>;

pub fn monotonic_clock() -> ClockFn {
    Arc::new(|| {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs_f64()
    })
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub(super) fn failed(summary: &str) -> WorkerError {
    WorkerError::execution("failed", summary)
}

pub(super) fn needs_reconcile(summary: &str) -> WorkerError {
    WorkerError::execution("needs_reconcile", summary)
}

pub(super) fn protocol(message: &str) -> WorkerError {
    WorkerError::Protocol(message.to_string())
}

/// The store errors the Python `_retryable` retries: connection
/// and operational failures surface through the adapter's store
/// family; deterministic protocol/execution errors do not.
pub(super) fn retryable(error: &WorkerError) -> bool {
    matches!(error, WorkerError::Store { .. })
}

pub(super) fn canonical_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .map(|parsed| parsed.to_string() == value)
        .unwrap_or(false)
}

pub(super) fn hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn opt_uuid_ok(value: &Option<String>) -> bool {
    value.as_deref().map(canonical_uuid).unwrap_or(true)
}

/// The claim validation the Python `_lease` applies to every
/// claimed lease before the worker trusts it.
pub fn validate_lease(lease: &Lease) -> Result<(), WorkerError> {
    for value in [&lease.task_id, &lease.attempt_id, &lease.attempt_token] {
        if !canonical_uuid(value) {
            return Err(protocol("Invalid coding lease identity"));
        }
    }
    for value in [
        &lease.plan_decision_id,
        &lease.scope_plan_decision_id,
        &lease.resume_attempt_id,
        &lease.feedback_id,
        &lease.repair_source_review_id,
        &lease.parent_task_id,
        &lease.workflow_id,
        &lease.workflow_review_id,
        &lease.workflow_feedback_review_id,
    ] {
        if !opt_uuid_ok(value) {
            return Err(protocol("Invalid coding continuation identity"));
        }
    }
    if lease.feedback_id.is_some() {
        match &lease.feedback_sha256 {
            Some(digest) if hex64(digest) => {}
            _ => return Err(protocol("Invalid coding feedback digest")),
        }
    } else if lease.feedback_sha256.is_some() {
        return Err(protocol("Unbound coding feedback digest"));
    }
    if lease.workflow_review_id.is_some() {
        let valid = lease.workflow_id.is_some()
            && lease.mode == "review"
            && lease
                .review_target_sha256
                .as_deref()
                .map(hex64)
                .unwrap_or(false);
        if !valid {
            return Err(protocol("Incomplete peer review authority"));
        }
    } else if lease.review_target_sha256.is_some() {
        return Err(protocol("Unbound peer review context"));
    }
    if lease.workflow_feedback_review_id.is_some() {
        let valid = lease.workflow_id.is_some()
            && lease.workflow_review_id.is_none()
            && matches!(lease.mode.as_str(), "plan" | "implement")
            && lease
                .workflow_feedback_sha256
                .as_deref()
                .map(hex64)
                .unwrap_or(false);
        if !valid {
            return Err(protocol("Incomplete workflow feedback authority"));
        }
    } else if lease.workflow_feedback_sha256.is_some() {
        return Err(protocol("Unbound workflow feedback context"));
    }
    let linked = lease.repair_source_review_id.is_some() || lease.repair_candidate_commit.is_some();
    if linked {
        let valid = lease.parent_task_id.is_some()
            && lease.repair_source_review_id.is_some()
            && lease.feedback_id.is_some()
            && lease.repair_candidate_commit.as_deref() == Some(lease.base_revision.as_str());
        if !valid {
            return Err(protocol("Incomplete linked repair authority"));
        }
    } else if let Some(parent) = &lease.parent_task_id {
        // Lineage alone is not code-repair authority. These children execute
        // through the independently bound workflow/approved-Plan readers.
        let valid = lease.workflow_id.is_some()
            && lease.workflow_review_id.is_none()
            && matches!(lease.mode.as_str(), "plan" | "implement")
            && (lease.feedback_id.is_none() || lease.mode == "implement")
            && parent != &lease.task_id
            && (lease.mode != "implement"
                || lease.plan_decision_id.is_some()
                || lease.scope_plan_decision_id.is_some());
        if !valid {
            return Err(protocol("Incomplete workflow continuation authority"));
        }
    }
    let expected_unit = crate::worker::supervisor::unit_name(&lease.attempt_id)
        .map_err(|_| protocol("Invalid coding lease scope"))?;
    if lease.unit_name != expected_unit {
        return Err(protocol("Invalid coding lease scope"));
    }
    Ok(())
}

/// Trusted recovery validation (the Python `_recovery`): no old
/// writer token, prompt, or execution authority.
pub fn validate_recovery(recovery: &RecoveryLease, owner: &str) -> Result<(), WorkerError> {
    if recovery.owner_id != owner {
        return Err(protocol("Invalid coding recovery scope"));
    }
    for value in [
        &recovery.task_id,
        &recovery.attempt_id,
        &recovery.incarnation,
    ] {
        if !canonical_uuid(value) {
            return Err(protocol("Invalid coding recovery identity"));
        }
    }
    let expected_unit = crate::worker::supervisor::unit_name(&recovery.attempt_id)
        .map_err(|_| protocol("Invalid coding recovery unit"))?;
    if recovery.unit_name != expected_unit {
        return Err(protocol("Invalid coding recovery unit"));
    }
    Ok(())
}

pub(super) fn recovery_from_lease(owner: &str, lease: &Lease) -> RecoveryLease {
    RecoveryLease {
        owner_id: owner.to_string(),
        task_id: lease.task_id.clone(),
        project_alias: lease.project_alias.clone(),
        base_revision: lease.base_revision.clone(),
        attempt_id: lease.attempt_id.clone(),
        worker_id: lease.worker_id.clone(),
        incarnation: lease.incarnation.clone(),
        unit_name: lease.unit_name.clone(),
    }
}

/// A cancellation stop is scope_stopped only when the scope stop
/// is proven.
pub(super) fn stop_cause(cause: &str, proof: &StopProof) -> String {
    if cause == "scope_stopped" && !proof.scope_stopped {
        "interrupted".to_string()
    } else {
        cause.to_string()
    }
}

/// The per-attempt shared state between the renew thread, the
/// runner callbacks, and the process body (the Python closure
/// events of work_worker.process).
pub struct AttemptControl {
    pub stop: StopFlag,
    done: StopFlag,
    lost: AtomicBool,
    cancelled: AtomicBool,
    progressed: AtomicBool,
    produced: AtomicBool,
    deadline_at: Mutex<Option<f64>>,
    stop_cause: Mutex<(String, Option<String>)>,
}

impl AttemptControl {
    pub fn new() -> AttemptControl {
        AttemptControl {
            stop: StopFlag::new(),
            done: StopFlag::new(),
            lost: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            progressed: AtomicBool::new(false),
            produced: AtomicBool::new(false),
            deadline_at: Mutex::new(None),
            stop_cause: Mutex::new(("lease_lost".to_string(), None)),
        }
    }

    fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    fn mark_lost(&self) {
        self.lost.store(true, Ordering::SeqCst);
        self.stop.set();
    }
}

impl Default for AttemptControl {
    fn default() -> Self {
        Self::new()
    }
}

/// One typed renewal (the Python `renewed` closure): the
/// deadline-extending renewal first, the typed status second,
/// the boolean renewal as the fallback. Returns whether the
/// lease is still current.
pub(super) fn renewed(
    store: &mut dyn WorkerStorePort,
    lease: &Lease,
    control: &AttemptControl,
) -> Result<bool, WorkerError> {
    let signal = if control.progressed.load(Ordering::SeqCst) {
        Some("progress_report")
    } else if control.produced.load(Ordering::SeqCst) {
        Some("output")
    } else {
        None
    };
    let mut status: Option<String> = None;
    if let Some(result) = store.renew_deadline(lease, signal)? {
        status = Some(result.status.as_str().to_string());
        if result.status == RenewStatus::Renewed {
            if let Some(at) = &result.deadline_at {
                *lock(&control.deadline_at) = parse_iso_epoch(at);
            }
        }
    }
    if status.is_none() {
        status = Some(store.renew_status(lease, signal)?.as_str().to_string());
    }
    let status = match status.as_deref() {
        Some(value) if RENEW_STATUSES.contains(&value) => value.to_string(),
        _ => {
            if store.renew(lease)? {
                "renewed".to_string()
            } else {
                "lease_expired".to_string()
            }
        }
    };
    if status == "renewed" {
        control.progressed.store(false, Ordering::SeqCst);
        control.produced.store(false, Ordering::SeqCst);
        return Ok(true);
    }
    if status == "task_cancelled" {
        control.cancelled.store(true, Ordering::SeqCst);
        *lock(&control.stop_cause) = (
            "scope_stopped".to_string(),
            Some(CANCELLED_STOP_SUMMARY.to_string()),
        );
    } else if status == "deadline_exceeded" {
        *lock(&control.stop_cause) = (
            "deadline_exceeded".to_string(),
            Some(DEADLINE_STOP_SUMMARY.to_string()),
        );
    }
    control.mark_lost();
    Ok(false)
}

/// Parse an ISO-8601 timestamp (the deadline the store returns)
/// into epoch seconds; None when the shape is not understood.
pub(super) fn parse_iso_epoch(value: &str) -> Option<f64> {
    let value = value.trim();
    let (date, rest) = value.split_once(['T', ' '])?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    let (time, offset_seconds) = if let Some(stripped) = rest.strip_suffix('Z') {
        (stripped, 0i64)
    } else if let Some(index) = rest.rfind(['+', '-']) {
        if index == 0 {
            (rest, 0)
        } else {
            let offset = &rest[index..];
            let sign = if offset.starts_with('+') { 1i64 } else { -1i64 };
            let digits: String = offset[1..].chars().filter(|c| *c != ':').collect();
            if digits.len() != 4 {
                return None;
            }
            let hours: i64 = digits[..2].parse().ok()?;
            let minutes: i64 = digits[2..].parse().ok()?;
            (&rest[..index], sign * (hours * 3600 + minutes * 60))
        }
    } else {
        (rest, 0)
    };
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second_text = time_parts.next()?;
    let (second, fraction) = match second_text.split_once('.') {
        Some((whole, frac)) => {
            let whole: i64 = whole.parse().ok()?;
            let fraction: f64 = format!("0.{frac}").parse().ok()?;
            (whole, fraction)
        }
        None => (second_text.parse().ok()?, 0.0),
    };
    let days = days_from_civil(year, month, day);
    let epoch = days * 86400 + hour * 3600 + minute * 60 + second - offset_seconds;
    Some(epoch as f64 + fraction)
}

pub(super) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub(super) fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// The advertise cadence state shared by the worker and its
/// renew threads.
pub(super) struct AdvertiseShared {
    worker_id: String,
    incarnation: String,
    policy_digest: String,
    projects: Vec<AdvertisedProject>,
    cooldowns: Arc<Mutex<Box<dyn CooldownPort>>>,
    last: Arc<Mutex<f64>>,
    clock: ClockFn,
}

pub(super) fn advertise_with(
    store: &mut dyn WorkerStorePort,
    shared: &AdvertiseShared,
) -> Result<(), WorkerError> {
    let now = (shared.clock)();
    if now - *lock(&shared.last) >= ADVERTISE_SECONDS {
        let profiles = lock(&shared.cooldowns).selection().1;
        store.advertise(
            &shared.worker_id,
            &shared.incarnation,
            &shared.projects,
            &profiles,
            &shared.policy_digest,
        )?;
        *lock(&shared.last) = now;
    }
    Ok(())
}

/// The renew thread's loop (the Python `renew` closure): lease
/// renewal covers workspace setup, process, and cleanup. The
/// thread is detached; it exits when the attempt is done and
/// only ever touches its own store handle and the attempt's
/// shared control state.
pub(super) fn renew_loop(
    store: Arc<Mutex<Box<dyn WorkerStorePort>>>,
    lease: Lease,
    control: Arc<AttemptControl>,
    advertise: AdvertiseShared,
    worker_stop: StopFlag,
) {
    let renew_seconds = crate::worker::policy::policy_document(crate::worker::policy::POLICY_ID)
        ["renew_seconds"]
        .as_f64()
        .unwrap_or(10.0);
    while !control.done.is_set() {
        let mut failed = false;
        {
            let mut guard = lock(&store);
            match guard.cancellation_requested(&lease) {
                Ok(true) => {
                    control.cancelled.store(true, Ordering::SeqCst);
                    control.stop.set();
                }
                Ok(false) => {}
                Err(_) => failed = true,
            }
            if !failed && renewed(&mut **guard, &lease, &control).is_err() {
                failed = true;
            }
        }
        if failed {
            control.mark_lost();
        }
        {
            let mut guard = lock(&store);
            let _ = advertise_with(&mut **guard, &advertise);
        }
        if worker_stop.is_set() {
            control.stop.set();
        }
        control.done.wait_timeout(renew_seconds);
    }
}

/// The body's two failure channels, mirroring the Python
/// handlers: Execution errors publish an outcome; everything
/// else records the stop and propagates.
pub(super) enum FlowError {
    Execution(WorkerError),
    Other(WorkerError),
}

pub(super) fn runner_flow(error: WorkerError) -> FlowError {
    match error {
        WorkerError::Execution { .. } | WorkerError::Transport { .. } => {
            FlowError::Execution(error)
        }
        other => FlowError::Other(other),
    }
}

pub(super) enum BodyOutcome {
    /// The lease was lost and the stop recorded; process returns.
    Returned,
    Completed,
}

/// The factory-wired native coding worker; PostgreSQL remains
/// the queue authority.
pub struct CodingWorker {
    config: WorkerConfig,
    delivery: Option<Box<dyn WorkDeliveryPort>>,
    delivery_schedule: delivery_schedule::DeliverySchedule,
    store: Box<dyn WorkerStorePort>,
    renew_store: Arc<Mutex<Box<dyn WorkerStorePort>>>,
    progress_store: Arc<Mutex<Box<dyn WorkerStorePort>>>,
    contexts: Box<dyn ExecutionContextPort>,
    reconciler: Box<dyn ReconcilerPort>,
    runner: Box<dyn RunnerPort>,
    workspaces: Box<dyn WorkspacePort>,
    supervisor: Box<dyn SupervisorPort>,
    git: Box<dyn GitRunner>,
    collector: Option<Box<dyn UsageCollectorPort>>,
    cooldowns: Arc<Mutex<Box<dyn CooldownPort>>>,
    usage_normalizer: Option<Arc<dyn UsageNormalizerPort>>,
    review_contexts: Option<Box<dyn ReviewContextPort>>,
    peer_contexts: Option<Box<dyn PeerContextPort>>,
    external_contexts: Option<Box<dyn ExternalContextPort>>,
    verdict_validator: Option<Arc<dyn PeerReviewValidatorPort>>,
    clock: ClockFn,
    stop: StopFlag,
    incarnation: String,
    last_advertisement: Arc<Mutex<f64>>,
}

/// The store handles one factory call produces: the worker's own
/// handle plus one per concurrent consumer (renew thread,
/// progress callback). The Python facade is one object whose
/// methods open a connection per call, so separate handles over
/// the same connect factory are the equivalent shape.
pub struct StoreHandles {
    pub worker: Box<dyn WorkerStorePort>,
    pub renew: Box<dyn WorkerStorePort>,
    pub progress: Box<dyn WorkerStorePort>,
    pub contexts: Box<dyn ExecutionContextPort>,
    pub reconciler: Box<dyn ReconcilerPort>,
}

mod attempt;
mod delivery_schedule;
mod engine;
mod factory;

pub use factory::{
    CodingWorkerFactory, CollectorFactory, CooldownFactory, ExternalContextFactory,
    PeerContextFactory, ReviewContextFactory, RunnerFactory, SessionFactory, StoreFactory,
    SupervisorFactory, WorkDeliveryFactory, WorkspaceFactory,
};

#[cfg(test)]
mod tests;
