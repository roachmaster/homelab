//! Advance only the verified release ref through the existing scoped Git executor.
use super::{value_error, TrustedDeliveryPort};
use crate::publication::delivery_stores::{ReleaseRefAttempt, ReleaseRefOutcome};
use crate::publication::trusted_delivery::{sha, DeliveryResult};
use serde_json::{json, Value};

pub(super) const RELEASE_TIP: &str = "query ForgeReleaseTip($owner:String!,$repo:String!){repository(owner:$owner,name:$repo){nameWithOwner ref(qualifiedName:\"refs/heads/release\"){name prefix target{__typename oid}}}}";

impl TrustedDeliveryPort {
    /// Use the same upstream repository identity for both observation and mutation.
    pub(crate) fn release_head(&mut self, alias: &str) -> DeliveryResult<Option<String>> {
        let Some(project) = self.config.projects.get(alias) else {
            return value_error("Unconfigured release project");
        };
        let repository = project.repository.clone();
        let Some((owner, repo)) = repository.split_once('/') else {
            return value_error("Invalid release repository");
        };
        let payload = json!({"query":RELEASE_TIP,"variables":{"owner":owner,"repo":repo}});
        let response = self.github_request("POST", "graphql", Some(&payload))?;
        let observed = &response["data"]["repository"];
        if !response["errors"].is_null() || observed["nameWithOwner"] != repository {
            return value_error("Release repository observation unconfirmed");
        }
        match observed.get("ref") {
            Some(Value::Null) => Ok(None),
            Some(r)
                if r["name"] == "release"
                    && r["prefix"] == "refs/heads/"
                    && r["target"]["__typename"] == "Commit" =>
            {
                Ok(Some(sha(r["target"]["oid"].as_str().unwrap_or_default())?))
            }
            _ => value_error("Invalid upstream release reference"),
        }
    }

    pub(crate) fn advance_release_ref(
        &mut self,
        a: &ReleaseRefAttempt<'_>,
    ) -> (ReleaseRefOutcome, Option<String>) {
        let Some(project) = self.config.projects.get(a.project).cloned() else {
            return (ReleaseRefOutcome::MainChanged, None);
        };
        if project.repository != a.repository || sha(a.commit).is_err() {
            return (ReleaseRefOutcome::MainChanged, None);
        }
        let main = match self.api(a.project, "GET", "git/ref/heads/main", None) {
            Ok(head) if head["ref"] == "refs/heads/main" && head["object"]["type"] == "commit" => {
                match head["object"]["sha"].as_str().and_then(|oid| sha(oid).ok()) {
                    Some(oid) => oid,
                    None => return (ReleaseRefOutcome::PreflightUnavailable, None),
                }
            }
            _ => return (ReleaseRefOutcome::PreflightUnavailable, None),
        };
        if main != a.commit {
            match self.release_ancestor(a.project, a.commit, &main) {
                Ok(true) => (),
                Ok(false) => return (ReleaseRefOutcome::MainChanged, None),
                Err(_) => return (ReleaseRefOutcome::PreflightUnavailable, None),
            }
        }
        if let Some(before) = a.previous {
            if before == a.commit {
                return (ReleaseRefOutcome::Accepted, Some(before.into()));
            }
            // A lease alone allows non-fast-forward updates. Only issue it for a
            // proven ancestor. An already-included candidate needs no write.
            match self.release_ancestor(a.project, before, a.commit) {
                Ok(true) => (),
                Ok(false) => return self.classify_release_readback(a, Some(before.into()), &main),
                Err(_) => return (ReleaseRefOutcome::PreflightUnavailable, Some(before.into())),
            }
        }
        // Upstream atomically compares the old OID and enforces fast-forward, or
        // creates an absent branch. Neither request can rewrite release history.
        // Even a rejected or lost acknowledgment must be reconciled at the ref.
        let mut issued = false;
        let submission = crate::publication::publication_clients::main_ref::advance_release(
            &project.repository,
            a.previous,
            a.commit,
            |method, path, payload| {
                issued |= method == "POST";
                self.github_request(method, path, payload)
            },
        );
        if submission.is_err() && !issued {
            return (
                ReleaseRefOutcome::PreflightUnavailable,
                a.previous.map(str::to_owned),
            );
        }
        match self.release_head(a.project) {
            Ok(tip) => self.classify_release_readback(a, tip, &main),
            Err(_) => (ReleaseRefOutcome::RemoteUnavailable, None),
        }
    }

    fn classify_release_readback(
        &mut self,
        a: &ReleaseRefAttempt<'_>,
        tip: Option<String>,
        main: &str,
    ) -> (ReleaseRefOutcome, Option<String>) {
        let outcome = match tip.as_deref() {
            Some(oid) if oid == a.commit => ReleaseRefOutcome::Accepted,
            Some(oid) => match self.release_ancestor(a.project, a.commit, oid) {
                Ok(true) => match self.release_ancestor(a.project, oid, main) {
                    Ok(true) => ReleaseRefOutcome::Included,
                    Ok(false) => ReleaseRefOutcome::DifferentRef,
                    Err(_) => ReleaseRefOutcome::RemoteUnavailable,
                },
                Ok(false) => ReleaseRefOutcome::DifferentRef,
                Err(_) => ReleaseRefOutcome::RemoteUnavailable,
            },
            None => ReleaseRefOutcome::DifferentRef,
        };
        (outcome, tip)
    }
}
