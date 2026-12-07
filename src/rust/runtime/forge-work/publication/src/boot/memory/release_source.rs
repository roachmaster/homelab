//! In-memory storage of scoped release writers and their exact finish responses.
use super::FakeStore;
use crate::publication::delivery_stores::{ReleaseRefAttempt, ReleaseRefOutcome, ReleaseRefTarget};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Default, Debug)]
pub(super) struct SourcePromotions {
    observed_repositories: BTreeSet<(String, String)>,
    grants: BTreeSet<(String, String)>,
    attempts: BTreeMap<Uuid, Vec<Attempt>>,
}

#[derive(Debug)]
struct Attempt {
    token: Uuid,
    observed: Option<String>,
    outcome: Option<ReleaseRefOutcome>,
}

impl SourcePromotions {
    fn retryable(&self, id: &Uuid) -> bool {
        self.attempts.get(id).is_none_or(|history| {
            let Some(last) = history.last() else {
                return true;
            };
            matches!(
                last.outcome,
                Some(
                    ReleaseRefOutcome::DifferentRef
                        | ReleaseRefOutcome::RemoteUnavailable
                        | ReleaseRefOutcome::PreflightUnavailable
                )
            ) && history
                .iter()
                .filter(|a| a.outcome != Some(ReleaseRefOutcome::PreflightUnavailable))
                .count()
                < 3
        })
    }
}

impl FakeStore {
    pub fn enable_release_source(&self, project: &str, repository: &str) {
        self.state
            .lock()
            .unwrap()
            .source
            .grants
            .insert((project.into(), repository.into()));
    }
    pub fn release_source_results(
        &self,
        id: Uuid,
    ) -> Vec<(Option<ReleaseRefOutcome>, Option<String>)> {
        self.state
            .lock()
            .unwrap()
            .source
            .attempts
            .get(&id)
            .into_iter()
            .flatten()
            .map(|a| (a.outcome, a.observed.clone()))
            .collect()
    }

    pub(super) fn observe_source(
        &self,
        project: &str,
        repository: &str,
        promoted: &str,
        on_main: bool,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        state
            .source
            .observed_repositories
            .insert((project.into(), repository.into()));
        if !on_main {
            return false;
        }
        let id = state
            .release_candidates
            .iter()
            .find(|(_, c)| {
                c["project"] == project && c["repository"] == repository && c["commit"] == promoted
            })
            .map(|(id, _)| *id);
        if let Some(id) = id {
            state
                .promoted_builds
                .entry(id)
                .or_insert_with(|| promoted.to_owned());
        }
        id.is_some()
    }
    pub(super) fn next_source(&self, project: &str, repo: &str) -> Option<ReleaseRefTarget> {
        let state = self.state.lock().unwrap();
        if !state.source.grants.contains(&(project.into(), repo.into())) {
            return None;
        }
        state.release_candidates.iter().find_map(|(id, c)| {
            if c["project"] != project
                || c["repository"] != repo
                || state.promoted_builds.contains_key(id)
                || !state.source.retryable(id)
            {
                return None;
            }
            Some(ReleaseRefTarget {
                commit: c["commit"].as_str()?.into(),
                tree: c["tree"].as_str()?.into(),
            })
        })
    }

    pub(super) fn claim_source(&self, a: &ReleaseRefAttempt<'_>) -> bool {
        let mut state = self.state.lock().unwrap();
        if !state
            .source
            .grants
            .contains(&(a.project.into(), a.repository.into()))
        {
            return false;
        }
        if a.previous.is_none()
            && state
                .source
                .observed_repositories
                .contains(&(a.project.into(), a.repository.into()))
        {
            return false;
        }
        let mut picked = None;
        for (id, c) in &state.release_candidates {
            if c["project"] != a.project || c["repository"] != a.repository {
                continue;
            }
            if state
                .source
                .attempts
                .get(id)
                .is_some_and(|h| h.iter().any(|t| t.outcome.is_none()))
            {
                return false;
            }
            if c["commit"] == a.commit
                && c["tree"] == a.tree
                && !state.promoted_builds.contains_key(id)
                && state.source.retryable(id)
            {
                picked = Some(*id)
            }
        }
        let Some(id) = picked else { return false };
        state.source.attempts.entry(id).or_default().push(Attempt {
            token: a.token,
            observed: None,
            outcome: None,
        });
        true
    }

    pub(super) fn finish_source(
        &self,
        a: &ReleaseRefAttempt<'_>,
        actual: Option<&str>,
        result: ReleaseRefOutcome,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(id) = state.release_candidates.iter().find_map(|(id, c)| {
            (c["project"] == a.project
                && c["repository"] == a.repository
                && c["commit"] == a.commit
                && c["tree"] == a.tree)
                .then_some(*id)
        }) else {
            return false;
        };
        let Some(saved) = state
            .source
            .attempts
            .get_mut(&id)
            .and_then(|h| h.iter_mut().find(|t| t.token == a.token))
        else {
            return false;
        };
        if let Some(prior) = saved.outcome {
            return prior == result && saved.observed.as_deref() == actual;
        }
        if result == ReleaseRefOutcome::Accepted && actual != Some(a.commit) {
            return false;
        }
        saved.outcome = Some(result);
        saved.observed = actual.map(str::to_owned);
        if result == ReleaseRefOutcome::Accepted {
            state.promoted_builds.insert(id, a.commit.into());
        }
        true
    }
}
