//! Own an attempt’s renewal lifetime through workspace, execution, and publication.

use super::{
    lock, protocol, renew_loop, stop_cause, validate_lease, AdvertiseShared, AttemptControl,
    CodingWorker, FlowError,
};
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::runner::StopFlag;
use crate::worker::types::{CliOutcome, StopProof};
use crate::worker::workspace::WorkspaceLease;
use std::sync::Arc;

struct FinishRenewal<'a>(&'a StopFlag);

impl Drop for FinishRenewal<'_> {
    fn drop(&mut self) {
        self.0.set();
    }
}

impl CodingWorker {
    pub fn process(&mut self, raw: Lease) -> Result<(), WorkerError> {
        validate_lease(&raw)?;
        let lease = raw;
        if lease.worker_id != self.config.worker_id || lease.incarnation != self.incarnation {
            return Err(protocol(
                "Coding claim belongs to another worker incarnation",
            ));
        }
        let control = Arc::new(AttemptControl::new());
        let _renewal = FinishRenewal(&control.done);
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
        match body {
            Ok(_) => Ok(()),
            Err(FlowError::Execution(error)) => {
                let proof = match proof {
                    Some(proof) => proof,
                    None => self.supervisor.stop(&lease.unit_name)?,
                };
                let (outcome_status, error_summary) = crate::worker::runner::error_outcome(&error);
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
        }
    }
}
