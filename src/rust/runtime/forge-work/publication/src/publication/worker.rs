use std::collections::HashSet;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::worker::agent_branch::BranchReservation;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_ports::{ChecksPort, SnapshotPort};

use crate::publication::publication_clients::{
    branch_name, GitHubPullRequestClient, GitRepositoryProvider, PublicationError,
};
use crate::publication::publication_config::PublicationConfig;
use crate::publication::trusted_delivery::validate_uid;

use super::*;

impl PublicationWorker {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: PublicationConfig,
        store: Arc<dyn PublicationClaimPort>,
        snapshots: Box<dyn SnapshotPort>,
        git: GitRepositoryProvider,
        checks: Box<dyn ChecksPort>,
        pull_requests: GitHubPullRequestClient,
        candidates: ReviewedCandidateProvider,
    ) -> Self {
        PublicationWorker {
            config,
            store,
            snapshots,
            git,
            checks,
            pull_requests,
            candidates,
            reviewer: None,
            merger: None,
            native_ci: None,
            listener: None,
            post_merge: None,
            source_observer: None,
            release: None,
            jenkins_drain: None,
            branch_provider: None,
            stop: Arc::new(AtomicBool::new(false)),
            automation: Vec::new(),
            automation_index: 0,
            yield_post_merge: false,
        }
    }

    pub fn refresh_automation(&mut self) {
        let mut automation = Vec::new();
        if self.post_merge.is_some() {
            automation.push("post_merge");
        }
        if self.source_observer.is_some() {
            automation.push("source_observer");
        }
        if self.release.is_some() {
            automation.push("release");
        }
        self.automation = automation;
    }

    pub fn process(&mut self, job: &Value) -> Result<(), PublicationError> {
        validate_job(&self.config, job)?;
        let job = job.clone();
        let done = Arc::new(AtomicBool::new(false));
        let local_stop = Arc::new(AtomicBool::new(false));
        let store = self.store.clone();
        let worker_stop = self.stop.clone();
        let heartbeat_job = job.clone();
        let heartbeat_done = done.clone();
        let heartbeat_stop = local_stop.clone();
        let heartbeat = std::thread::spawn(move || {
            while !heartbeat_done.load(Ordering::SeqCst) {
                let lost = worker_stop.load(Ordering::SeqCst)
                    || heartbeat_stop.load(Ordering::SeqCst)
                    || !store.publication_renew(&heartbeat_job).unwrap_or(false);
                if lost {
                    heartbeat_stop.store(true, Ordering::SeqCst);
                    return;
                }
                for _ in 0..100 {
                    if heartbeat_done.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        });
        let outcome = self.process_locked(&job, &local_stop);
        done.store(true, Ordering::SeqCst);
        let _ = heartbeat.join();
        outcome
    }

    pub(super) fn require_lease(
        &self,
        job: &Value,
        local_stop: &AtomicBool,
    ) -> Result<(), ProcessFailure> {
        if self.stop.load(Ordering::SeqCst) || local_stop.load(Ordering::SeqCst) {
            local_stop.store(true, Ordering::SeqCst);
            return Err(failure("publication_lease_lost"));
        }
        match self.store.publication_renew(job) {
            Ok(true) => Ok(()),
            Ok(false) => {
                local_stop.store(true, Ordering::SeqCst);
                Err(failure("publication_lease_lost"))
            }
            Err(error) => Err(provider_failure(error)),
        }
    }

    pub(super) fn process_locked(
        &mut self,
        job: &Value,
        local_stop: &Arc<AtomicBool>,
    ) -> Result<(), PublicationError> {
        let job = job.clone();
        let mut branch: Option<String> = None;
        let mut head: Option<String> = None;
        let result = self.process_inner(&job, local_stop, &mut branch, &mut head);
        match result {
            Ok(()) => Ok(()),
            Err(ProcessFailure {
                code,
                conflict: true,
            }) => {
                let _ = self.store.publication_finish(
                    &job,
                    "failed",
                    &format!("Publication stopped: {code}. Review before retrying."),
                    branch.as_deref(),
                    head.as_deref(),
                    None,
                );
                Ok(())
            }
            Err(ProcessFailure { code, .. }) => {
                if branch.is_some() && head.is_some() && !local_stop.load(Ordering::SeqCst) {
                    if let Ok(()) = self.require_lease(&job, local_stop) {
                        let reconciled = (|| -> Option<String> {
                            let url = self
                                .pull_requests
                                .find(&job, head.as_deref()?, None)
                                .ok()??;
                            let remote = self.git.remote_head(&job).ok()?;
                            if remote.as_deref() != head.as_deref() {
                                return None;
                            }
                            Some(url)
                        })();
                        if let Some(url) = reconciled {
                            if let Some(provider) = &mut self.branch_provider {
                                if provider.persistent_enabled() {
                                    if let Ok(Some(reservation)) = provider.acquire(
                                        &job,
                                        None,
                                        Some(text(&job, "publication_id")),
                                    ) {
                                        let _ = provider.record_publication(
                                            &reservation,
                                            head.as_deref(),
                                            Some(&url),
                                            Some(text(&job, "publication_id")),
                                        );
                                    }
                                }
                            }
                            let _ = self.store.publication_finish(
                                &job,
                                "published",
                                "Existing matching PR reconciled after an uncertain acknowledgement.",
                                branch.as_deref(),
                                head.as_deref(),
                                Some(&url),
                            );
                            return Ok(());
                        }
                    }
                }
                let _ = self.store.publication_finish(
                    &job,
                    "failed",
                    &format!("Publication stopped: {code}. Review before retrying."),
                    branch.as_deref(),
                    head.as_deref(),
                    None,
                );
                Ok(())
            }
        }
    }

    pub(super) fn process_inner(
        &mut self,
        job: &Value,
        local_stop: &Arc<AtomicBool>,
        branch_out: &mut Option<String>,
        head_out: &mut Option<String>,
    ) -> Result<(), ProcessFailure> {
        // The lock mirrors Python's _locked context manager.
        let publication = validate_uid(text(job, "publication_id"))
            .map_err(|_| failure("invalid_publication_lease"))?;
        let path = self.config.state_root().join(format!("{publication}.lock"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .custom_flags(libc_o_nofollow())
            .mode(0o600)
            .open(&path)
            .map_err(|_| failure("publication_state_unavailable"))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(_) => return Err(failure("publication_already_owned")),
        }
        let result = self.process_body(job, local_stop, branch_out, head_out);
        let _ = file.unlock();
        result
    }

    pub(super) fn process_body(
        &mut self,
        job: &Value,
        local_stop: &Arc<AtomicBool>,
        branch_out: &mut Option<String>,
        head_out: &mut Option<String>,
    ) -> Result<(), ProcessFailure> {
        let mut job = job.clone();
        self.require_lease(&job, local_stop)?;
        self.checks
            .quiesce(&job)
            .map_err(|error| failure(&error.to_string()))?;
        // The independently reviewed exact candidate is
        // immutable. A later main merge would invalidate its
        // verification identity.
        let (repository, head) = self
            .candidates
            .acquire(&job)
            .map_err(|error| failure(&error.to_string()))?;
        *head_out = Some(head.clone());
        if head != text(&job, "candidate_commit") {
            return Err(failure("review_candidate_changed"));
        }
        self.git
            .verify(&repository, &head)
            .map_err(|error| failure(error.code()))?;
        if let Some(native_ci) = &self.native_ci {
            job = native_ci
                .publication_job(&job)
                .map_err(|error| failure(error.code()))?;
        }
        let mut reservation: Option<BranchReservation> = None;
        if let Some(provider) = &mut self.branch_provider {
            if provider.persistent_enabled() {
                reservation = provider
                    .acquire(&job, None, Some(text(&job, "publication_id")))
                    .map_err(|error| match error {
                        crate::worker::agent_branch::BranchError::Conflict(conflict) => {
                            ProcessFailure {
                                code: conflict.code.clone(),
                                conflict: true,
                            }
                        }
                        other => failure(&other.to_string()),
                    })?;
                if let Some(reservation) = &reservation {
                    job["agent_profile"] = json!(reservation.agent_profile);
                    job["branch_name"] = json!(reservation.branch_name);
                }
            }
        }
        self.require_lease(&job, local_stop)?;
        let branch = match &reservation {
            Some(reservation) => reservation.branch_name.clone(),
            None => branch_name(&job, Some(&self.config)).map_err(|error| failure(error.code()))?,
        };
        *branch_out = Some(branch.clone());
        let finish = self
            .store
            .publication_finish(
                &job,
                "publishing",
                "Isolated fixed checks passed.",
                Some(&branch),
                Some(&head),
                None,
            )
            .map_err(provider_failure)?;
        if finish.is_null()
            || finish
                .as_object()
                .map(|object| object.is_empty())
                .unwrap_or(false)
        {
            return Err(failure("publication_lease_lost"));
        }
        self.require_lease(&job, local_stop)?;
        let existing_head = self.git.remote_head(&job).map_err(provider_failure)?;
        let previous = job
            .get("expected_remote_head")
            .and_then(Value::as_str)
            .map(|value| value.to_string());
        let url = if let Some(reservation) = &reservation {
            self.publish_reserved(
                &job,
                &repository,
                &head,
                existing_head.as_deref(),
                previous.as_deref(),
                reservation,
                local_stop,
            )?
        } else {
            self.publish_legacy(
                &job,
                &repository,
                &head,
                existing_head.as_deref(),
                previous.as_deref(),
                local_stop,
            )?
        };
        self.require_lease(&job, local_stop)?;
        let finish = self
            .store
            .publication_finish(
                &job,
                "published",
                "Verified implementation PR is ready for review.",
                Some(&branch),
                Some(&head),
                Some(&url),
            )
            .map_err(provider_failure)?;
        if finish.is_null()
            || finish
                .as_object()
                .map(|object| object.is_empty())
                .unwrap_or(false)
        {
            return Err(failure("publication_lease_lost"));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn publish_reserved(
        &mut self,
        job: &Value,
        repository: &Path,
        head: &str,
        existing_head: Option<&str>,
        previous: Option<&str>,
        reservation: &BranchReservation,
        local_stop: &Arc<AtomicBool>,
    ) -> Result<String, ProcessFailure> {
        let mut allowed: HashSet<Option<String>> = HashSet::new();
        allowed.insert(None);
        allowed.insert(Some(head.to_string()));
        for known in [
            previous.map(|value| value.to_string()),
            reservation.head_commit_sha.clone(),
            reservation.active_candidate_commit.clone(),
        ]
        .into_iter()
        .flatten()
        {
            allowed.insert(Some(known));
        }
        if !allowed.contains(&existing_head.map(|value| value.to_string())) {
            return Err(failure("remote_branch_identity_changed"));
        }
        let expected_pr_url = reservation.active_pr_url.as_deref();
        let prior_url = if expected_pr_url.is_some()
            && existing_head.is_some()
            && existing_head != Some(head)
        {
            self.pull_requests
                .find(job, existing_head.unwrap_or_default(), expected_pr_url)
                .map_err(|error| failure(error.code()))?
        } else {
            None
        };
        let mut url = if existing_head == Some(head) || expected_pr_url.is_none() {
            self.pull_requests
                .find(job, head, expected_pr_url)
                .map_err(|error| failure(error.code()))?
        } else {
            None
        };
        if url.is_some() && existing_head != Some(head) {
            return Err(failure("remote_branch_identity_changed"));
        }
        if url.is_none() {
            if existing_head != Some(head) {
                self.require_lease(job, local_stop)?;
                let reservation_json =
                    crate::publication::native_jenkins::reservation_value_pub(reservation);
                self.git
                    .push(
                        job,
                        repository,
                        head,
                        existing_head,
                        Some(&reservation_json),
                        Some(
                            &mut self.pull_requests
                                as &mut dyn crate::publication::publication_clients::PublicationPullRequestsPort,
                        ),
                    )
                    .map_err(provider_failure)?;
                if self
                    .git
                    .remote_head(job)
                    .map_err(provider_failure)?
                    .as_deref()
                    != Some(head)
                {
                    return Err(failure("remote_branch_identity_changed"));
                }
                if let Some(provider) = &mut self.branch_provider {
                    provider
                        .record_publication(
                            reservation,
                            Some(head),
                            None,
                            Some(text(job, "publication_id")),
                        )
                        .map_err(|error| failure(&error.to_string()))?;
                }
            }
            self.require_lease(job, local_stop)?;
            if prior_url.is_some() || expected_pr_url.is_some() {
                url = self
                    .pull_requests
                    .find(job, head, expected_pr_url.or(prior_url.as_deref()))
                    .map_err(|error| failure(error.code()))?;
            } else {
                let open_prs = self
                    .pull_requests
                    .list_open(job)
                    .map_err(|error| failure(error.code()))?;
                if !open_prs.is_empty() {
                    // Lost-ACK reconciliation for exact matching
                    // candidate only.
                    if open_prs.len() == 1 && open_prs[0]["head"]["sha"].as_str() == Some(head) {
                        url = Some(
                            self.pull_requests
                                .validated(job, head, &open_prs[0])
                                .map_err(|error| failure(error.code()))?,
                        );
                    } else {
                        return Err(failure("branch_open_pr_conflict"));
                    }
                } else {
                    url = Some(
                        self.pull_requests
                            .create(job, head)
                            .map_err(|error| failure(error.code()))?,
                    );
                }
            }
            if url.is_none() {
                return Err(failure("pull_request_update_unconfirmed"));
            }
        }
        let url = url.expect("checked");
        if let Some(provider) = &mut self.branch_provider {
            provider
                .record_publication(
                    reservation,
                    Some(head),
                    Some(&url),
                    Some(text(job, "publication_id")),
                )
                .map_err(|error| failure(&error.to_string()))?;
        }
        Ok(url)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn publish_legacy(
        &mut self,
        job: &Value,
        repository: &Path,
        head: &str,
        existing_head: Option<&str>,
        previous: Option<&str>,
        local_stop: &Arc<AtomicBool>,
    ) -> Result<String, ProcessFailure> {
        let allowed: HashSet<Option<String>> = match previous {
            None => [None, Some(head.to_string())].into_iter().collect(),
            Some(previous) => [Some(previous.to_string()), Some(head.to_string())]
                .into_iter()
                .collect(),
        };
        if !allowed.contains(&existing_head.map(|value| value.to_string())) {
            return Err(failure("remote_branch_identity_changed"));
        }
        let prior_url = if previous.is_some() && existing_head == previous {
            self.pull_requests
                .find(job, previous.unwrap_or_default(), None)
                .map_err(|error| failure(error.code()))?
        } else {
            None
        };
        let mut url = if existing_head == Some(head) || previous.is_none() {
            self.pull_requests
                .find(job, head, None)
                .map_err(|error| failure(error.code()))?
        } else {
            None
        };
        if url.is_some() && existing_head != Some(head) {
            return Err(failure("remote_branch_identity_changed"));
        }
        if url.is_none() {
            if existing_head != Some(head) {
                if let Some(previous) = previous {
                    self.git
                        .git(
                            Some(repository),
                            &["merge-base", "--is-ancestor", previous, head],
                            false,
                            60.0,
                        )
                        .map_err(|error| failure(error.code()))?;
                }
                self.require_lease(job, local_stop)?;
                self.git
                    .push(job, repository, head, None, None, None)
                    .map_err(provider_failure)?;
                if self
                    .git
                    .remote_head(job)
                    .map_err(provider_failure)?
                    .as_deref()
                    != Some(head)
                {
                    return Err(failure("remote_branch_identity_changed"));
                }
            }
            self.require_lease(job, local_stop)?;
            url = if prior_url.is_some() {
                self.pull_requests
                    .find(job, head, None)
                    .map_err(|error| failure(error.code()))?
            } else {
                Some(
                    self.pull_requests
                        .create(job, head)
                        .map_err(|error| failure(error.code()))?,
                )
            };
            if url.is_none() {
                return Err(failure("pull_request_update_unconfirmed"));
            }
        }
        Ok(url.expect("checked"))
    }

    pub fn run_once(&mut self) -> Result<bool, PublicationError> {
        if self.stop.load(Ordering::SeqCst) {
            return Ok(false);
        }
        if let Some(native_ci) = &self.native_ci {
            native_ci.reconcile_once(16)?;
        }
        if let Some(provider) = &mut self.branch_provider {
            if provider.persistent_enabled() {
                let repositories: HashSet<String> =
                    self.config.repositories.keys().cloned().collect();
                provider
                    .reconcile_reservations(&mut self.pull_requests, &repositories)
                    .map_err(|error| PublicationError::new(&error.to_string()))?;
            }
        }
        if !self.automation.is_empty() {
            // A slow observation can outlast the DB polling
            // delay. Always give review/merge/publication one
            // turn before claiming more main CI.
            if self.yield_post_merge {
                self.yield_post_merge = false;
            } else {
                for _ in 0..self.automation.len() {
                    let kind = self.automation[self.automation_index % self.automation.len()];
                    self.automation_index += 1;
                    let ran = match kind {
                        "post_merge" => self
                            .post_merge
                            .as_mut()
                            .expect("automation")
                            .run_once()
                            .map_err(provider_publication)?,
                        "source_observer" => self
                            .source_observer
                            .as_mut()
                            .expect("automation")
                            .run_once()
                            .map_err(|message| PublicationError::new(&message))?,
                        _ => self
                            .release
                            .as_mut()
                            .expect("automation")
                            .run_batch()
                            .map_err(provider_publication)?,
                    };
                    if ran {
                        self.yield_post_merge = true;
                        return Ok(true);
                    }
                }
            }
        }
        let use_branch_claim = self
            .branch_provider
            .as_ref()
            .map(|provider| provider.persistent_enabled())
            .unwrap_or(false);
        let worker_id: String = self.config.worker.worker_id.chars().take(54).collect();
        if let Some(reviewer) = &mut self.reviewer {
            let review = if use_branch_claim {
                self.store
                    .review_claim_for_branch_policy(&format!("{worker_id}-reviewer"))
            } else {
                self.store.review_claim(&format!("{worker_id}-reviewer"))
            }
            .map_err(provider_publication)?;
            if let Some(review) = review {
                reviewer
                    .process(&review)
                    .map_err(|error| PublicationError::new(&error.to_string()))?;
                return Ok(true);
            }
        }
        if let Some(merger) = &mut self.merger {
            let merge = self
                .store
                .merge_claim(&format!("{worker_id}-merger"))
                .map_err(provider_publication)?;
            if let Some(merge) = merge {
                merger.process(&merge).map_err(provider_publication)?;
                return Ok(true);
            }
        }
        let job = if use_branch_claim {
            self.store
                .publication_claim_for_branch_policy(&format!("{worker_id}-publisher"))
        } else {
            self.store
                .publication_claim(&format!("{worker_id}-publisher"))
        }
        .map_err(provider_publication)?;
        let Some(job) = job else { return Ok(false) };
        self.process(&job)?;
        Ok(true)
    }
}

impl PublicationWorker {
    /// The host run loop (work_publication.py's run_forever): the
    /// intent drain runs on its own thread; the main loop subscribes
    /// before scanning, runs passes until idle, then waits on the
    /// queue listener (or the stop flag) for five seconds. A failed
    /// pass is logged and the loop re-enters after a pause — no
    /// remote action is replayed.
    pub fn run_forever(&mut self) {
        let (drain_done, drain_thread) = match self.jenkins_drain.take() {
            Some(mut drain) => {
                let stop = Arc::clone(&self.stop);
                let (sender, receiver) = std::sync::mpsc::channel::<()>();
                let thread = std::thread::spawn(move || {
                    drain.run(&stop);
                    let _ = sender.send(());
                });
                (Some(receiver), Some(thread))
            }
            None => (None, None),
        };
        let listener: Option<std::sync::Arc<std::sync::Mutex<Box<dyn PublicationListenerPort>>>> =
            self.listener
                .take()
                .map(|listener| std::sync::Arc::new(std::sync::Mutex::new(listener)));
        while !self.stop.load(Ordering::SeqCst) {
            // Subscribe before scanning: install the wait drain so
            // long native CI waits keep the listener drained.
            if let (Some(native_ci), Some(listener)) = (&self.native_ci, &listener) {
                let drain_listener = std::sync::Arc::clone(listener);
                native_ci.set_drain(Some(Box::new(move || {
                    if let Ok(mut listener) = drain_listener.lock() {
                        listener.wait(0.0);
                    }
                })));
            }
            let outcome = self.run_until_idle(&listener);
            if let Some(native_ci) = &self.native_ci {
                native_ci.set_drain(None);
            }
            if outcome.is_err() {
                eprintln!("Publication queue unavailable; no remote action replayed");
                self.wait_stop(5.0);
            }
        }
        if let (Some(receiver), Some(_thread)) = (drain_done, drain_thread) {
            // Bounded shutdown: a stuck drain is abandoned (the
            // process is exiting; the thread dies with it).
            let _ = receiver.recv_timeout(std::time::Duration::from_secs_f64(
                crate::publication::jenkins_lifecycle::DRAIN_SHUTDOWN_TIMEOUT_SECONDS,
            ));
        }
    }

    pub(super) fn run_until_idle(
        &mut self,
        listener: &Option<std::sync::Arc<std::sync::Mutex<Box<dyn PublicationListenerPort>>>>,
    ) -> Result<(), PublicationError> {
        while !self.stop.load(Ordering::SeqCst) {
            if self.run_once()? {
                continue;
            }
            match listener {
                Some(listener) => {
                    if let Ok(mut listener) = listener.lock() {
                        listener.wait(5.0);
                    }
                }
                None => self.wait_stop(5.0),
            }
        }
        Ok(())
    }

    pub(super) fn wait_stop(&self, seconds: f64) {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds.max(0.0));
        while !self.stop.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}
