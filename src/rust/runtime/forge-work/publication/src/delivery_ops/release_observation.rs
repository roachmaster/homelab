//! Reconcile the observed release ref against admitted candidates before scheduling a build.
use super::{provider_message, SourceObserver};
use crate::publication::delivery_stores::{
    ObservedReleaseCandidate, ReleaseRefAttempt, ReleaseRefOutcome,
};
use serde_json::Value;

impl SourceObserver {
    pub(super) fn observe_release(
        &mut self,
        project: &str,
        repository: &str,
        commit: &str,
        tree: &str,
        observed: &Value,
    ) -> Result<(), String> {
        let candidate_due = observed["candidate_due"] == true;
        let build_due = observed["release_build_due"] == true;
        if !candidate_due && !build_due {
            return Ok(());
        }
        let verification = if candidate_due {
            Some(
                observed["verification_id"]
                    .as_str()
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or("invalid protected verification identity")?,
            )
        } else {
            None
        };
        let tip = self
            .delivery
            .release_head(project)
            .map_err(|e| e.to_string())?;
        if let Some(verification) = verification {
            if !self
                .store
                .record_release_candidate(ObservedReleaseCandidate {
                    project,
                    repository,
                    verification,
                    commit,
                    tree,
                    release_baseline: tip.as_deref(),
                })
                .map_err(provider_message)?
            {
                return Err("main verification changed during release observation".into());
            }
        }
        // A protected main receipt can belong to an older, already promoted commit.
        // Recording the current main revision here would schedule unpromoted code.
        if let (true, Some(promoted)) = (build_due, tip.as_deref()) {
            // A divergent upstream ref is data for the release recovery lane.
            // It cannot queue a build as an already promoted historical candidate.
            let ancestry = self.delivery.release_ancestor(project, promoted, commit);
            self.store
                .observe_release_head(project, repository, promoted, matches!(ancestry, Ok(true)))
                .map_err(provider_message)?;
            ancestry.map_err(|e| e.to_string())?;
        }
        if !build_due {
            return Ok(());
        }
        if let Some(target) = self
            .store
            .next_release_ref(project, repository)
            .map_err(provider_message)?
        {
            let attempt = ReleaseRefAttempt {
                project,
                repository,
                commit: &target.commit,
                tree: &target.tree,
                previous: tip.as_deref(),
                token: uuid::Uuid::new_v4(),
            };
            if self
                .store
                .claim_release_ref(&attempt)
                .map_err(provider_message)?
            {
                let (outcome, actual) = self.delivery.advance_release_ref(&attempt);
                if !self
                    .store
                    .finish_release_ref(&attempt, actual.as_deref(), outcome)
                    .map_err(provider_message)?
                {
                    return Err("release source writer lost its settlement lease".into());
                }
                if !matches!(
                    outcome,
                    ReleaseRefOutcome::Accepted | ReleaseRefOutcome::Included
                ) {
                    return Err(format!("release source promotion: {}", outcome.as_str()));
                }
            }
        }
        Ok(())
    }
}
