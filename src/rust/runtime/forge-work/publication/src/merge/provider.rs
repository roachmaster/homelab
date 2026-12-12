use std::path::PathBuf;

use serde_json::{json, Value};

use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_ports::HostedChecksPort;

use crate::publication::delivery_stores::RequireLease;
use crate::publication::publication_clients::{
    uuid, GitHubPullRequestClient, GitRepositoryProvider, ProviderError, PublicationError,
};
use crate::publication::publication_config::PublicationConfig;

use super::identity::{merge_sha, review_failure, sha};
use super::ports::MergeProviderPort;

/// Source-selected provider; REST writes respect repository
/// protections.
pub struct GitHubExactTreeMergeProvider {
    pub config: PublicationConfig,
    pub client: GitHubPullRequestClient,
    pub git: GitRepositoryProvider,
    pub candidates: ReviewedCandidateProvider,
    pub hosted: Box<dyn HostedChecksPort>,
    pub require_clear_main: Option<Box<dyn Fn(&Value) -> Result<(), PublicationError> + Send>>,
    pub now: Box<dyn Fn() -> String + Send>,
}

impl GitHubExactTreeMergeProvider {
    fn prefix(&self, job: &Value) -> Result<String, PublicationError> {
        let alias = job["project_alias"].as_str().unwrap_or_default();
        self.config
            .repositories
            .get(alias)
            .map(|repository| format!("repos/{repository}"))
            .ok_or_else(|| PublicationError::Code("invalid_merge_project".to_string()))
    }

    fn main(&mut self, job: &Value) -> Result<String, PublicationError> {
        let value = self.client.api(
            "GET",
            &format!("{}/git/ref/heads/main", self.prefix(job)?),
            None,
        )?;
        let valid = value["ref"].as_str() == Some("refs/heads/main")
            && value["object"]["type"].as_str() == Some("commit");
        if !valid {
            return Err(PublicationError::Code("invalid_merge_main".to_string()));
        }
        sha(&value["object"]["sha"])
    }

    fn pr(&mut self, job: &Value) -> Result<Value, PublicationError> {
        let repository = self
            .config
            .repositories
            .get(job["project_alias"].as_str().unwrap_or_default())
            .cloned()
            .unwrap_or_default();
        let prefix = format!("https://github.com/{repository}/pull/");
        let url = job
            .get("pr_url")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        let number = url.strip_prefix(&prefix).unwrap_or_default();
        if number.is_empty()
            || !number.bytes().all(|byte| byte.is_ascii_digit())
            || number.parse::<i64>().unwrap_or(0) < 1
            || number.parse::<i64>().unwrap_or(0).to_string() != number
        {
            return Err(PublicationError::Code(
                "invalid_merge_pull_request".to_string(),
            ));
        }
        let value = self.client.api(
            "GET",
            &format!("{}/pulls/{number}", self.prefix(job)?),
            None,
        )?;
        self.client.validated(
            job,
            job["candidate_commit"].as_str().unwrap_or_default(),
            &value,
        )?;
        if value.get("state").and_then(|state| state.as_str()) != Some("open")
            || !value
                .get("merged_at")
                .map(|merged| merged.is_null())
                .unwrap_or(false)
        {
            return Err(PublicationError::Code(
                "merge_pull_request_changed".to_string(),
            ));
        }
        Ok(value)
    }

    fn checks(&mut self, job: &Value) -> Result<(), PublicationError> {
        let required = job
            .get("required_hosted_checks")
            .and_then(|value| value.as_array());
        let configured: std::collections::BTreeSet<&str> = self
            .config
            .required_hosted_checks
            .iter()
            .map(|row| row[2].as_str())
            .collect();
        let valid = match required {
            Some(rows) => {
                let names: Vec<&str> = rows.iter().filter_map(|row| row.as_str()).collect();
                let name_set: std::collections::BTreeSet<&str> = names.iter().copied().collect();
                names.len() == rows.len() && name_set == configured && names.len() == name_set.len()
            }
            None => false,
        };
        if !valid
            || self
                .hosted
                .observe(job)
                .map_err(|error| PublicationError::new(&error.to_string()))?
                .status
                != "passed"
        {
            return Err(PublicationError::Code(
                "merge_hosted_checks_not_green".to_string(),
            ));
        }
        Ok(())
    }

    fn candidate(&mut self, job: &Value) -> Result<(PathBuf, String, String), PublicationError> {
        let manifest = self
            .candidates
            .read(job["review_id"].as_str().unwrap_or_default())
            .map_err(review_failure)?;
        if manifest["task_id"] != job["task_id"] {
            return Err(PublicationError::Code(
                "merge_review_identity_changed".to_string(),
            ));
        }
        let mut acquire_job = job.clone();
        acquire_job["attempt_id"] = manifest["attempt_id"].clone();
        acquire_job["workspace_digest"] = manifest["workspace_digest"].clone();
        let (repository, head) = self
            .candidates
            .acquire(&acquire_job)
            .map_err(review_failure)?;
        let tree = sha(&Value::String(self.git.git_text(
            Some(&repository),
            &["rev-parse", &format!("{head}^{{tree}}")],
            false,
            60.0,
        )?))?;
        let commit = self.client.api(
            "GET",
            &format!("{}/git/commits/{head}", self.prefix(job)?),
            None,
        )?;
        if commit["sha"].as_str() != Some(head.as_str())
            || commit["tree"]["sha"].as_str() != Some(tree.as_str())
        {
            return Err(PublicationError::Code(
                "merge_remote_candidate_changed".to_string(),
            ));
        }
        Ok((repository, head, tree))
    }
}

impl MergeProviderPort for GitHubExactTreeMergeProvider {
    fn prepare(&mut self, job: &Value) -> Result<Value, ProviderError> {
        if let Some(check) = &self.require_clear_main {
            check(job)?;
        }
        // Read and freeze the exact approved source; no remote
        // mutation.
        self.pr(job)?;
        self.checks(job)?;
        let (repository, head, tree) = self.candidate(job)?;
        let main = self.main(job)?;
        // An ancestor's objects must already be in the exact
        // candidate clone. Avoid downloading a potentially
        // huge comparison patch.
        self.git
            .git_text(
                Some(&repository),
                &["merge-base", "--is-ancestor", &main, &head],
                false,
                60.0,
            )
            .map_err(|_| {
                ProviderError::Publication(PublicationError::Code(
                    "merge_main_requires_reverification".to_string(),
                ))
            })?;
        let date = (self.now)();
        let identity = json!({
            "name": self.config.commit_name,
            "email": self.config.commit_email,
            "date": date,
        });
        let workflow_id = uuid(Some(&job["workflow_id"]))?;
        let payload = json!({
            "tree": tree,
            "parents": [main, head],
            "message": format!("Merge verified Forge workflow {workflow_id}\n"),
            "author": identity,
            "committer": identity,
        });
        let merge_commit = merge_sha(&payload)?;
        Ok(json!({
            "version": 1,
            "merge_id": uuid(Some(&job["merge_id"]))?,
            "workflow_id": workflow_id,
            "task_id": uuid(Some(&job["task_id"]))?,
            "repository": self.config.repositories.get(job["project_alias"].as_str().unwrap_or_default()).cloned().unwrap_or_default(),
            "pr_url": job["pr_url"],
            "candidate_commit": head,
            "candidate_tree": tree,
            "expected_main": main,
            "merge_commit": merge_commit,
            "review_id": uuid(Some(&job["review_id"]))?,
            "gate_manifest_sha256": job["gate_manifest_sha256"],
            "commit_payload": payload,
        }))
    }

    fn validate_intent(&self, job: &Value, intent: &Value) -> Result<Value, ProviderError> {
        let changed = || {
            ProviderError::Publication(PublicationError::Code("merge_intent_changed".to_string()))
        };
        let object = intent.as_object().ok_or_else(changed)?;
        let keys: std::collections::BTreeSet<&str> =
            object.keys().map(|key| key.as_str()).collect();
        let expected_keys: std::collections::BTreeSet<&str> = [
            "version",
            "merge_id",
            "workflow_id",
            "task_id",
            "repository",
            "pr_url",
            "candidate_commit",
            "candidate_tree",
            "expected_main",
            "merge_commit",
            "review_id",
            "gate_manifest_sha256",
            "commit_payload",
        ]
        .into_iter()
        .collect();
        if keys != expected_keys
            || intent["version"].as_i64() != Some(1)
            || intent["merge_id"] != job["merge_id"]
            || intent["workflow_id"] != job["workflow_id"]
            || intent["task_id"] != job["task_id"]
            || intent["pr_url"] != job["pr_url"]
            || intent["candidate_commit"] != job["candidate_commit"]
            || intent["review_id"] != job["review_id"]
            || intent["gate_manifest_sha256"] != job["gate_manifest_sha256"]
            || intent["repository"].as_str()
                != self
                    .config
                    .repositories
                    .get(job["project_alias"].as_str().unwrap_or_default())
                    .map(|repository| repository.as_str())
        {
            return Err(changed());
        }
        for name in ["candidate_tree", "expected_main", "merge_commit"] {
            sha(&intent[name]).map_err(|_| changed())?;
        }
        let payload = &intent["commit_payload"];
        let payload_keys: std::collections::BTreeSet<&str> = payload
            .as_object()
            .map(|object| object.keys().map(|key| key.as_str()).collect())
            .unwrap_or_default();
        let author_keys: std::collections::BTreeSet<&str> = payload["author"]
            .as_object()
            .map(|object| object.keys().map(|key| key.as_str()).collect())
            .unwrap_or_default();
        let valid = payload_keys
            == ["tree", "parents", "message", "author", "committer"]
                .into_iter()
                .collect()
            && payload["tree"] == intent["candidate_tree"]
            && payload["parents"] == json!([intent["expected_main"], intent["candidate_commit"]])
            && payload["message"].as_str()
                == Some(&format!(
                    "Merge verified Forge workflow {}\n",
                    job["workflow_id"].as_str().unwrap_or_default()
                ))
            && payload["author"] == payload["committer"]
            && author_keys == ["name", "email", "date"].into_iter().collect()
            && payload["author"]["date"]
                .as_str()
                .map(|date| date.ends_with('Z'))
                .unwrap_or(false)
            && payload["author"]["name"].as_str() == Some(self.config.commit_name.as_str())
            && payload["author"]["email"].as_str() == Some(self.config.commit_email.as_str())
            && merge_sha(payload)
                .map(|digest| digest == intent["merge_commit"].as_str().unwrap_or_default())
                .unwrap_or(false);
        if !valid {
            return Err(changed());
        }
        Ok(intent.clone())
    }

    fn apply(
        &mut self,
        job: &Value,
        intent: &Value,
        require_lease: RequireLease,
    ) -> Result<(), ProviderError> {
        self.validate_intent(job, intent)?;
        require_lease()?;
        self.pr(job)?;
        self.checks(job)?;
        if self.candidate(job)?.2 != intent["candidate_tree"].as_str().unwrap_or_default() {
            return Err(ProviderError::Publication(PublicationError::Code(
                "merge_intent_source_changed".to_string(),
            )));
        }
        if self.main(job)? != intent["expected_main"].as_str().unwrap_or_default() {
            return Err(ProviderError::Publication(PublicationError::Code(
                "merge_main_requires_reverification".to_string(),
            )));
        }
        require_lease()?;
        let value = self.client.api(
            "POST",
            &format!("{}/git/commits", self.prefix(job)?),
            Some(&intent["commit_payload"]),
        )?;
        let parents = value["parents"].as_array().and_then(|rows| {
            rows.iter()
                .map(|row| row["sha"].as_str())
                .collect::<Option<Vec<_>>>()
        });
        let expected_parents: Vec<&str> = intent["commit_payload"]["parents"]
            .as_array()
            .map(|rows| rows.iter().filter_map(|row| row.as_str()).collect())
            .unwrap_or_default();
        if value["sha"].as_str() != intent["merge_commit"].as_str()
            || value["tree"]["sha"].as_str() != intent["candidate_tree"].as_str()
            || parents.as_deref() != Some(expected_parents.as_slice())
        {
            return Err(ProviderError::Publication(PublicationError::Code(
                "merge_commit_response_changed".to_string(),
            )));
        }
        require_lease()?;
        let repository =
            &self.config.repositories[job["project_alias"].as_str().unwrap_or_default()];
        crate::publication::publication_clients::main_ref::update(
            repository,
            intent["expected_main"].as_str().unwrap_or_default(),
            intent["merge_commit"].as_str().unwrap_or_default(),
            |method, path, payload| {
                require_lease()?;
                if let Some(check) = &self.require_clear_main {
                    check(job)?;
                }
                self.client.api(method, path, payload)
            },
        )?;
        if !self.reconcile(job, intent)? {
            return Err(ProviderError::Publication(PublicationError::Code(
                "merge_reference_unconfirmed".to_string(),
            )));
        }
        Ok(())
    }

    fn reconcile(&mut self, job: &Value, intent: &Value) -> Result<bool, ProviderError> {
        self.validate_intent(job, intent)?;
        let main = self.main(job)?;
        if main == intent["merge_commit"].as_str().unwrap_or_default() {
            return Ok(true);
        }
        if main == intent["expected_main"].as_str().unwrap_or_default() {
            return Ok(false);
        }
        let repository = self
            .config
            .repositories
            .get(job["project_alias"].as_str().unwrap_or_default())
            .ok_or_else(|| PublicationError::new("invalid_merge_project"))?;
        let planned = intent["merge_commit"].as_str().unwrap_or_default();
        if !crate::publication::publication_clients::main_ref::object_exists(
            repository,
            planned,
            |payload| self.client.api("POST", "graphql", Some(payload)),
        )? {
            return Ok(false);
        }
        let value = self.client.api(
            "GET",
            &format!(
                "{}/compare/{}...{}",
                self.prefix(job)?,
                intent["merge_commit"].as_str().unwrap_or_default(),
                main
            ),
            None,
        )?;
        let planned = intent["merge_commit"].as_str().unwrap_or_default();
        let base = sha(&value["base_commit"]["sha"])?;
        let common = sha(&value["merge_base_commit"]["sha"])?;
        if base == planned {
            match value["status"].as_str() {
                Some("ahead") if common == planned => return Ok(true),
                Some("behind") if common == main => return Ok(false),
                Some("diverged") if common != planned && common != main => return Ok(false),
                _ => {}
            }
        }
        Err(ProviderError::Publication(PublicationError::new(
            "merge_comparison_unconfirmed",
        )))
    }

    fn main_head(&mut self, job: &Value) -> Result<String, ProviderError> {
        Ok(self.main(job)?)
    }
}
