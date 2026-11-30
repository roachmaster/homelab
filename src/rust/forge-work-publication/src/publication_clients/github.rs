use crate::publication_config::PublicationConfig;
use forge_work_worker::review_ports::{ReviewError, SnapshotPort};
use serde_json::{json, Value};

use super::snapshot::*;
use super::*;

/// urlencode for the PR queries (urllib.parse.urlencode with
/// quote_plus: alphanumerics and _.-~ stay, space becomes +,
/// everything else percent-encodes).
pub(super) fn urlencode(params: &[(&str, String)]) -> String {
    let encode = |text: &str| -> String {
        let mut out = String::new();
        for byte in text.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                    out.push(byte as char)
                }
                b' ' => out.push('+'),
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
        out
    };
    params
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// GitHubPullRequestClient: the gh-api-backed PR surface.
pub struct GitHubPullRequestClient {
    pub(super) config: PublicationConfig,
    pub(super) execute: Box<dyn CommandExecutor>,
}

impl GitHubPullRequestClient {
    pub fn new(
        config: PublicationConfig,
        execute: Box<dyn CommandExecutor>,
    ) -> GitHubPullRequestClient {
        GitHubPullRequestClient { config, execute }
    }

    pub(crate) fn api(
        &mut self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
    ) -> PublicationResult<Value> {
        let mut argv: Vec<String> = [
            "/usr/bin/gh",
            "api",
            "--hostname",
            "github.com",
            "--method",
            method,
            "--header",
            "Accept: application/vnd.github+json",
            path,
        ]
        .iter()
        .map(|part| part.to_string())
        .collect();
        let data = match payload {
            Some(payload) => {
                argv.push("--input".to_string());
                argv.push("-".to_string());
                Some(
                    serde_json::to_vec(payload)
                        .map_err(|_| PublicationError::new("invalid_pull_request_response"))?,
                )
            }
            None => None,
        };
        let raw = self.execute.execute(
            &argv,
            &parent_environment(&self.config),
            None,
            data.as_deref(),
            60.0,
        )?;
        let text = std::str::from_utf8(&raw)
            .map_err(|_| PublicationError::new("invalid_pull_request_response"))?;
        crate::strict_json::strict_parse(text.as_bytes())
            .map_err(|_| PublicationError::new("invalid_pull_request_response"))
    }

    pub(crate) fn validated(
        &self,
        job: &Value,
        head: &str,
        value: &Value,
    ) -> PublicationResult<String> {
        let repository = self
            .config
            .repositories
            .get(text_of(job, "project_alias"))
            .cloned()
            .unwrap_or_default();
        let branch = branch_name(job, Some(&self.config))?;
        let number = value.get("number").and_then(Value::as_i64);
        let valid = (|| -> Option<bool> {
            let number = number?;
            if number <= 0 {
                return Some(false);
            }
            let head_ref = value.get("head")?.get("ref")?.as_str()?;
            let head_sha = value.get("head")?.get("sha")?.as_str()?;
            let head_repo = value.get("head")?.get("repo")?.get("full_name")?.as_str()?;
            let base_ref = value.get("base")?.get("ref")?.as_str()?;
            let base_repo = value.get("base")?.get("repo")?.get("full_name")?.as_str()?;
            let url = value.get("html_url")?.as_str()?;
            Some(
                head_ref == branch
                    && head_sha == head
                    && head_repo == repository
                    && base_ref == "main"
                    && base_repo == repository
                    && url == format!("https://github.com/{repository}/pull/{number}"),
            )
        })()
        .unwrap_or(false);
        if !valid {
            return Err(PublicationError::new("pull_request_identity_changed"));
        }
        Ok(value
            .get("html_url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    pub fn list_open(&mut self, job: &Value) -> PublicationResult<Vec<Value>> {
        let repository = self
            .config
            .repositories
            .get(text_of(job, "project_alias"))
            .cloned()
            .unwrap_or_default();
        let branch = branch_name(job, Some(&self.config))?;
        let owner = repository.split('/').next().unwrap_or_default();
        let query = urlencode(&[
            ("state", "open".to_string()),
            ("head", format!("{owner}:{branch}")),
            ("base", "main".to_string()),
            ("per_page", "100".to_string()),
        ]);
        let values = self.api("GET", &format!("repos/{repository}/pulls?{query}"), None)?;
        match values {
            Value::Array(values) => Ok(values),
            _ => Err(PublicationError::new("invalid_pull_request_response")),
        }
    }

    pub fn find(
        &mut self,
        job: &Value,
        head: &str,
        expected_pr_url: Option<&str>,
    ) -> PublicationResult<Option<String>> {
        let repository = self
            .config
            .repositories
            .get(text_of(job, "project_alias"))
            .cloned()
            .unwrap_or_default();
        let branch = branch_name(job, Some(&self.config))?;
        let persistent = self.config.branch_policy
            == forge_work_worker::agent_branch::PERSISTENT_BRANCH_POLICY
            && (!text_of(job, "agent_profile").is_empty()
                || !text_of(job, "branch_name").is_empty()
                || expected_pr_url.is_some())
            && !branch.starts_with("forge/task-");
        let owner = repository.split('/').next().unwrap_or_default();
        if persistent {
            let mut listing_job = job.clone();
            listing_job["branch_name"] = json!(branch);
            let open_prs = self.list_open(&listing_job)?;
            if open_prs.len() > 1 {
                return Err(PublicationError::new("pull_request_identity_changed"));
            }
            if open_prs.len() == 1 {
                if let Some(expected) = expected_pr_url {
                    if open_prs[0].get("html_url").and_then(Value::as_str) != Some(expected) {
                        return Err(PublicationError::new("pull_request_identity_changed"));
                    }
                }
                return Ok(Some(self.validated(job, head, &open_prs[0])?));
            }
            if let Some(expected) = expected_pr_url {
                // Lost-ACK reconciliation for a recorded PR
                // that may have already been merged/closed.
                let query = urlencode(&[
                    ("state", "all".to_string()),
                    ("head", format!("{owner}:{branch}")),
                    ("base", "main".to_string()),
                    ("per_page", "100".to_string()),
                ]);
                let values = self.api("GET", &format!("repos/{repository}/pulls?{query}"), None)?;
                let values = match values {
                    Value::Array(values) => values,
                    _ => return Err(PublicationError::new("invalid_pull_request_response")),
                };
                let matches: Vec<&Value> = values
                    .iter()
                    .filter(|row| {
                        row.get("html_url").and_then(Value::as_str) == Some(expected)
                            && row
                                .get("head")
                                .and_then(|head| head.get("sha"))
                                .and_then(Value::as_str)
                                == Some(head)
                    })
                    .collect();
                if matches.len() == 1 {
                    return Ok(Some(self.validated(job, head, matches[0])?));
                }
            }
            return Ok(None);
        }
        let query = urlencode(&[
            ("state", "all".to_string()),
            ("head", format!("{owner}:{branch}")),
            ("base", "main".to_string()),
            ("per_page", "100".to_string()),
        ]);
        let values = self.api("GET", &format!("repos/{repository}/pulls?{query}"), None)?;
        let values = match values {
            Value::Array(values) => values,
            _ => return Err(PublicationError::new("pull_request_identity_changed")),
        };
        if values.len() > 1 {
            return Err(PublicationError::new("pull_request_identity_changed"));
        }
        match values.first() {
            Some(value) => Ok(Some(self.validated(job, head, value)?)),
            None => Ok(None),
        }
    }

    pub fn create(&mut self, job: &Value, head: &str) -> PublicationResult<String> {
        let repository = self
            .config
            .repositories
            .get(text_of(job, "project_alias"))
            .cloned()
            .unwrap_or_default();
        let task_id = uuid(job.get("task_id"))?;
        let payload = json!({
            "title": format!("Forge implementation {task_id}"),
            "head": branch_name(job, Some(&self.config))?,
            "base": "main",
            "draft": true,
            "maintainer_can_modify": false,
            "body": format!(
                "Implements the approved Forge plan.\n\nTask: {task_id}\nWorkspace digest: `{}`\n\nThe configured isolated publication checks passed for commit `{head}`.\nReview this PR before merging; Forge does not merge or push main.",
                text_of(job, "workspace_digest")
            ),
        });
        let value = self.api("POST", &format!("repos/{repository}/pulls"), Some(&payload))?;
        self.validated(job, head, &value)
    }
}

/// Host adapter: the coding worker's WorkspaceProvider behind the
/// snapshot workspace surface. Its inspect path verifies the same
/// durable workspace metadata Python's shared provider verifies;
/// the publication job supplies the recovery-lease identity fields
/// it reads (task, project, base revision, attempt). The provider
/// is not Send (its git port is a plain trait object), so it lives
/// in a thread-local: the publication worker is single-threaded,
/// exactly as in Python, and the provider's lock map stays on the
/// thread that runs the worker.
pub struct CodingWorkspacesAdapter {
    pub config: forge_work_worker::config::WorkerConfig,
}

thread_local! {
    static CODING_WORKSPACES: std::cell::RefCell<
        Option<forge_work_worker::workspace_provider::WorkspaceProvider>,
    > = const { std::cell::RefCell::new(None) };
}

impl CodingWorkspacesAdapter {
    pub fn new(config: forge_work_worker::config::WorkerConfig) -> CodingWorkspacesAdapter {
        CodingWorkspacesAdapter { config }
    }

    pub(super) fn with_provider<R>(
        &self,
        action: impl FnOnce(
            &mut forge_work_worker::workspace_provider::WorkspaceProvider,
        ) -> Result<R, ReviewError>,
    ) -> Result<R, ReviewError> {
        CODING_WORKSPACES.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                *slot = Some(
                    forge_work_worker::workspace_provider::WorkspaceProvider::new(
                        self.config.clone(),
                        Box::new(forge_work_worker::ports_runtime::CommandGitRunner::default()),
                        None,
                        None,
                    ),
                );
            }
            action(slot.as_mut().expect("provider installed"))
        })
    }

    /// The factory's workspaces.prepare() step.
    pub fn prepare(&self) -> Result<(), ReviewError> {
        self.with_provider(|provider| {
            use forge_work_worker::ports_runtime::WorkspacePort;
            provider
                .prepare()
                .map_err(|error| ReviewError::other(error.to_string()))
        })
    }
}

impl SnapshotWorkspacesPort for CodingWorkspacesAdapter {
    fn inspect(&mut self, job: &Value) -> Result<InspectedWorkspace, ReviewError> {
        use forge_work_worker::ports_runtime::WorkspacePort;
        let lease = forge_work_worker::types::RecoveryLease {
            owner_id: text_of(job, "owner_id").to_string(),
            task_id: text_of(job, "task_id").to_string(),
            project_alias: text_of(job, "project_alias").to_string(),
            base_revision: text_of(job, "base_revision").to_string(),
            attempt_id: text_of(job, "attempt_id").to_string(),
            worker_id: text_of(job, "worker_id").to_string(),
            incarnation: String::new(),
            unit_name: String::new(),
        };
        let lease = self.with_provider(|provider| {
            provider.inspect(&lease).map_err(|error| match error {
                forge_work_worker::error::WorkerError::WorkspaceBusy(_) => ReviewError::Busy,
                other => ReviewError::other(other.to_string()),
            })
        })?;
        Ok(InspectedWorkspace { lease })
    }
}

/// Shared snapshot provider: Python's factory builds one snapshot
/// provider and passes it to both the publication worker and the
/// review worker.
#[derive(Clone)]
pub struct SharedSnapshots(pub std::sync::Arc<std::sync::Mutex<WorkspaceSnapshotProvider>>);

impl SharedSnapshots {
    pub fn new(provider: WorkspaceSnapshotProvider) -> SharedSnapshots {
        SharedSnapshots(std::sync::Arc::new(std::sync::Mutex::new(provider)))
    }
}

impl SnapshotPort for SharedSnapshots {
    fn create(
        &mut self,
        job: &Value,
    ) -> Result<forge_work_worker::review_ports::ReviewSnapshot, ReviewError> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .create(job)
    }
}
