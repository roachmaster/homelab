use serde_json::{json, Value};
use std::path::Path;

use super::super::git_repo::*;
use super::super::snapshot::*;
use super::super::*;

impl GitRepositoryProvider {
    pub fn verify(&mut self, repository: &Path, expected: &str) -> PublicationResult<()> {
        let head = self.git_text(Some(repository), &["rev-parse", "HEAD"], false, 60.0)?;
        let status = self.git(
            Some(repository),
            &["status", "--porcelain", "--untracked-files=all"],
            false,
            60.0,
        )?;
        if head != expected || !status.is_empty() {
            return Err(PublicationError::new("verified_source_changed"));
        }
        Ok(())
    }

    pub fn remote_head(&mut self, job: &Value) -> ProviderResult<Option<String>> {
        let branch = branch_name(job, Some(&self.config))?;
        let remote = self.remote_url(text_of(job, "project_alias"));
        let raw = self.git(
            None,
            &[
                "ls-remote",
                "--heads",
                "--",
                &remote,
                &format!("refs/heads/{branch}"),
            ],
            true,
            60.0,
        )?;
        let text = String::from_utf8_lossy(&raw).trim().to_string();
        if text.is_empty() {
            return Ok(None);
        }
        let values: Vec<&str> = text.split_whitespace().collect();
        if values.len() != 2 || !is_sha(values[0]) || values[1] != format!("refs/heads/{branch}") {
            return Err(PublicationError::new("remote_branch_identity_changed").into());
        }
        Ok(Some(values[0].to_string()))
    }

    pub fn push(
        &mut self,
        job: &Value,
        repository: &Path,
        head: &str,
        expected_remote_head: Option<&str>,
        reservation: Option<&Value>,
        pull_requests: Option<&mut dyn PublicationPullRequestsPort>,
    ) -> ProviderResult<()> {
        self.verify(repository, head)?;
        let branch = branch_name(job, Some(&self.config))?;
        let remote = self.remote_url(text_of(job, "project_alias"));
        if let Some(reservation) = reservation {
            if let Some(provider) = &mut self.branch_provider {
                provider.verify_owner(reservation)?;
            }
            if let Some(pull_requests) = pull_requests {
                let mut listing_job = job.clone();
                listing_job["branch_name"] = json!(branch);
                let open_prs = pull_requests.list_open(&listing_job)?;
                let active = reservation
                    .get("active_pr_url")
                    .and_then(Value::as_str)
                    .map(|text| text.to_string());
                match active {
                    None => {
                        if !open_prs.is_empty() {
                            return Err(PublicationError::new("branch_open_pr_conflict").into());
                        }
                    }
                    Some(active) => {
                        if open_prs.len() != 1
                            || open_prs[0].get("html_url").and_then(Value::as_str)
                                != Some(active.as_str())
                        {
                            return Err(PublicationError::new("branch_open_pr_conflict").into());
                        }
                    }
                }
            }
            let lease_expected = expected_remote_head.unwrap_or("");
            let lease_arg = format!("--force-with-lease=refs/heads/{branch}:{lease_expected}");
            self.git(
                Some(repository),
                &[
                    "push",
                    "--quiet",
                    &lease_arg,
                    "--",
                    &remote,
                    &format!("{head}:refs/heads/{branch}"),
                ],
                true,
                120.0,
            )?;
            return Ok(());
        }
        self.git(
            Some(repository),
            &[
                "push",
                "--quiet",
                "--",
                &remote,
                &format!("{head}:refs/heads/{branch}"),
            ],
            true,
            120.0,
        )?;
        Ok(())
    }
}
