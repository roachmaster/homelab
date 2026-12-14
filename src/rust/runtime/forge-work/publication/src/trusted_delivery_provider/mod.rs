//! The trusted delivery provider, its factory, and the
//! external delivery worker (the provider half of
//! work_external_delivery.py).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::publication::durable_files::{effective_uid, group_id, home_dir};
use crate::publication::external_identity::ExternalCandidateIdentityProvider;
use crate::publication::native_ci_proofs::{PassProofRead, ProtectedPassProofFiles};
use crate::publication::publication_clients::CommandExecutor;
use crate::publication::trusted_delivery::{
    canonical_branch_slug, canonical_bytes, sha, validate_branch_name, validate_uid,
    CiVerifierPort, DeliveryConfig, DeliveryError, DeliveryResult, RequireLease,
    EPHEMERAL_BRANCH_PREFIX,
};
use crate::WorkError;
use forge_core::io_client::IoClient;

mod release_ref;

pub(super) fn value_error<T>(message: &str) -> DeliveryResult<T> {
    Err(DeliveryError::value(message.to_string()))
}

pub(super) fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub(super) fn identity_store_message(
    error: crate::publication::identity_store::IdentityStoreError,
) -> String {
    match error {
        crate::publication::identity_store::IdentityStoreError::Busy => {
            "Identity persistence is busy".to_string()
        }
        crate::publication::identity_store::IdentityStoreError::Invalid(message) => message,
    }
}

pub(super) fn parse_json(raw: &[u8]) -> DeliveryResult<Value> {
    serde_json::from_slice(raw)
        .map_err(|_| DeliveryError::value("Invalid JSON observation".to_string()))
}

type Stage1HeadReader = dyn Fn(&str, &str) -> DeliveryResult<Option<forge_ci_common::stage1_evidence::Stage1Head>>
    + Send
    + Sync;

type MainDefectCheck = dyn Fn(&str, Option<&str>) -> DeliveryResult<bool> + Send + Sync;

/// The trusted port: owns Git, the `forge-ci-service` verification port, and
/// the (optional) content identity provider. Models never receive these
/// credentials.
pub struct TrustedDeliveryPort {
    pub config: DeliveryConfig,
    pub ci: Box<dyn CiVerifierPort>,
    pub execute: Box<dyn CommandExecutor>,
    pub identities: Option<ExternalCandidateIdentityProvider>,
    pub env: Vec<(String, String)>,
    pub owner: u32,
    submission_files: Box<
        dyn IoClient<
                Request = crate::publication::boot::PublicationFsRequest,
                Response = crate::publication::boot::PublicationFsResponse,
                Error = crate::publication::boot::PublicationFsError,
            > + Send
            + Sync,
    >,
    spool_group: fn(&str) -> Option<u32>,
    main_defect_check: Option<Box<MainDefectCheck>>,
    stage1_head: Option<Box<Stage1HeadReader>>,
    pass_files: Box<
        dyn IoClient<Request = PassProofRead, Response = Vec<u8>, Error = WorkError> + Send + Sync,
    >,
}

impl TrustedDeliveryPort {
    pub fn new(
        config: DeliveryConfig,
        ci: Box<dyn CiVerifierPort>,
        execute: Box<dyn CommandExecutor>,
        identities: Option<ExternalCandidateIdentityProvider>,
    ) -> Self {
        let env = vec![
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            ("LANG".to_string(), "C.UTF-8".to_string()),
            ("HOME".to_string(), home_dir()),
            (
                "GH_CONFIG_DIR".to_string(),
                config.github_config_dir.to_string_lossy().into_owned(),
            ),
            ("GH_HOST".to_string(), "github.com".to_string()),
            ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
            ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
            ("GIT_CONFIG_GLOBAL".to_string(), "/dev/null".to_string()),
            ("GIT_NO_REPLACE_OBJECTS".to_string(), "1".to_string()),
            ("GIT_GRAFT_FILE".to_string(), "/dev/null".to_string()),
            ("GIT_AUTHOR_NAME".to_string(), "Forge publisher".to_string()),
            (
                "GIT_COMMITTER_NAME".to_string(),
                "Forge publisher".to_string(),
            ),
            (
                "GIT_AUTHOR_EMAIL".to_string(),
                "forge@thedevex.com".to_string(),
            ),
            (
                "GIT_COMMITTER_EMAIL".to_string(),
                "forge@thedevex.com".to_string(),
            ),
        ];
        let fs = crate::publication::boot::Config::new(config.state_root.clone());
        TrustedDeliveryPort {
            submission_files: Box::new(crate::publication::boot::SystemPublicationFs::new(
                fs.state_root,
                fs.max_snapshot_bytes,
            )),
            config,
            ci,
            execute,
            identities,
            env,
            owner: effective_uid(),
            spool_group: group_id,
            main_defect_check: None,
            stage1_head: None,
            pass_files: Box::new(ProtectedPassProofFiles),
        }
    }

    pub fn set_stage1_head_reader(
        &mut self,
        reader: impl Fn(&str, &str) -> DeliveryResult<Option<forge_ci_common::stage1_evidence::Stage1Head>>
            + Send
            + Sync
            + 'static,
    ) {
        self.stage1_head = Some(Box::new(reader));
    }

    pub fn set_main_defect_check(
        &mut self,
        check: impl Fn(&str, Option<&str>) -> DeliveryResult<bool> + Send + Sync + 'static,
    ) {
        self.main_defect_check = Some(Box::new(check));
    }

    pub(crate) fn read_stage_proof(&self, read: PassProofRead) -> Result<Vec<u8>, WorkError> {
        self.pass_files.execute(read)
    }

    pub fn git(
        &mut self,
        repository: Option<&Path>,
        arguments: &[&str],
        data: Option<&[u8]>,
        env: Option<&[(String, String)]>,
        timeout: f64,
    ) -> DeliveryResult<Vec<u8>> {
        let mut argv = vec!["/usr/bin/git".to_string()];
        if let Some(repository) = repository {
            argv.push("-C".to_string());
            argv.push(repository.to_string_lossy().into_owned());
        }
        argv.extend(arguments.iter().map(|item| item.to_string()));
        let output = self.execute.execute(
            &argv,
            env.unwrap_or(&self.env),
            None,
            data,
            timeout.min(45.0),
        )?;
        Ok(output)
    }

    pub fn git_text(
        &mut self,
        repository: Option<&Path>,
        arguments: &[&str],
        data: Option<&[u8]>,
        env: Option<&[(String, String)]>,
        timeout: f64,
    ) -> DeliveryResult<String> {
        let output = self.git(repository, arguments, data, env, timeout)?;
        Ok(String::from_utf8_lossy(&output).trim().to_string())
    }

    pub fn api(
        &mut self,
        project: &str,
        method: &str,
        suffix: &str,
        payload: Option<&Value>,
    ) -> DeliveryResult<Value> {
        let repository = self
            .config
            .projects
            .get(project)
            .map(|item| item.repository.clone())
            .unwrap_or_default();
        self.github_request(method, &format!("repos/{repository}/{suffix}"), payload)
    }

    fn github_request(
        &mut self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
    ) -> DeliveryResult<Value> {
        let mut argv = vec![
            "/usr/bin/gh".to_string(),
            "api".to_string(),
            "--method".to_string(),
            method.to_string(),
            path.to_string(),
        ];
        let data;
        if let Some(payload) = payload {
            argv.push("--input".to_string());
            argv.push("-".to_string());
            data = canonical_bytes(payload);
        } else {
            data = Vec::new();
        }
        let output = self.execute.execute(
            &argv,
            &self.env,
            None,
            if payload.is_some() { Some(&data) } else { None },
            30.0,
        )?;
        parse_json(&output)
    }

    pub fn source_head(&mut self, project_alias: &str) -> DeliveryResult<String> {
        let Some(project) = self.config.projects.get(project_alias).cloned() else {
            return value_error("Unconfigured source project");
        };
        let result = self.api(project_alias, "GET", "git/ref/heads/main", None)?;
        if result["ref"].as_str() != Some("refs/heads/main")
            || result["object"]["type"].as_str() != Some("commit")
        {
            return value_error("Invalid source ref");
        }
        let observed = sha(result["object"]["sha"].as_str().unwrap_or_default())?;
        self.ensure_commit_object(&project.canonical_repo, &project.repository, &observed)?;
        Ok(observed)
    }

    fn ensure_commit_object(
        &mut self,
        repository: &Path,
        project: &str,
        observed: &str,
    ) -> DeliveryResult<()> {
        let verify = format!("{observed}^{{commit}}");
        let available = self.git_text(
            Some(repository),
            &["rev-parse", "--verify", &verify],
            None,
            None,
            45.0,
        );
        let available = match available {
            Ok(text) => text,
            Err(DeliveryError::Publication(_)) => {
                let remote = format!("https://github.com/{project}.git");
                self.git(
                    Some(repository),
                    &[
                        "-c",
                        "credential.helper=!/usr/bin/gh auth git-credential",
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        "--no-write-fetch-head",
                        "--",
                        &remote,
                        observed,
                    ],
                    None,
                    None,
                    45.0,
                )?;
                self.git_text(
                    Some(repository),
                    &["rev-parse", "--verify", &verify],
                    None,
                    None,
                    45.0,
                )?
            }
            Err(error) => return Err(error),
        };
        if available != observed {
            return value_error("Configured source object identity changed");
        }
        Ok(())
    }

    /// Confirm exact release membership in the locally verified main history.
    /// Only a repository-confirmed absent ref proves first promotion.
    pub fn release_baseline(
        &mut self,
        alias: &str,
        commit: &str,
    ) -> DeliveryResult<Option<String>> {
        let candidate = sha(commit)?;
        let Some(tip) = self.release_head(alias)? else {
            return Ok(None);
        };
        if !self.release_ancestor(alias, &tip, &candidate)? {
            return value_error("Release is outside the verified main history");
        }
        Ok(Some(tip))
    }

    pub(crate) fn release_ancestor(
        &mut self,
        alias: &str,
        ancestor: &str,
        descendant: &str,
    ) -> DeliveryResult<bool> {
        if ancestor == descendant {
            return Ok(true);
        }
        let project = self
            .config
            .projects
            .get(alias)
            .cloned()
            .ok_or_else(|| DeliveryError::Value("Unconfigured release project".into()))?;
        let repo = &project.canonical_repo;
        let args = [
            "rev-list",
            "--max-count=1",
            "--count",
            ancestor,
            "--not",
            descendant,
        ];
        let outside = match self.git(Some(repo), &args, None, None, 45.0) {
            Ok(outside) => outside,
            Err(DeliveryError::Publication(_)) => {
                // The upstream release may include objects that have never belonged
                // to the local main checkout. Fetch only the observed OIDs.
                self.ensure_commit_object(repo, &project.repository, ancestor)?;
                self.ensure_commit_object(repo, &project.repository, descendant)?;
                self.git(Some(repo), &args, None, None, 45.0)?
            }
            Err(e) => return Err(e),
        };
        match outside.as_slice() {
            b"0\n" => Ok(true),
            b"1\n" => Ok(false),
            _ => value_error("Invalid release ancestry observation"),
        }
    }

    fn action_path(&self, request: &Value) -> DeliveryResult<PathBuf> {
        validate_uid(request["action_id"].as_str().unwrap_or_default())?;
        validate_uid(request["workflow_id"].as_str().unwrap_or_default())?;
        if !self
            .config
            .projects
            .contains_key(request["project_alias"].as_str().unwrap_or_default())
        {
            return value_error("Delivery project denied");
        }
        Ok(self
            .config
            .state_root
            .join("actions")
            .join(request["action_id"].as_str().unwrap_or_default()))
    }

    pub fn directory(&self, request: &Value) -> DeliveryResult<PathBuf> {
        let path = self.action_path(request)?;
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&path)
                .map_err(|error| DeliveryError::value(error.to_string()))?;
        }
        if path
            .symlink_metadata()
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            return value_error("Unsafe delivery state");
        }
        Ok(path)
    }

    pub(super) fn remote_branch_heads(
        &mut self,
        repository: &Path,
        remote: &str,
    ) -> DeliveryResult<BTreeMap<String, String>> {
        let output = self.git(
            Some(repository),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "ls-remote",
                "--heads",
                "--",
                remote,
            ],
            None,
            None,
            45.0,
        )?;
        let text = String::from_utf8_lossy(&output);
        let mut heads = BTreeMap::new();
        for line in text.split('\n') {
            if line.trim().is_empty() || !line.contains('\t') {
                continue;
            }
            let Some((head_sha, reference)) = line.split_once('\t') else {
                continue;
            };
            let Some(name) = reference.strip_prefix("refs/heads/") else {
                continue;
            };
            if sha(head_sha).is_err() || name.starts_with(EPHEMERAL_BRANCH_PREFIX) {
                continue;
            }
            if validate_branch_name(name).is_err() {
                continue;
            }
            heads.insert(name.to_string(), head_sha.to_string());
        }
        Ok(heads)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_branch_scope(
        &mut self,
        repository: &Path,
        remote: &str,
        expected: &str,
        raw: &str,
        clean: &str,
        requested_branch: Option<&str>,
        require_lease: &RequireLease,
    ) -> DeliveryResult<(Option<String>, String)> {
        // Case A: exact main verification.
        if raw == expected && clean == expected && matches!(requested_branch, None | Some("main")) {
            return Ok((Some("main".to_string()), "main".to_string()));
        }
        if requested_branch == Some("main") {
            return value_error("Non-main candidate cannot claim main source branch");
        }
        require_lease()?;
        let remote_heads = self.remote_branch_heads(repository, remote)?;
        require_lease()?;

        // Case B1: explicit requested non-main branch verified
        // against trusted remote tip/ancestry.
        if let Some(requested) = requested_branch {
            let Some(head_sha) = remote_heads.get(requested).cloned() else {
                return value_error("Requested source branch does not exist on trusted remote");
            };
            if head_sha != raw {
                if raw == expected {
                    return value_error(
                        "Requested source branch does not point at candidate commit",
                    );
                }
                self.git(
                    Some(repository),
                    &[
                        "-c",
                        "credential.helper=!/usr/bin/gh auth git-credential",
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        "--no-recurse-submodules",
                        "--",
                        remote,
                        &head_sha,
                    ],
                    None,
                    None,
                    45.0,
                )?;
                require_lease()?;
                if self
                    .git(
                        Some(repository),
                        &["merge-base", "--is-ancestor", raw, &head_sha],
                        None,
                        None,
                        45.0,
                    )
                    .is_err()
                {
                    return value_error("Candidate commit is not on requested source branch");
                }
            }
            return Ok((
                Some(requested.to_string()),
                format!("branch/{}", canonical_branch_slug(requested)?),
            ));
        }

        // Case B2: unambiguous remote head match without an
        // explicit manifest source_branch.
        let matching: Vec<&String> = remote_heads
            .iter()
            .filter(|(name, head)| head.as_str() == raw && name.as_str() != "main")
            .map(|(name, _)| name)
            .collect();
        if matching.len() == 1 {
            let resolved = matching[0].clone();
            return Ok((
                Some(resolved.clone()),
                format!("branch/{}", canonical_branch_slug(&resolved)?),
            ));
        }

        // Case C: detached or ambiguous remote branch
        // metadata -> strictly non-writable scope.
        Ok((None, "detached".to_string()))
    }
}

mod actions;
mod candidate;
mod merge;
mod worker;

pub use candidate::submission_request_record;
pub use worker::{DeliveryProviderFactory, ExternalDeliveryWorker};
