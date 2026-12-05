//! Reconcile the observed release ref against admitted candidates before scheduling a build.
use super::{provider_message, SourceObserver};
use crate::delivery_stores::ObservedReleaseCandidate;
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
            .release_baseline(project, commit)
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
        if let (true, Some(promoted)) = (build_due, tip) {
            self.store
                .observe_promoted_build(project, repository, &promoted)
                .map_err(provider_message)?;
        }
        Ok(())
    }
}
