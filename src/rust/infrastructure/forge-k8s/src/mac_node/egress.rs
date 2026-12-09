//! Stage-0 parity egress tasks (`B6`, `B7`, `B8`):
//! `fetch` -> `bundle` -> `verify` -> `publish` -> `mappings`.

use super::config::{MacNodeConfig, MacRepoEgressConfig};
use crate::error::K8sError;
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_clients::process::{
    EnvPolicy, ProcessOps, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy,
};
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub const MAPPINGS_FILENAME: &str = "mappings.txt";
pub const STAGING_DIRNAME: &str = ".staging";
const GIT_SAFE_PATH: &str = "/usr/bin:/bin:/opt/homebrew/bin";
const DEFAULT_MAX_STDERR: usize = 1024 * 1024;
const DEFAULT_MAX_CONTROL_STDOUT: usize = 2 * 1024 * 1024;

/// One structured row in `mappings.txt` (`<repo> <bundle> <head_sha> <bytes>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleMappingEntry {
    pub repo: String,
    pub bundle: String,
    pub head_sha: String,
    pub bytes: u64,
}

/// Output of `EgressFetchTask`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressFetchOutput {
    pub repo_name: String,
    pub head_sha: String,
}

/// Input to `EgressBundleTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressBundleInput {
    pub repo: MacRepoEgressConfig,
    pub head_sha: String,
    pub staging_token: String,
}

/// Output of `EgressBundleTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressBundleOutput {
    pub repo_name: String,
    pub head_sha: String,
    pub short_sha: String,
    pub bundle_filename: String,
    pub staged_rel_path: PathBuf,
    pub staged_abs_path: PathBuf,
}

/// Input to `EgressVerifyTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressVerifyInput {
    pub staged: EgressBundleOutput,
}

/// Input to `EgressPublishTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressPublishInput {
    pub verified: EgressBundleOutput,
}

/// Input to `EgressMappingsTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressMappingsInput {
    pub entries: Vec<BundleMappingEntry>,
    pub generated_at_rfc3339: String,
    pub staging_token: String,
}

/// Input to `MacEgressRoleTask` for one pod execution (`B4`, `B6`, `B7`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacEgressRoleInput {
    /// Empty means run all configured repositories in `MacNodeConfig`.
    pub requested_repos: Vec<String>,
    pub generated_at_rfc3339: String,
    pub staging_token: String,
}

/// Failure category preserving honest `B5`/`B8` pod status reasons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressStepFailure {
    InvalidSpec(String),
    Fetch { repo: String, detail: String },
    Bundle { repo: String, detail: String },
    Verify { repo: String, detail: String },
    Publish { detail: String },
}

impl EgressStepFailure {
    pub fn k8s_reason(&self) -> &'static str {
        match self {
            Self::InvalidSpec(_) => "InvalidEgressSpec",
            Self::Fetch { .. } => "FetchFailed",
            Self::Bundle { .. } => "BundleFailed",
            Self::Verify { .. } => "VerifyFailed",
            Self::Publish { .. } => "PublishFailed",
        }
    }

    pub fn into_k8s_error(self) -> K8sError {
        match self {
            Self::InvalidSpec(msg) => K8sError::Validation(msg),
            Self::Fetch { repo, detail } => {
                K8sError::Process(format!("fetch failed for `{repo}`: {detail}"))
            }
            Self::Bundle { repo, detail } => {
                K8sError::Process(format!("bundle create failed for `{repo}`: {detail}"))
            }
            Self::Verify { repo, detail } => {
                K8sError::Validation(format!("bundle verify failed for `{repo}`: {detail}"))
            }
            Self::Publish { detail } => K8sError::Io(format!("outbox publish failed: {detail}")),
        }
    }
}

/// Complete outcome of executing the Mac egress role across all target repos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacEgressRoleReport {
    pub updated_repos: Vec<BundleMappingEntry>,
    pub all_mappings: Vec<BundleMappingEntry>,
}

fn cleared_git_env(ssh_command: Option<String>) -> EnvPolicy {
    let mut set = BTreeMap::from([
        ("PATH".to_string(), GIT_SAFE_PATH.to_string()),
        ("LANG".to_string(), "C".to_string()),
        ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
        ("GIT_CONFIG_GLOBAL".to_string(), "/dev/null".to_string()),
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
    ]);
    if let Some(cmd) = ssh_command {
        set.insert("GIT_SSH_COMMAND".to_string(), cmd);
    }
    EnvPolicy::Cleared {
        retain: Vec::new(),
        set,
    }
}

pub(crate) fn build_ssh_command(config: &MacNodeConfig, repo: &MacRepoEgressConfig) -> String {
    let key_path = config.resolved_repo_ssh_deploy_key_path(repo);
    let known_hosts_path = config.resolved_repo_known_hosts_path(repo);
    format!(
        "{} -i {} -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile={}",
        config.ssh_program,
        key_path.display(),
        known_hosts_path.display()
    )
}

fn build_git_process_request(
    git_program: &str,
    repo_dir: &std::path::Path,
    args: &[&str],
    ssh_command: Option<String>,
    timeout_secs: u64,
    max_stdout: usize,
) -> ProcessRequest {
    let repo_dir_str = repo_dir.to_string_lossy().into_owned();
    let mut argv = Vec::with_capacity(args.len() + 6);
    argv.push(git_program.to_string());
    argv.push("-c".to_string());
    argv.push(format!("safe.directory={repo_dir_str}"));
    argv.push("--no-optional-locks".to_string());
    argv.push("-C".to_string());
    argv.push(repo_dir_str);
    argv.extend(args.iter().map(|a| (*a).to_string()));

    ProcessRequest {
        argv,
        cwd: None,
        env: cleared_git_env(ssh_command),
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Capture {
            max_stdout: Some(max_stdout),
            max_stderr: Some(DEFAULT_MAX_STDERR),
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(timeout_secs)),
        teardown: TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        },
        credentials: None,
    }
}

fn check_git_response(resp: ProcessResponse, step: &str) -> Result<Vec<u8>, String> {
    if !resp.cleanup_confirmed {
        return Err(format!("{step}: subprocess group cleanup unconfirmed"));
    }
    if resp.stdout_truncated || resp.stderr_truncated {
        return Err(format!("{step}: git output exceeded capture limit"));
    }
    if !resp.status.success() {
        let stderr = String::from_utf8_lossy(&resp.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&resp.stdout).trim().to_string();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("git exited with {}", resp.status)
        };
        return Err(detail);
    }
    Ok(resp.stdout)
}

fn validate_commit_sha(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.len() != 40
        || !trimmed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!(
            "expected 40-character lowercase hex commit SHA, got `{trimmed}`"
        ));
    }
    Ok(trimmed.to_string())
}

/// Step 1 (`B6` `fetch`): Update local bare mirror refs from GitHub using the repo's
/// explicit Mac-local SSH deploy key (`GIT_SSH_COMMAND` under `EnvPolicy::Cleared`).
pub struct EgressFetchTask {
    config: MacNodeConfig,
    proc: Arc<dyn ProcessOps>,
    host_fs: Arc<dyn FsOps>,
}

impl EgressFetchTask {
    pub fn new(
        config: MacNodeConfig,
        proc: Arc<dyn ProcessOps>,
        host_fs: Arc<dyn FsOps>,
    ) -> Self {
        Self {
            config,
            proc,
            host_fs,
        }
    }
}

impl Task for EgressFetchTask {
    type Input = MacRepoEgressConfig;
    type Output = EgressFetchOutput;
    type Error = K8sError;

    fn run(&self, repo: Self::Input) -> Result<Self::Output, Self::Error> {
        let ssh_deploy_key_path = self.config.resolved_repo_ssh_deploy_key_path(&repo);
        let known_hosts_path = self.config.resolved_repo_known_hosts_path(&repo);
        let mirror_path = self.config.resolved_repo_mirror_path(&repo);

        if !self.host_fs.is_file(ssh_deploy_key_path.clone())? {
            return Err(K8sError::Config(format!(
                "missing Mac-local SSH deploy key for `{}` at `{}`",
                repo.name,
                ssh_deploy_key_path.display()
            )));
        }
        if !self.host_fs.is_file(known_hosts_path.clone())? {
            return Err(K8sError::Config(format!(
                "missing Mac-local SSH known_hosts for `{}` at `{}`",
                repo.name,
                known_hosts_path.display()
            )));
        }
        let ssh_cmd = build_ssh_command(&self.config, &repo);
        let fetch_req = build_git_process_request(
            &self.config.git_program,
            &mirror_path,
            &[
                "fetch",
                "--prune",
                &repo.remote_url,
                "+refs/heads/*:refs/heads/*",
                "+refs/tags/*:refs/tags/*",
            ],
            Some(ssh_cmd),
            self.config.git_timeout_secs,
            DEFAULT_MAX_CONTROL_STDOUT,
        );
        let fetch_resp = self.proc.execute(fetch_req)?;
        check_git_response(fetch_resp, "git fetch")
            .map_err(|msg| EgressStepFailure::Fetch {
                repo: repo.name.clone(),
                detail: msg,
            }.into_k8s_error())?;

        let rev_req = build_git_process_request(
            &self.config.git_program,
            &mirror_path,
            &["rev-parse", "HEAD"],
            None,
            self.config.git_timeout_secs,
            4096,
        );
        let rev_resp = self.proc.execute(rev_req)?;
        let rev_bytes = check_git_response(rev_resp, "git rev-parse HEAD")
            .map_err(|msg| EgressStepFailure::Fetch {
                repo: repo.name.clone(),
                detail: msg,
            }.into_k8s_error())?;
        let head_sha = validate_commit_sha(&String::from_utf8_lossy(&rev_bytes))
            .map_err(|msg| EgressStepFailure::Fetch {
                repo: repo.name.clone(),
                detail: msg,
            }.into_k8s_error())?;

        Ok(EgressFetchOutput {
            repo_name: repo.name,
            head_sha,
        })
    }
}

/// Step 2 (`B6`/`B7` `bundle`): Stream `git bundle create --version=2 - --all` and write
/// the pack bytes under `.staging/` inside the rooted outbox filesystem `IoClient`.
pub struct EgressBundleTask {
    config: MacNodeConfig,
    proc: Arc<dyn ProcessOps>,
    outbox_fs: Arc<dyn FsOps>,
}

impl EgressBundleTask {
    pub fn new(
        config: MacNodeConfig,
        proc: Arc<dyn ProcessOps>,
        outbox_fs: Arc<dyn FsOps>,
    ) -> Self {
        Self {
            config,
            proc,
            outbox_fs,
        }
    }
}

impl Task for EgressBundleTask {
    type Input = EgressBundleInput;
    type Output = EgressBundleOutput;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        let head_sha = validate_commit_sha(&input.head_sha).map_err(K8sError::Validation)?;
        let short_sha = head_sha[..8].to_string();
        let bundle_filename = format!("{}-{short_sha}.bundle", input.repo.name);
        let token: String = input
            .staging_token
            .bytes()
            .filter(|b| b.is_ascii_alphanumeric() || *b == b'-')
            .map(char::from)
            .collect();
        let safe_token = if token.is_empty() {
            "stage".to_string()
        } else {
            token
        };
        let staged_name = format!("{}-{short_sha}-{safe_token}.bundle.part", input.repo.name);
        let staged_rel_path = PathBuf::from(STAGING_DIRNAME).join(staged_name);
        let staged_abs_path = self.config.resolved_outbox_dir().join(&staged_rel_path);
        let mirror_path = self.config.resolved_repo_mirror_path(&input.repo);

        let bundle_req = build_git_process_request(
            &self.config.git_program,
            &mirror_path,
            &[
                "--no-replace-objects",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "pack.threads=1",
                "bundle",
                "create",
                "--version=2",
                "-",
                "--all",
            ],
            None,
            self.config.git_timeout_secs,
            self.config.max_bundle_bytes,
        );
        let bundle_resp = self.proc.execute(bundle_req)?;
        let pack_bytes = check_git_response(bundle_resp, "git bundle create").map_err(|msg| {
            EgressStepFailure::Bundle {
                repo: input.repo.name.clone(),
                detail: msg,
            }
            .into_k8s_error()
        })?;
        if pack_bytes.is_empty() {
            return Err(EgressStepFailure::Bundle {
                repo: input.repo.name,
                detail: "git bundle create produced 0 bytes".into(),
            }
            .into_k8s_error());
        }

        self.outbox_fs
            .execute(FsRequest::CreateDirAll(PathBuf::from(STAGING_DIRNAME)))?;
        self.outbox_fs
            .write_bytes(staged_rel_path.clone(), pack_bytes)?;

        Ok(EgressBundleOutput {
            repo_name: input.repo.name,
            head_sha,
            short_sha,
            bundle_filename,
            staged_rel_path,
            staged_abs_path,
        })
    }
}

/// Step 3 (`B6`/`B8` `verify`): Run `git bundle verify` and `git bundle list-heads` in an
/// isolated empty bare `quarantine_dir`; delete the staged bundle immediately on failure.
pub struct EgressVerifyTask {
    config: MacNodeConfig,
    proc: Arc<dyn ProcessOps>,
    outbox_fs: Arc<dyn FsOps>,
}

impl EgressVerifyTask {
    pub fn new(
        config: MacNodeConfig,
        proc: Arc<dyn ProcessOps>,
        outbox_fs: Arc<dyn FsOps>,
    ) -> Self {
        Self {
            config,
            proc,
            outbox_fs,
        }
    }

    fn verify_inner(&self, staged: &EgressBundleOutput) -> Result<(), String> {
        let staged_arg = staged.staged_abs_path.to_string_lossy().into_owned();
        let quarantine_dir = self.config.resolved_quarantine_dir();
        let verify_req = build_git_process_request(
            &self.config.git_program,
            &quarantine_dir,
            &["bundle", "verify", &staged_arg],
            None,
            self.config.git_timeout_secs,
            DEFAULT_MAX_CONTROL_STDOUT,
        );
        let verify_resp = self
            .proc
            .execute(verify_req)
            .map_err(|e| e.to_string())?;
        check_git_response(verify_resp, "git bundle verify")?;

        let heads_req = build_git_process_request(
            &self.config.git_program,
            &quarantine_dir,
            &["bundle", "list-heads", &staged_arg],
            None,
            self.config.git_timeout_secs,
            DEFAULT_MAX_CONTROL_STDOUT,
        );
        let heads_resp = self
            .proc
            .execute(heads_req)
            .map_err(|e| e.to_string())?;
        let heads_bytes = check_git_response(heads_resp, "git bundle list-heads")?;
        let heads_text = String::from_utf8_lossy(&heads_bytes);
        let contains_tip = heads_text.lines().any(|line| {
            line.split_whitespace()
                .next()
                .is_some_and(|sha| sha == staged.head_sha)
        });
        if !contains_tip {
            return Err(format!(
                "bundle list-heads did not advertise expected tip SHA {}",
                staged.head_sha
            ));
        }
        Ok(())
    }
}

impl Task for EgressVerifyTask {
    type Input = EgressVerifyInput;
    type Output = EgressBundleOutput;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        if let Err(reason) = self.verify_inner(&input.staged) {
            let _ = self
                .outbox_fs
                .execute(FsRequest::RemoveFile(input.staged.staged_rel_path.clone()));
            return Err(EgressStepFailure::Verify {
                repo: input.staged.repo_name,
                detail: reason,
            }
            .into_k8s_error());
        }
        Ok(input.staged)
    }
}

/// Step 4 (`B6`/`B7` `publish`): Atomically rename the verified staged bundle into the outbox.
pub struct EgressPublishTask {
    outbox_fs: Arc<dyn FsOps>,
}

impl EgressPublishTask {
    pub fn new(outbox_fs: Arc<dyn FsOps>) -> Self {
        Self { outbox_fs }
    }
}

impl Task for EgressPublishTask {
    type Input = EgressPublishInput;
    type Output = BundleMappingEntry;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        let FsResponse::Len(bytes) = self
            .outbox_fs
            .execute(FsRequest::FileLen(input.verified.staged_rel_path.clone()))?
        else {
            return Err(K8sError::Io("unexpected FileLen response".into()));
        };
        if bytes == 0 {
            let _ = self.outbox_fs.execute(FsRequest::RemoveFile(
                input.verified.staged_rel_path.clone(),
            ));
            return Err(K8sError::Validation(format!(
                "refusing to publish 0-byte bundle `{}`",
                input.verified.bundle_filename
            )));
        }
        self.outbox_fs.execute(FsRequest::Rename {
            from: input.verified.staged_rel_path,
            to: PathBuf::from(&input.verified.bundle_filename),
        })?;
        Ok(BundleMappingEntry {
            repo: input.verified.repo_name,
            bundle: input.verified.bundle_filename,
            head_sha: input.verified.head_sha,
            bytes,
        })
    }
}

/// Step 5 (`B6`/`B7` `mappings`): Atomically rewrite `mappings.txt` last and prune superseded bundles.
pub struct EgressMappingsTask {
    outbox_fs: Arc<dyn FsOps>,
}

impl EgressMappingsTask {
    pub fn new(outbox_fs: Arc<dyn FsOps>) -> Self {
        Self { outbox_fs }
    }
}

impl Task for EgressMappingsTask {
    type Input = EgressMappingsInput;
    type Output = Vec<BundleMappingEntry>;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        let mappings_path = PathBuf::from(MAPPINGS_FILENAME);
        let mut merged: BTreeMap<String, BundleMappingEntry> =
            if self.outbox_fs.exists(mappings_path.clone())? {
                let raw = String::from_utf8(self.outbox_fs.read_bytes(mappings_path.clone())?)
                    .map_err(|e| K8sError::Parse(format!("mappings.txt UTF-8 error: {e}")))?;
                parse_mappings_txt(&raw)?
                    .into_iter()
                    .map(|e| (e.repo.clone(), e))
                    .collect()
            } else {
                BTreeMap::new()
            };

        let mut updated_names = Vec::with_capacity(input.entries.len());
        for entry in input.entries {
            updated_names.push((entry.repo.clone(), entry.bundle.clone()));
            merged.insert(entry.repo.clone(), entry);
        }

        let ordered: Vec<BundleMappingEntry> = merged.into_values().collect();
        let rendered = format_mappings_txt(&ordered, &input.generated_at_rfc3339);

        self.outbox_fs
            .execute(FsRequest::CreateDirAll(PathBuf::from(STAGING_DIRNAME)))?;
        let token: String = input
            .staging_token
            .bytes()
            .filter(|b| b.is_ascii_alphanumeric() || *b == b'-')
            .map(char::from)
            .collect();
        let staged_mappings = PathBuf::from(STAGING_DIRNAME).join(format!(
            "mappings-{}.txt.part",
            if token.is_empty() { "stage" } else { &token }
        ));
        self.outbox_fs
            .write_bytes(staged_mappings.clone(), rendered.into_bytes())?;
        self.outbox_fs.execute(FsRequest::Rename {
            from: staged_mappings,
            to: mappings_path,
        })?;

        // Prune superseded `<repo>-<8-hex>.bundle` files only AFTER `mappings.txt` points at
        // the new bundle, and never delete any bundle still referenced by merged `mappings.txt`.
        let active_bundles: BTreeSet<&str> = ordered.iter().map(|e| e.bundle.as_str()).collect();
        if let Ok(entries) = self.outbox_fs.list_dir(PathBuf::from(".")) {
            for file in entries {
                if active_bundles.contains(file.as_str()) {
                    continue;
                }
                for (repo, active_bundle) in &updated_names {
                    if is_repo_bundle_filename(&file, repo) && &file != active_bundle {
                        let _ = self
                            .outbox_fs
                            .execute(FsRequest::RemoveFile(PathBuf::from(&file)));
                        break;
                    }
                }
            }
        }

        Ok(ordered)
    }
}

fn is_repo_bundle_filename(file: &str, repo: &str) -> bool {
    let Some(rest) = file.strip_prefix(repo) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix('-') else {
        return false;
    };
    let Some(sha8) = rest.strip_suffix(".bundle") else {
        return false;
    };
    sha8.len() == 8 && sha8.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Full Stage-0 egress role (`fetch` -> `bundle` -> `verify` -> `publish` -> `mappings`)
/// staging and verifying every requested repository before any outbox rename (`B7`, `B8`).
pub struct MacEgressRoleTask {
    config: MacNodeConfig,
    proc: Arc<dyn ProcessOps>,
    outbox_fs: Arc<dyn FsOps>,
    host_fs: Arc<dyn FsOps>,
}

impl MacEgressRoleTask {
    pub fn new(
        config: MacNodeConfig,
        proc: Arc<dyn ProcessOps>,
        outbox_fs: Arc<dyn FsOps>,
        host_fs: Arc<dyn FsOps>,
    ) -> Self {
        Self {
            config,
            proc,
            outbox_fs,
            host_fs,
        }
    }

    pub(crate) fn run_detailed(
        &self,
        input: MacEgressRoleInput,
    ) -> Result<MacEgressRoleReport, ( &'static str, K8sError)> {
        let targets: Vec<MacRepoEgressConfig> = if input.requested_repos.is_empty() {
            self.config.repos.clone()
        } else {
            let mut selected = Vec::with_capacity(input.requested_repos.len());
            for name in &input.requested_repos {
                let Some(cfg) = self.config.repo(name) else {
                    return Err((
                        "InvalidEgressSpec",
                        K8sError::Validation(format!(
                            "pod requested unconfigured repository `{name}`"
                        )),
                    ));
                };
                selected.push(cfg.clone());
            }
            selected
        };

        let fetch_task = EgressFetchTask::new(
            self.config.clone(),
            Arc::clone(&self.proc),
            Arc::clone(&self.host_fs),
        );
        let bundle_task = EgressBundleTask::new(
            self.config.clone(),
            Arc::clone(&self.proc),
            Arc::clone(&self.outbox_fs),
        );
        let verify_task = EgressVerifyTask::new(
            self.config.clone(),
            Arc::clone(&self.proc),
            Arc::clone(&self.outbox_fs),
        );
        let publish_task = EgressPublishTask::new(Arc::clone(&self.outbox_fs));
        let mappings_task = EgressMappingsTask::new(Arc::clone(&self.outbox_fs));

        // Phase 1: Fetch, bundle to `.staging/`, and verify in quarantine for ALL requested repos.
        let mut verified_bundles: Vec<EgressBundleOutput> = Vec::with_capacity(targets.len());
        for repo in targets {
            let fetched = match fetch_task.run(repo.clone()) {
                Ok(out) => out,
                Err(err) => {
                    self.cleanup_staged(&verified_bundles);
                    return Err(("FetchFailed", err));
                }
            };
            let staged = match bundle_task.run(EgressBundleInput {
                repo,
                head_sha: fetched.head_sha,
                staging_token: input.staging_token.clone(),
            }) {
                Ok(out) => out,
                Err(err) => {
                    self.cleanup_staged(&verified_bundles);
                    return Err(("BundleFailed", err));
                }
            };
            match verify_task.run(EgressVerifyInput { staged }) {
                Ok(verified) => verified_bundles.push(verified),
                Err(err) => {
                    self.cleanup_staged(&verified_bundles);
                    return Err(("VerifyFailed", err));
                }
            }
        }

        // Phase 2: Atomic rename of verified bundles into outbox, followed by `mappings.txt` LAST.
        let mut published = Vec::with_capacity(verified_bundles.len());
        for verified in verified_bundles {
            let entry = publish_task
                .run(EgressPublishInput { verified })
                .map_err(|e| ("PublishFailed", e))?;
            published.push(entry);
        }
        let all_mappings = mappings_task
            .run(EgressMappingsInput {
                entries: published.clone(),
                generated_at_rfc3339: input.generated_at_rfc3339,
                staging_token: input.staging_token,
            })
            .map_err(|e| ("PublishFailed", e))?;

        Ok(MacEgressRoleReport {
            updated_repos: published,
            all_mappings,
        })
    }

    fn cleanup_staged(&self, staged_list: &[EgressBundleOutput]) {
        for item in staged_list {
            let _ = self
                .outbox_fs
                .execute(FsRequest::RemoveFile(item.staged_rel_path.clone()));
        }
    }
}

impl Task for MacEgressRoleTask {
    type Input = MacEgressRoleInput;
    type Output = MacEgressRoleReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        self.run_detailed(input).map_err(|(_, err)| err)
    }
}

/// Format `mappings.txt` with Stage-0 parity matching `ide/bundles/mappings.txt`.
pub fn format_mappings_txt(entries: &[BundleMappingEntry], generated_at_rfc3339: &str) -> String {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.repo.cmp(&b.repo));
    let mut out = String::new();
    out.push_str(&format!(
        "# repo bundle mappings — generated {generated_at_rfc3339} by forge-mac-node\n"
    ));
    out.push_str("# repo  bundle  head_sha  bytes\n");
    for row in sorted {
        out.push_str(&format!(
            "{} {} {} {}\n",
            row.repo, row.bundle, row.head_sha, row.bytes
        ));
    }
    out
}

/// Parse an existing `mappings.txt` document, validating every column strictly.
pub fn parse_mappings_txt(raw: &str) -> Result<Vec<BundleMappingEntry>, K8sError> {
    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() != 4 {
            return Err(K8sError::Parse(format!(
                "mappings.txt line {} expected 4 columns, got {}",
                idx + 1,
                cols.len()
            )));
        }
        let head_sha = validate_commit_sha(cols[2])
            .map_err(|e| K8sError::Parse(format!("mappings.txt line {}: {e}", idx + 1)))?;
        let bytes: u64 = cols[3].parse().map_err(|_| {
            K8sError::Parse(format!(
                "mappings.txt line {} invalid byte length `{}`",
                idx + 1,
                cols[3]
            ))
        })?;
        out.push(BundleMappingEntry {
            repo: cols[0].to_string(),
            bundle: cols[1].to_string(),
            head_sha,
            bytes,
        });
    }
    Ok(out)
}
