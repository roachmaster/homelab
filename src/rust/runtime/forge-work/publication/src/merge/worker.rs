use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::publication::delivery_stores::{error_code, MergeStorePort, NativeMergeFailureError};
use crate::publication::durable_files::O_NOFOLLOW;
use crate::publication::publication_clients::{uuid, ProviderError, PublicationError};
use crate::publication::publication_config::PublicationConfig;

use super::identity::{is_digest, is_sha_text};
use super::ports::{
    MergeBranchPort, MergeNativeCiPort, MergeProviderPort, MergeRepairPort, MergeReservation,
    MergeSourceSyncPort,
};

pub struct MergeWorker {
    pub config: PublicationConfig,
    pub store: Arc<dyn MergeStorePort>,
    pub provider: Box<dyn MergeProviderPort>,
    pub source_sync: Box<dyn MergeSourceSyncPort>,
    pub stop: Arc<AtomicBool>,
    pub native_ci: Option<Box<dyn MergeNativeCiPort>>,
    pub repair_sources: Option<Box<dyn MergeRepairPort>>,
    pub branch_provider: Option<Box<dyn MergeBranchPort>>,
}

impl MergeWorker {
    pub fn process(&mut self, job: &Value) -> Result<(), ProviderError> {
        let mut job = job.clone();
        if let Some(native_ci) = self.native_ci.as_mut() {
            job = native_ci.publication_job(&job)?;
        }
        for name in [
            "merge_id",
            "workflow_id",
            "task_id",
            "review_id",
            "lease_token",
            "target_publication_id",
            "source_publication_id",
        ] {
            uuid(Some(&job[name]))?;
        }
        if !self.config.merge_enabled
            || job.get("merge_method").and_then(|value| value.as_str()) != Some("merge")
            || !self
                .config
                .repositories
                .contains_key(job["project_alias"].as_str().unwrap_or_default())
            || !self
                .config
                .worker
                .autonomous_projects
                .iter()
                .any(|alias| alias == job["project_alias"].as_str().unwrap_or_default())
            || !is_sha_text(job["candidate_commit"].as_str().unwrap_or_default())
            || !is_digest(job["gate_manifest_sha256"].as_str().unwrap_or_default())
            || !is_digest(job["policy_digest"].as_str().unwrap_or_default())
        {
            return Err(ProviderError::Publication(PublicationError::Code(
                "merge_not_authorized".to_string(),
            )));
        }
        let done = Arc::new(AtomicBool::new(false));
        let lost = Arc::new(AtomicBool::new(false));
        let store = self.store.clone();
        let stop = self.stop.clone();
        let job_lease = job.clone();
        let lost_flag = lost.clone();
        let require_lease = move || -> Result<(), PublicationError> {
            if stop.load(Ordering::SeqCst)
                || lost_flag.load(Ordering::SeqCst)
                || !store.merge_renew(&job_lease).unwrap_or(false)
            {
                lost_flag.store(true, Ordering::SeqCst);
                return Err(PublicationError::Code("merge_lease_lost".to_string()));
            }
            Ok(())
        };
        let heartbeat_store = self.store.clone();
        let heartbeat_job = job.clone();
        let heartbeat_done = done.clone();
        let heartbeat_lost = lost.clone();
        let heartbeat_stop = self.stop.clone();
        let heartbeat = std::thread::spawn(move || {
            while !heartbeat_done.load(Ordering::SeqCst) {
                let renewed = !heartbeat_stop.load(Ordering::SeqCst)
                    && !heartbeat_lost.load(Ordering::SeqCst)
                    && heartbeat_store.merge_renew(&heartbeat_job).unwrap_or(false);
                if !renewed {
                    heartbeat_lost.store(true, Ordering::SeqCst);
                    return;
                }
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(10)
                    && !heartbeat_done.load(Ordering::SeqCst)
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        let result = self.process_inner(&mut job, &require_lease, &lost);
        done.store(true, Ordering::SeqCst);
        let join_deadline = Instant::now() + Duration::from_secs(12);
        while !heartbeat.is_finished() && Instant::now() < join_deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        result
    }

    fn process_inner(
        &mut self,
        job: &mut Value,
        require_lease: &(dyn Fn() -> Result<(), PublicationError> + Send + Sync),
        lost: &Arc<AtomicBool>,
    ) -> Result<(), ProviderError> {
        let mut intent: Option<Value> = if job
            .get("intent")
            .map(|value| value.is_null())
            .unwrap_or(true)
        {
            None
        } else {
            Some(job["intent"].clone())
        };
        let mut mutable = false;
        let mut reservation: Option<MergeReservation> = None;
        // The per-merge lock file (fcntl.flock in Python).
        let lock_path = self.config.state_root().join(format!(
            "{}.merge.lock",
            job["merge_id"].as_str().unwrap_or_default()
        ));
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .custom_flags(O_NOFOLLOW)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|error| ProviderError::Other(error.to_string()))?;
        lock_file
            .try_lock()
            .map_err(|error| ProviderError::Other(format!("{error:?}")))?;
        let outcome = (|| -> Result<(), ProviderError> {
            require_lease().map_err(ProviderError::Publication)?;
            if let Some(branch_provider) = self.branch_provider.as_mut() {
                if branch_provider.persistent_enabled() {
                    reservation = branch_provider.verify_merge_owner(job)?;
                    if let Some(reservation) = &reservation {
                        let mut updated = job.clone();
                        updated["agent_profile"] = json!(reservation.agent_profile);
                        updated["branch_name"] = json!(reservation.branch_name);
                        *job = updated;
                    }
                }
            }
            if intent.is_none() {
                let proposed = self.provider.prepare(job)?;
                require_lease().map_err(ProviderError::Publication)?;
                let stored = self.store.merge_intent(job, &proposed)?;
                if stored != proposed {
                    return Err(ProviderError::Publication(PublicationError::Code(
                        "merge_intent_unconfirmed".to_string(),
                    )));
                }
                intent = Some(stored);
            }
            let intent_value = intent.clone().unwrap_or(Value::Null);
            self.provider.validate_intent(job, &intent_value)?;
            require_lease().map_err(ProviderError::Publication)?;
            if !self.provider.reconcile(job, &intent_value)? {
                if job["observation_only"].as_bool() == Some(true) {
                    let observed = self.provider.main_head(job)?;
                    if intent_value["expected_main"].as_str() == Some(&observed) {
                        require_lease().map_err(ProviderError::Publication)?;
                        if self.store.merge_observed_base(job, &observed)? {
                            return Ok(());
                        }
                        return Err(ProviderError::Publication(PublicationError::new(
                            "merge_observation_lease_lost",
                        )));
                    }
                    return Err(ProviderError::Publication(PublicationError::Code(
                        "merge_main_requires_reverification".into(),
                    )));
                }
                if reservation.is_some() {
                    if let Some(branch_provider) = self.branch_provider.as_mut() {
                        branch_provider.verify_merge_owner(job)?;
                    }
                }
                mutable = true;
                self.provider.apply(job, &intent_value, require_lease)?;
            }
            require_lease().map_err(ProviderError::Publication)?;
            self.source_sync
                .synchronize(job, &intent_value, require_lease)?;
            require_lease().map_err(ProviderError::Publication)?;
            self.store.merge_finish(
                job,
                "merged",
                &json!({
                    "candidate_commit": job["candidate_commit"],
                    "merge_commit": intent_value["merge_commit"],
                    "pr_url": job["pr_url"],
                    "summary": "The independently approved candidate tree was merged without incorporating unreviewed bytes.",
                }),
            )?;
            if let (Some(branch_provider), Some(reservation)) =
                (self.branch_provider.as_mut(), reservation.as_ref())
            {
                // Release failures are deferred to restart
                // reconciliation after merge (logged in Python).
                let _ = branch_provider.release(
                    reservation,
                    "merged",
                    true,
                    intent_value["merge_commit"].as_str(),
                );
            }
            Ok(())
        })();
        if let Err(error) = outcome {
            // A failed read or checkpoint cannot establish whether a prior write landed.
            let code = error_code(&error, "");
            let quarantine_hold = matches!(
                code.as_str(),
                "main_quarantined" | "main_quarantine_unavailable"
            );
            let can_recover = !quarantine_hold
                && (job["observation_only"].as_bool() != Some(true)
                    || code == "merge_main_requires_reverification");
            if can_recover && !lost.load(Ordering::SeqCst) {
                self.recover_failure(job, intent.as_ref(), mutable, &error, require_lease);
            }
            return Err(error);
        }
        Ok(())
    }

    fn recover_failure(
        &mut self,
        job: &Value,
        intent: Option<&Value>,
        mutable: bool,
        error: &ProviderError,
        require_lease: &(dyn Fn() -> Result<(), PublicationError> + Send + Sync),
    ) {
        // Mirrors the Python recovery: prove whether the merge
        // landed before deciding between repair, merged,
        // needs_reconcile and handoff. Any failure inside the
        // recovery leaves the outcome to lease reconciliation.
        let recovered = (|| -> Result<(), ProviderError> {
            require_lease().map_err(ProviderError::Publication)?;
            let remote_merged = match intent {
                Some(intent) => self.provider.reconcile(job, intent)?,
                None => false,
            };
            let no_merge_confirmed = !remote_merged;
            let mut merged = false;
            if remote_merged {
                if let Ok(()) = self
                    .source_sync
                    .synchronize(job, intent.unwrap(), require_lease)
                {
                    merged = true
                }
            }
            // Keep the original lease reclaimable when a write may still be
            // in flight or its local source synchronization has not finished.
            let code = error_code(error, "merge_unavailable");
            let rejected = matches!(
                code.as_str(),
                "merge_main_requires_reverification"
                    | "reference_not_fast_forward"
                    | "main_merge_conflict"
            );
            if (remote_merged || mutable && !rejected) && !merged {
                return Ok(());
            }
            let current_main = if no_merge_confirmed && self.repair_sources.is_some() {
                self.provider.main_head(job).ok()
            } else {
                None
            };
            let main_raced = intent.is_some()
                && current_main.is_some()
                && current_main.as_deref()
                    != intent.map(|value| value["expected_main"].as_str().unwrap_or_default());
            if let Some(repair) = self.repair_sources.as_mut().filter(|_| {
                no_merge_confirmed
                    && (matches!(
                        code.as_str(),
                        "merge_main_requires_reverification" | "reference_not_fast_forward"
                    ) || main_raced)
            }) {
                // A read-only exact-reference reconciliation
                // above has ruled out a successful main update.
                // Preserve the approved candidate; a new
                // unapproved source receipt alone may start the
                // bounded author repair cycle.
                let outcome = {
                    repair.prepare(
                        job,
                        current_main.as_deref().unwrap_or_default(),
                        require_lease,
                    )?
                };
                require_lease().map_err(ProviderError::Publication)?;
                match self.store.native_merge_failure(job, &outcome) {
                    Ok(_) => {}
                    Err(NativeMergeFailureError::Conflict) => {
                        self.store.merge_finish(
                            job,
                            "handoff",
                            &json!({
                                "candidate_commit": job["candidate_commit"],
                                "merge_commit": null,
                                "pr_url": job["pr_url"],
                                "summary": "Merge repair stopped: the existing bounded repair budget or admission guard rejected another round.",
                            }),
                        )?;
                    }
                    Err(NativeMergeFailureError::Connection(_)) => {
                        // Replay only the exact durable DB
                        // outcome; never repeat source
                        // preparation or a push.
                        self.store
                            .native_merge_failure(job, &outcome)
                            .map_err(|failure| ProviderError::Other(format!("{failure:?}")))?;
                    }
                    Err(NativeMergeFailureError::Other(message)) => {
                        return Err(ProviderError::Other(message));
                    }
                }
                return Ok(());
            }
            self.store.merge_finish(
                job,
                if merged {
                    "merged"
                } else if mutable && code == "main_merge_conflict" {
                    "needs_reconcile"
                } else {
                    "handoff"
                },
                &json!({
                    "candidate_commit": job["candidate_commit"],
                    "merge_commit": intent.map(|value| value["merge_commit"].clone()).unwrap_or(Value::Null),
                    "pr_url": job["pr_url"],
                    "summary": if merged {
                        "Merged reference reconciled.".to_string()
                    } else {
                        format!("Merge stopped: {code}.")
                    },
                }),
            )?;
            Ok(())
        })();
        let _ = recovered;
    }
}
