use crate::config::{verify_recipe, WorkerConfig};
use crate::contexts::sha256_hex;
use crate::error::WorkerError;
use crate::lease::Lease;
use crate::ports_runtime::{GitRunner, RunnerPort, SupervisorPort, WorkspacePort};
use crate::ports_worker::{
    CooldownPort, ExternalContextPort, PeerContextPort, PeerReviewValidatorPort,
    ReviewContextFailure, ReviewContextPort, UsageCollectorPort, UsageNormalizerPort,
};
use crate::runner::{InvocationContexts, RunCallbacks, StopFlag};
use crate::types::{AdvertisedProject, CliOutcome, PublishReceipt, ResultManifest, StopProof};
use crate::workspace::WorkspaceLease;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::*;

#[allow(clippy::too_many_arguments)]
impl CodingWorker {
    pub fn new(
        config: WorkerConfig,
        handles: StoreHandles,
        runner: Box<dyn RunnerPort>,
        workspaces: Box<dyn WorkspacePort>,
        supervisor: Box<dyn SupervisorPort>,
        git: Box<dyn GitRunner>,
        collector: Option<Box<dyn UsageCollectorPort>>,
        cooldowns: Box<dyn CooldownPort>,
        usage_normalizer: Option<Arc<dyn UsageNormalizerPort>>,
        review_contexts: Option<Box<dyn ReviewContextPort>>,
        peer_contexts: Option<Box<dyn PeerContextPort>>,
        external_contexts: Option<Box<dyn ExternalContextPort>>,
        verdict_validator: Option<Arc<dyn PeerReviewValidatorPort>>,
        clock: ClockFn,
        stop: StopFlag,
    ) -> CodingWorker {
        CodingWorker {
            config,
            delivery: None,
            store: handles.worker,
            renew_store: Arc::new(Mutex::new(handles.renew)),
            progress_store: Arc::new(Mutex::new(handles.progress)),
            contexts: handles.contexts,
            reconciler: handles.reconciler,
            runner,
            workspaces,
            supervisor,
            git,
            collector,
            cooldowns: Arc::new(Mutex::new(cooldowns)),
            usage_normalizer,
            review_contexts,
            peer_contexts,
            external_contexts,
            verdict_validator,
            clock,
            stop,
            incarnation: uuid::Uuid::new_v4().to_string(),
            last_advertisement: Arc::new(Mutex::new(f64::NEG_INFINITY)),
        }
    }

    pub fn stop_flag(&self) -> StopFlag {
        self.stop.clone()
    }

    pub fn incarnation(&self) -> &str {
        &self.incarnation
    }

    pub(super) fn advertised_projects(&mut self) -> Vec<AdvertisedProject> {
        self.workspaces
            .projects()
            .into_iter()
            .map(|(alias, base_revision)| AdvertisedProject {
                alias,
                base_revision,
            })
            .collect()
    }

    pub fn advertise(&mut self) -> Result<(), WorkerError> {
        let shared = AdvertiseShared {
            worker_id: self.config.worker_id.clone(),
            incarnation: self.incarnation.clone(),
            policy_digest: self.config.policy_digest(),
            projects: self.advertised_projects(),
            cooldowns: self.cooldowns.clone(),
            last: self.last_advertisement.clone(),
            clock: self.clock.clone(),
        };
        advertise_with(&mut *self.store, &shared)
    }

    pub fn reconcile_pending(&mut self) -> Result<(), WorkerError> {
        self.reconciler.expire_leases()?;
        for raw in self.reconciler.pending_reconciliations(64)? {
            if self.stop.is_set() {
                break;
            }
            validate_recovery(&raw, &self.config.owner)?;
            let lease = raw;
            // The DB facade returns only expired/stopped tasks owned
            // by its separately authorized reconciler role. Never
            // infer expiry locally.
            let proof = self.supervisor.stop(&lease.unit_name)?;
            if !proof.scope_stopped {
                continue;
            }
            let attempt = (|| -> Result<(), WorkerError> {
                let workspace = self.workspaces.inspect(&lease)?;
                let digest = workspace.digest(&mut *self.git)?;
                let result = self.reconciler.reconcile(&lease, &digest, &proof);
                let _ = self.workspaces.release(&workspace);
                result.map(|_| ())
            })();
            match attempt {
                Ok(()) => {}
                // Preserve uninspectable workspaces and reservations.
                Err(WorkerError::Execution { .. }) | Err(WorkerError::Transport { .. }) => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(super) fn normalize_usage(&self, lease: &Lease, outcome: &CliOutcome) -> Option<Value> {
        let usage = outcome.usage.as_ref()?;
        let backend = lease.recipe["backend"].as_str().unwrap_or("");
        match &self.usage_normalizer {
            // Missing telemetry never changes a coherent result.
            Some(normalizer) => normalizer.normalize(backend, usage, outcome.fresh_session),
            None => None,
        }
    }

    pub(super) fn make_callbacks(
        &self,
        control: &Arc<AttemptControl>,
        lease: &Lease,
    ) -> RunCallbacks {
        let mut callbacks = RunCallbacks::default();
        if lease.recipe["backend"].as_str() == Some("antigravity") {
            let store = self.progress_store.clone();
            let control = control.clone();
            let lease = lease.clone();
            callbacks.report_progress = Some(Box::new(
                move |sequence: u32, kind: &str, summary: &str| -> Result<(), ()> {
                    if control.lost() || control.stop.is_set() {
                        return Err(());
                    }
                    let mut guard = lock(&store);
                    let attempt = guard.report_progress(&lease, sequence as i32, kind, summary);
                    match attempt {
                        Ok(()) => {
                            control.progressed.store(true, Ordering::SeqCst);
                            Ok(())
                        }
                        Err(error) => {
                            if !retryable(&error) || control.lost() || control.stop.is_set() {
                                return Err(());
                            }
                            // Retry only the identical idempotent
                            // report, never agent work.
                            match guard.report_progress(&lease, sequence as i32, kind, summary) {
                                Ok(()) => {
                                    control.progressed.store(true, Ordering::SeqCst);
                                    Ok(())
                                }
                                Err(_) => Err(()),
                            }
                        }
                    }
                },
            ));
        }
        {
            let control = control.clone();
            callbacks.report_activity = Some(Box::new(move || {
                control.produced.store(true, Ordering::SeqCst);
            }));
        }
        {
            let control = control.clone();
            callbacks.deadline_hint = Some(Box::new(move || {
                lock(&control.deadline_at).map(|at| at - now_epoch())
            }));
        }
        callbacks
    }

    /// Run a review-mode attempt, validating its verdict before
    /// publication: a failed self-check is checkpointed and the
    /// agent retries within the same attempt, bounded to two
    /// retries and told which check failed; the last outcome is
    /// published either way.
    pub(super) fn run_review(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
        control: &Arc<AttemptControl>,
        mut contexts: InvocationContexts,
    ) -> Result<CliOutcome, WorkerError> {
        let peer = contexts.peer.clone();
        let mut outcome = self.runner.run(
            lease,
            workspace,
            self.make_callbacks(control, lease),
            &control.stop,
            &contexts,
        )?;
        let Some(peer) = peer else {
            return Ok(outcome);
        };
        if self.verdict_validator.is_none() {
            return Ok(outcome);
        }
        if outcome.status != "awaiting_review" || outcome.text.is_empty() {
            return Ok(outcome);
        }
        let target_valid = self
            .verdict_validator
            .as_ref()
            .unwrap()
            .target_valid(&peer.content, &peer.sha256);
        if !target_valid {
            return Ok(outcome);
        }
        for attempt in 0..=VERDICT_SELF_CHECK_RETRIES {
            let verdict = self.verdict_validator.as_ref().unwrap().check(
                &peer.content,
                &peer.sha256,
                &outcome.text,
            );
            match verdict {
                Ok(()) => return Ok(outcome),
                Err(failure) => {
                    let check = failure
                        .check
                        .as_deref()
                        .unwrap_or("verdict.parse_error")
                        .to_string();
                    if attempt == VERDICT_SELF_CHECK_RETRIES || control.stop.is_set() {
                        return Ok(outcome);
                    }
                    let _ = self.store.checkpoint(
                        lease,
                        &format!(
                            "verdict_self_check_failed: check={check} (attempt {} of {})",
                            attempt + 1,
                            1 + VERDICT_SELF_CHECK_RETRIES
                        ),
                    );
                    contexts.verdict_retry_note = Some(format!(
                        "VERDICT CORRECTION: Your previous verdict failed its own validity check ({check}). Return a corrected verdict with the exact identity fields and context hash from the target."
                    ));
                    outcome = self.runner.run(
                        lease,
                        workspace,
                        self.make_callbacks(control, lease),
                        &control.stop,
                        &contexts,
                    )?;
                    if outcome.status != "awaiting_review" || outcome.text.is_empty() {
                        return Ok(outcome);
                    }
                }
            }
        }
        Ok(outcome)
    }

    pub(super) fn publish_attempt(
        &mut self,
        lease: &Lease,
        outcome: &mut CliOutcome,
        usage: Option<Value>,
    ) -> Result<Option<PublishReceipt>, WorkerError> {
        if outcome.status == "quota_blocked" {
            if let Some(diagnostic) = outcome.quota_diagnostic.clone() {
                outcome.summary = crate::quota::quota_summary(&diagnostic)?;
                lock(&self.cooldowns).record(lease, &diagnostic);
                *lock(&self.last_advertisement) = f64::NEG_INFINITY;
            }
        }
        let mut manifest: Option<ResultManifest> = None;
        if outcome.status == "awaiting_review" {
            let chunks = crate::runner::utf8_chunks(&outcome.text, crate::runner::CHUNK_BYTES)
                .map_err(WorkerError::Protocol)?;
            if chunks.len() > 1024 {
                outcome.status = "failed".to_string();
                outcome.text = String::new();
                outcome.summary =
                    "Agent response exceeded its declared chunk resource bound.".to_string();
            } else {
                let encoded = outcome.text.as_bytes();
                let built = ResultManifest {
                    sha256: sha256_hex(encoded),
                    byte_count: encoded.len() as i64,
                    chunk_count: chunks.len() as i64,
                };
                self.spool_result(lease, encoded, &built)?;
                manifest = Some(built);
                for (index, content) in chunks.iter().enumerate() {
                    match self.store.append_result(lease, index as i32, content) {
                        Ok(()) => {}
                        Err(error) => {
                            if !retryable(&error) {
                                return Err(error);
                            }
                            self.store.append_result(lease, index as i32, content)?;
                        }
                    }
                }
            }
        }
        match self.store.publish(
            lease,
            &outcome.status,
            manifest.as_ref(),
            usage.clone(),
            &outcome.summary,
            &outcome.stop_proof,
            None,
        ) {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                if !retryable(&error) {
                    return Err(error);
                }
                // Retry the identical receipt, never the CLI.
                self.store.publish(
                    lease,
                    &outcome.status,
                    manifest.as_ref(),
                    usage,
                    &outcome.summary,
                    &outcome.stop_proof,
                    None,
                )
            }
        }
    }

    /// Retain the complete stopped reply if database publication
    /// is uncertain. This parent-owned directory is outside the
    /// child's writable attempt alias. A spool never authorizes
    /// publication after an expired lease or a CLI rerun.
    pub(super) fn spool_result(
        &self,
        lease: &Lease,
        content: &[u8],
        manifest: &ResultManifest,
    ) -> Result<(), WorkerError> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let attempt = uuid::Uuid::parse_str(&lease.attempt_id)
            .map(|u| u.to_string())
            .map_err(|_| protocol("Noncanonical coding identity"))?;
        let directory: PathBuf = self.config.state_root.join("results").join(attempt);
        if let Some(parent) = directory.parent() {
            std::fs::create_dir_all(parent).map_err(|e| WorkerError::Protocol(e.to_string()))?;
        }
        {
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(WorkerError::Protocol(error.to_string())),
            }
        }
        let is_link = |path: &PathBuf| {
            std::fs::symlink_metadata(path)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false)
        };
        if is_link(&directory) || is_link(&directory.parent().unwrap().to_path_buf()) {
            return Err(WorkerError::Protocol(
                "Coding result spool cannot be a symlink".to_string(),
            ));
        }
        let manifest_json = format!(
            "{{\"byte_count\": {}, \"chunk_count\": {}, \"sha256\": \"{}\"}}",
            manifest.byte_count, manifest.chunk_count, manifest.sha256
        );
        for (name, data) in [
            ("reply.txt", content),
            ("manifest.json", manifest_json.as_bytes()),
        ] {
            let path = directory.join(name);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(mut file) => {
                    file.write_all(data)
                        .and_then(|_| file.sync_all())
                        .map_err(|e| WorkerError::Protocol(e.to_string()))?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let existing =
                        std::fs::read(&path).map_err(|e| WorkerError::Protocol(e.to_string()))?;
                    if is_link(&path) || existing != data {
                        return Err(WorkerError::Protocol(
                            "Coding result spool conflicts with the retained outcome".to_string(),
                        ));
                    }
                }
                Err(error) => return Err(WorkerError::Protocol(error.to_string())),
            }
        }
        let dir_file =
            std::fs::File::open(&directory).map_err(|e| WorkerError::Protocol(e.to_string()))?;
        dir_file
            .sync_all()
            .map_err(|e| WorkerError::Protocol(e.to_string()))?;
        Ok(())
    }

    pub fn process(&mut self, raw: Lease) -> Result<(), WorkerError> {
        validate_lease(&raw)?;
        let lease = raw;
        if lease.worker_id != self.config.worker_id || lease.incarnation != self.incarnation {
            return Err(protocol(
                "Coding claim belongs to another worker incarnation",
            ));
        }
        let control = Arc::new(AttemptControl::new());
        // Renewal covers workspace setup, process and cleanup.
        {
            let advertise = AdvertiseShared {
                worker_id: self.config.worker_id.clone(),
                incarnation: self.incarnation.clone(),
                policy_digest: self.config.policy_digest(),
                projects: self.advertised_projects(),
                cooldowns: self.cooldowns.clone(),
                last: self.last_advertisement.clone(),
                clock: self.clock.clone(),
            };
            let thread_control = control.clone();
            let thread_store = self.renew_store.clone();
            let thread_lease = lease.clone();
            let worker_stop = self.stop.clone();
            std::thread::spawn(move || {
                renew_loop(
                    thread_store,
                    thread_lease,
                    thread_control,
                    advertise,
                    worker_stop,
                );
            });
        }
        let mut proof: Option<StopProof> = None;
        let mut workspace: Option<WorkspaceLease> = None;
        let body = self.process_body(&lease, &control, &mut proof, &mut workspace);
        let release_error = match &workspace {
            Some(acquired) => self.workspaces.release(acquired).err(),
            None => None,
        };
        let body = match (body, release_error) {
            (Ok(outcome), None) => Ok(outcome),
            (Ok(_), Some(error)) => Err(FlowError::Other(error)),
            (Err(flow), _) => Err(flow),
        };
        let result = match body {
            Ok(_) => Ok(()),
            Err(FlowError::Execution(error)) => {
                let proof = match proof {
                    Some(proof) => proof,
                    None => self.supervisor.stop(&lease.unit_name)?,
                };
                let (outcome_status, error_summary) = crate::runner::error_outcome(&error);
                if control.lost() {
                    let (cause, summary) = lock(&control.stop_cause).clone();
                    self.store.record_stop(
                        &lease,
                        &proof,
                        summary.as_deref().unwrap_or(&error_summary),
                        &stop_cause(&cause, &proof),
                    )?;
                    Ok(())
                } else {
                    let status = if proof.scope_stopped {
                        outcome_status
                    } else {
                        "needs_reconcile".to_string()
                    };
                    let mut outcome = CliOutcome {
                        status,
                        text: String::new(),
                        conversation_id: None,
                        usage: None,
                        summary: error_summary,
                        stop_proof: proof,
                        fresh_session: false,
                        quota_diagnostic: None,
                    };
                    self.publish_attempt(&lease, &mut outcome, None)?;
                    Ok(())
                }
            }
            Err(FlowError::Other(error)) => {
                let proof = match proof {
                    Some(proof) => proof,
                    None => self.supervisor.stop(&lease.unit_name)?,
                };
                // The stop cause is the worker's own stop reason: a
                // stopped scope reports scope_stopped, any other
                // interruption reports interrupted.
                let cause = if proof.scope_stopped {
                    "scope_stopped"
                } else {
                    "interrupted"
                };
                let _ = self.store.record_stop(
                    &lease,
                    &proof,
                    "Worker lost publication certainty; review is required.",
                    cause,
                );
                Err(error)
            }
        };
        control.done.set();
        result
    }

    pub(super) fn process_body(
        &mut self,
        lease: &Lease,
        control: &Arc<AttemptControl>,
        proof: &mut Option<StopProof>,
        workspace_slot: &mut Option<WorkspaceLease>,
    ) -> Result<BodyOutcome, FlowError> {
        if !verify_recipe(&self.config, lease) {
            return Err(FlowError::Execution(failed(
                "Pinned execution policy or profile is unavailable.",
            )));
        }
        if control.lost() || !renewed(&mut *self.store, lease, control).map_err(FlowError::Other)? {
            control.lost.store(true, Ordering::SeqCst);
            return Err(FlowError::Execution(needs_reconcile(
                "The assignment lease is no longer current.",
            )));
        }
        if lease.workflow_review_id.is_some() {
            let prepared = match &mut self.peer_contexts {
                Some(peers) => peers.prepare_source(lease),
                None => Err(protocol("peer context provider unavailable")),
            };
            if prepared.is_err() {
                return Err(FlowError::Execution(needs_reconcile(
                    "The read-only reviewer source could not be verified.",
                )));
            }
        }
        let workspace = self.workspaces.acquire(lease).map_err(FlowError::Other)?;
        *workspace_slot = Some(workspace);
        let workspace = workspace_slot.as_ref().unwrap();
        if control.lost() || !renewed(&mut *self.store, lease, control).map_err(FlowError::Other)? {
            control.lost.store(true, Ordering::SeqCst);
            return Err(FlowError::Execution(needs_reconcile(
                "The assignment lease is no longer current.",
            )));
        }
        if self
            .store
            .cancellation_requested(lease)
            .map_err(FlowError::Other)?
        {
            control.cancelled.store(true, Ordering::SeqCst);
        }
        if self.stop.is_set() || control.cancelled.load(Ordering::SeqCst) {
            control.stop.set();
        }
        let mut outcome = if control.stop.is_set() {
            let stopped = self
                .supervisor
                .stop(&lease.unit_name)
                .map_err(FlowError::Other)?;
            *proof = Some(stopped.clone());
            CliOutcome {
                status: "cancelled".to_string(),
                text: String::new(),
                conversation_id: None,
                usage: None,
                summary: "The assignment stopped before execution.".to_string(),
                stop_proof: stopped,
                fresh_session: false,
                quota_diagnostic: None,
            }
        } else {
            self.store
                .checkpoint(
                    lease,
                    "Starting the selected coding agent in its isolated task workspace.",
                )
                .map_err(FlowError::Other)?;
            // Second pure policy check is immediately before spawning.
            if !verify_recipe(&self.config, lease) {
                return Err(FlowError::Execution(failed(
                    "Pinned execution policy changed before startup.",
                )));
            }
            let mut contexts = InvocationContexts::default();
            if lease.workflow_review_id.is_some() {
                let acquired = match &mut self.peer_contexts {
                    Some(peers) => peers.acquire(lease, workspace),
                    None => Err(protocol("peer context provider unavailable")),
                };
                match acquired {
                    Ok(peer) => contexts.peer = Some(peer),
                    Err(_) => {
                        return Err(FlowError::Execution(needs_reconcile(
                            "The current peer review target could not be verified.",
                        )))
                    }
                }
            }
            if lease.plan_decision_id.is_some() || lease.scope_plan_decision_id.is_some() {
                match self.contexts.read_plan(lease) {
                    Ok(plan) => contexts.plan = plan,
                    Err(_) => {
                        return Err(FlowError::Execution(needs_reconcile(
                            "The saved plan could not be verified; review is required before execution.",
                        )))
                    }
                }
            }
            if lease.resume_attempt_id.is_some()
                || lease.feedback_id.is_some()
                || lease.feedback_sha256.is_some()
            {
                let acquired = match &mut self.review_contexts {
                    Some(reviews) => reviews.acquire(lease, workspace),
                    None => Err(ReviewContextFailure::Other(protocol(
                        "review context provider unavailable",
                    ))),
                };
                match acquired {
                    Ok(Some(feedback)) => {
                        if crate::contexts::current_phase_context(
                            lease,
                            Some(&feedback),
                            contexts.plan.as_ref(),
                        )
                        .is_some()
                        {
                            contexts.feedback = Some(feedback);
                        }
                    }
                    Ok(None) => {}
                    Err(ReviewContextFailure::DeliveryUnavailable) => {
                        let _ = self.store.checkpoint(lease, RECOVERY_SUMMARY);
                        return Err(FlowError::Execution(needs_reconcile(RECOVERY_SUMMARY)));
                    }
                    Err(ReviewContextFailure::Other(_)) => {
                        return Err(FlowError::Execution(needs_reconcile(
                            FEEDBACK_INTEGRITY_SUMMARY,
                        )))
                    }
                }
            }
            if lease.workflow_feedback_review_id.is_some() {
                let acquired = match &mut self.peer_contexts {
                    Some(peers) => peers.acquire_feedback(
                        lease,
                        contexts.plan.as_ref(),
                        contexts.feedback.as_ref(),
                    ),
                    None => Err(protocol("peer context provider unavailable")),
                };
                match acquired {
                    Ok(feedback) => contexts.peer_feedback = Some(feedback),
                    Err(_) => {
                        return Err(FlowError::Execution(needs_reconcile(
                            "The complete workflow feedback could not be verified.",
                        )))
                    }
                }
            }
            if lease.mode == "review" {
                if let Some(externals) = &mut self.external_contexts {
                    match externals.acquire(lease, workspace) {
                        Ok(Some(external)) => contexts.external = Some(external),
                        Ok(None) => {}
                        Err(_) => {
                            return Err(FlowError::Execution(needs_reconcile(
                                "The complete external review context is unavailable.",
                            )))
                        }
                    }
                }
            }
            let outcome = if lease.workflow_review_id.is_some() {
                self.run_review(lease, workspace, control, contexts)
                    .map_err(runner_flow)?
            } else {
                self.runner
                    .run(
                        lease,
                        workspace,
                        self.make_callbacks(control, lease),
                        &control.stop,
                        &contexts,
                    )
                    .map_err(runner_flow)?
            };
            *proof = Some(outcome.stop_proof.clone());
            outcome
        };
        let proof = proof.as_ref().unwrap().clone();
        if self.stop.is_set() && !control.cancelled.load(Ordering::SeqCst) {
            outcome.status = "needs_reconcile".to_string();
            outcome.text = String::new();
            outcome.stop_proof = proof.clone();
            outcome.summary =
                "Worker shutdown requires review before any replacement attempt.".to_string();
        }
        if control.lost() {
            let (cause, summary) = lock(&control.stop_cause).clone();
            self.store
                .record_stop(
                    lease,
                    &proof,
                    summary
                        .as_deref()
                        .unwrap_or("Prior agent scope stopped after its lease was lost."),
                    &stop_cause(&cause, &proof),
                )
                .map_err(FlowError::Other)?;
            return Ok(BodyOutcome::Returned);
        }
        if !proof.scope_stopped {
            outcome.status = "needs_reconcile".to_string();
            outcome.text = String::new();
            outcome.stop_proof = proof.clone();
            outcome.summary = "Agent scope stop could not be verified.".to_string();
        }
        let usage = self.normalize_usage(lease, &outcome);
        self.publish_attempt(lease, &mut outcome, usage)
            .map_err(FlowError::Other)?;
        if proof.scope_stopped {
            // Reconciliation or publication handoff failure leaves
            // recovery fenced; it never changes the outcome.
            let recovery = recovery_from_lease(&self.config.owner, lease);
            if let Ok(digest) = workspace.digest(&mut *self.git) {
                if let Ok(receipt) = self.reconciler.reconcile(&recovery, &digest, &proof) {
                    if lease.mode == "implement" && outcome.status == "awaiting_review" {
                        let _ = self.store.queue_review(lease, &receipt);
                    }
                }
            }
        }
        Ok(BodyOutcome::Completed)
    }

    pub fn run_once(&mut self) -> Result<bool, WorkerError> {
        self.reconcile_pending()?;
        self.advertise()?;
        let profiles = lock(&self.cooldowns).selection().0;
        if profiles.is_empty() {
            self.collect_usage();
            return Ok(false);
        }
        let delivered = if let Some(delivery) = &mut self.delivery {
            match delivery.claim(&self.config.worker_id, &self.incarnation, &profiles) {
                Ok(lease) => lease,
                Err(_) => {
                    eprintln!("Task delivery unavailable; checking durable work");
                    None
                }
            }
        } else {
            None
        };
        // Keep the durable scan for older queued work and broker outages.
        let lease = match delivered {
            Some(lease) => Some(lease),
            None => self
                .store
                .claim(&self.config.worker_id, &self.incarnation, &profiles)?,
        };
        if let Some(lease) = lease {
            self.process(lease)?;
            self.collect_usage();
            return Ok(true);
        }
        self.collect_usage();
        Ok(false)
    }

    pub fn collect_usage(&mut self) {
        if let Some(collector) = &mut self.collector {
            if !self.stop.is_set() && collector.run_once().is_err() {
                eprintln!("Agent metadata collector unavailable");
            }
        }
    }

    pub fn run_forever(&mut self) {
        while !self.stop.is_set() {
            let mut failed = false;
            // LISTEN is committed by the DB port before the first scan.
            while !self.stop.is_set() {
                match self.run_once() {
                    Ok(true) => continue,
                    Ok(false) => {
                        if !self.store.listen_wait(SCAN_SECONDS) {
                            self.stop.wait_timeout(SCAN_SECONDS);
                        }
                    }
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                eprintln!("Coding worker reconnecting; no assignment is automatically replayed");
                self.stop.wait_timeout(SCAN_SECONDS);
            }
        }
    }
}
