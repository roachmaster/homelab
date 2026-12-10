//! Deterministic Google Drive packet executor for `Plan`, `CandidateTest`, and `PullRequest`.

use super::config::{DriveIngestExecutorConfig, MAX_PACKET_FILE_BYTES};
use super::process_port::{DriveIngestCommandOutput, DriveIngestCommandRequest};
use crate::drive_packet::{
    DrivePacketClaimedJob, DrivePacketKind, DrivePacketManifest, DrivePacketSettleOutcome,
    DrivePacketStepLog,
};
use forge_clients::fs::FsOps;
use forge_core::io_client::IoClient;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Executes a claimed `mac.drive.ingest` job against the mounted Google Drive folder and git repo.
pub struct DrivePacketPodExecutor<F, P> {
    config: DriveIngestExecutorConfig,
    fs: F,
    process: P,
}

struct VerifiedPacketAssets {
    primary_file_name: String,
    primary_sha256: String,
    primary_bytes: Vec<u8>,
    patch_bytes: Option<Vec<u8>>,
}

struct StepFailure {
    error_code: &'static str,
    detail: String,
}

impl<F, P> DrivePacketPodExecutor<F, P>
where
    F: FsOps,
    P: IoClient<
        Request = DriveIngestCommandRequest,
        Response = DriveIngestCommandOutput,
        Error = String,
    >,
{
    pub fn new(config: DriveIngestExecutorConfig, fs: F, process: P) -> Result<Self, String> {
        config.validate()?;
        Ok(Self {
            config,
            fs,
            process,
        })
    }

    pub fn config(&self) -> &DriveIngestExecutorConfig {
        &self.config
    }

    /// Execute `job` without an external heartbeat callback.
    pub fn execute_claimed(&self, job: &DrivePacketClaimedJob) -> DrivePacketSettleOutcome {
        self.execute_claimed_with_heartbeat(job, &mut || {})
    }

    /// Execute `job`, invoking `heartbeat()` between stages so NATS JetStream ack-wait renews.
    pub fn execute_claimed_with_heartbeat(
        &self,
        job: &DrivePacketClaimedJob,
        heartbeat: &mut dyn FnMut(),
    ) -> DrivePacketSettleOutcome {
        let mut steps = Vec::new();
        let stage_on_failure = job.current_stage.clone();
        heartbeat();

        let assets = match self.load_and_verify_drive_assets(&job.manifest, &mut steps) {
            Ok(assets) => assets,
            Err(fail) => {
                return DrivePacketSettleOutcome::Failed {
                    final_stage: stage_on_failure,
                    error_code: fail.error_code.into(),
                    detail: fail.detail,
                    steps,
                };
            }
        };
        heartbeat();

        let outcome = match job.manifest.packet_kind {
            DrivePacketKind::Plan => self.run_plan_flow(job, &assets, &mut steps, heartbeat),
            DrivePacketKind::CandidateTest => {
                self.run_code_flow(job, &assets, true, &mut steps, heartbeat)
            }
            DrivePacketKind::PullRequest => {
                self.run_code_flow(job, &assets, false, &mut steps, heartbeat)
            }
        };

        match outcome {
            Ok(settled) => settled,
            Err(fail) => DrivePacketSettleOutcome::Failed {
                final_stage: stage_on_failure,
                error_code: fail.error_code.into(),
                detail: fail.detail,
                steps,
            },
        }
    }

    fn load_and_verify_drive_assets(
        &self,
        manifest: &DrivePacketManifest,
        steps: &mut Vec<DrivePacketStepLog>,
    ) -> Result<VerifiedPacketAssets, StepFailure> {
        let folder = self
            .config
            .drive_mount_root
            .join(&manifest.drive_folder_path);
        let is_dir = self.fs.is_dir(folder.clone()).map_err(|e| StepFailure {
            error_code: "drive_folder_unreadable",
            detail: sanitize_line(&format!("cannot inspect Google Drive folder: {e}"), 480),
        })?;
        if !is_dir {
            return Err(StepFailure {
                error_code: "drive_folder_missing",
                detail: format!(
                    "Google Drive packet folder `{}` was not found under mount root",
                    manifest.drive_folder_path
                ),
            });
        }

        let primary_name = manifest
            .primary_file_name()
            .map_err(|e| StepFailure {
                error_code: "invalid_manifest",
                detail: e.to_string(),
            })?
            .to_string();
        let primary_path = folder.join(&primary_name);
        let primary_bytes = self.read_bounded_file(&primary_path, &primary_name)?;
        let actual_sha256 = format!("{:x}", Sha256::digest(&primary_bytes));
        if actual_sha256 != manifest.packet_sha256 {
            steps.push(DrivePacketStepLog {
                step_name: "verify_packet_sha256".into(),
                exit_code: 1,
                summary: format!(
                    "SHA-256 mismatch on `{primary_name}` (expected {}, got {})",
                    &manifest.packet_sha256[..12],
                    &actual_sha256[..12]
                ),
            });
            return Err(StepFailure {
                error_code: "packet_sha256_mismatch",
                detail: format!(
                    "Drive artifact `{primary_name}` SHA-256 `{actual_sha256}` != `{}`",
                    manifest.packet_sha256
                ),
            });
        }
        steps.push(DrivePacketStepLog {
            step_name: "verify_packet_sha256".into(),
            exit_code: 0,
            summary: format!(
                "Verified `{primary_name}` ({} bytes, sha256 {}..)",
                primary_bytes.len(),
                &actual_sha256[..12]
            ),
        });

        // Verify optional companion files exist when explicitly named in the manifest.
        for companion in [
            manifest.bundle_file_name.as_deref(),
            manifest.manifest_file_name.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if companion != primary_name {
                let exists = self.fs.is_file(folder.join(companion)).unwrap_or(false);
                if !exists {
                    return Err(StepFailure {
                        error_code: "companion_artifact_missing",
                        detail: format!(
                            "companion file `{companion}` is missing from `{}`",
                            manifest.drive_folder_path
                        ),
                    });
                }
            }
        }

        let patch_bytes = match manifest.patch_file_name.as_deref() {
            Some(patch_name) if patch_name == primary_name => Some(primary_bytes.clone()),
            Some(patch_name) => Some(self.read_bounded_file(&folder.join(patch_name), patch_name)?),
            None => None,
        };

        Ok(VerifiedPacketAssets {
            primary_file_name: primary_name,
            primary_sha256: actual_sha256,
            primary_bytes,
            patch_bytes,
        })
    }

    fn run_plan_flow(
        &self,
        job: &DrivePacketClaimedJob,
        assets: &VerifiedPacketAssets,
        steps: &mut Vec<DrivePacketStepLog>,
        heartbeat: &mut dyn FnMut(),
    ) -> Result<DrivePacketSettleOutcome, StepFailure> {
        let Some(target_branch) = job.manifest.target_branch.clone() else {
            return Ok(DrivePacketSettleOutcome::Succeeded {
                final_stage: DrivePacketKind::Plan.terminal_stage().into(),
                verified_file_name: assets.primary_file_name.clone(),
                verified_sha256: assets.primary_sha256.clone(),
                pushed_branch: None,
                result_revision: job.manifest.base_revision.clone(),
                main_updated: false,
                summary: format!(
                    "Verified staged Google Drive plan `{}` without git push",
                    assets.primary_file_name
                ),
                steps: steps.clone(),
            });
        };

        // Branch-targeted plan packet: stage verified plan document into detached worktree & push.
        let checkout_ref = match job.manifest.base_revision.as_deref() {
            Some(base_rev) => {
                self.git_fetch(None, steps)?;
                base_rev.to_string()
            }
            None => {
                self.git_fetch(Some(&target_branch), steps)?;
                "FETCH_HEAD".to_string()
            }
        };
        heartbeat();

        let worktree = self
            .config
            .scratch_worktree_root
            .join(job.correlation_id.to_string());
        self.git_worktree_add(&worktree, &checkout_ref, steps)?;

        let flow_res = (|| {
            let rel_dest = format!(
                "{}/{}",
                self.config.plan_commit_subdir, assets.primary_file_name
            );
            let abs_dest = worktree.join(&rel_dest);
            self.fs
                .write_bytes(abs_dest, assets.primary_bytes.clone())
                .map_err(|e| StepFailure {
                    error_code: "plan_stage_write_failed",
                    detail: sanitize_line(
                        &format!("cannot stage plan file into worktree: {e}"),
                        480,
                    ),
                })?;
            self.run_git_step(
                "git_add_plan",
                &["-C", &path_str(&worktree)?, "add", "--", &rel_dest],
                None,
                steps,
                "plan_git_add_failed",
            )?;
            heartbeat();
            let head_sha =
                self.git_commit_and_push(&worktree, job, &target_branch, steps, heartbeat)?;
            Ok(head_sha)
        })();

        self.cleanup_worktree(&worktree, steps);
        let head_sha = flow_res?;
        let main_updated = target_branch == "main";
        Ok(DrivePacketSettleOutcome::Succeeded {
            final_stage: DrivePacketKind::Plan.terminal_stage().into(),
            verified_file_name: assets.primary_file_name.clone(),
            verified_sha256: assets.primary_sha256.clone(),
            pushed_branch: Some(target_branch.clone()),
            result_revision: Some(head_sha.clone()),
            main_updated,
            summary: format!(
                "Committed verified plan `{}` and pushed `{target_branch}` ({})",
                assets.primary_file_name,
                &head_sha[..12]
            ),
            steps: steps.clone(),
        })
    }

    fn run_code_flow(
        &self,
        job: &DrivePacketClaimedJob,
        assets: &VerifiedPacketAssets,
        is_candidate_test: bool,
        steps: &mut Vec<DrivePacketStepLog>,
        heartbeat: &mut dyn FnMut(),
    ) -> Result<DrivePacketSettleOutcome, StepFailure> {
        let base_revision = job
            .manifest
            .base_revision
            .as_deref()
            .ok_or_else(|| StepFailure {
                error_code: "missing_base_revision",
                detail: "code packet requires a 40-character base_revision".into(),
            })?;
        let target_branch = job
            .manifest
            .target_branch
            .as_deref()
            .ok_or_else(|| StepFailure {
                error_code: "missing_target_branch",
                detail: "code packet requires a target_branch".into(),
            })?;
        let patch_bytes = assets.patch_bytes.as_ref().ok_or_else(|| StepFailure {
            error_code: "patch_artifact_required",
            detail: "code packet execution requires patch_file_name in the Google Drive folder"
                .into(),
        })?;

        self.git_fetch(None, steps)?;
        heartbeat();

        let worktree = self
            .config
            .scratch_worktree_root
            .join(job.correlation_id.to_string());
        self.git_worktree_add(&worktree, base_revision, steps)?;

        let flow_res = (|| {
            let wt = path_str(&worktree)?;
            // Zero-TOCTOU patch application: pipe the exact SHA-256 verified bytes over stdin!
            self.run_git_step(
                "git_apply_check",
                &["-C", &wt, "apply", "--check", "--whitespace=error", "-"],
                Some(patch_bytes.clone()),
                steps,
                "patch_apply_check_failed",
            )?;
            self.run_git_step(
                "git_apply_index",
                &["-C", &wt, "apply", "--whitespace=error", "--index", "-"],
                Some(patch_bytes.clone()),
                steps,
                "patch_apply_failed",
            )?;
            heartbeat();

            if is_candidate_test {
                self.run_verification_argv(
                    "candidate_verify",
                    &self.config.candidate_test_argv,
                    &worktree,
                    steps,
                    "candidate_verification_failed",
                )?;
                heartbeat();
            } else if let Some(verify_argv) = &self.config.pull_request_verify_argv {
                self.run_verification_argv(
                    "pull_request_verify",
                    verify_argv,
                    &worktree,
                    steps,
                    "pull_request_verification_failed",
                )?;
                heartbeat();
            }

            self.git_commit_and_push(&worktree, job, target_branch, steps, heartbeat)
        })();

        self.cleanup_worktree(&worktree, steps);
        let head_sha = flow_res?;
        let main_updated = target_branch == "main";
        Ok(DrivePacketSettleOutcome::Succeeded {
            final_stage: job.manifest.packet_kind.terminal_stage().into(),
            verified_file_name: assets.primary_file_name.clone(),
            verified_sha256: assets.primary_sha256.clone(),
            pushed_branch: Some(target_branch.to_string()),
            result_revision: Some(head_sha.clone()),
            main_updated,
            summary: format!(
                "Applied verified `{}` packet and pushed `{target_branch}` ({})",
                job.manifest.packet_kind.as_str(),
                &head_sha[..12]
            ),
            steps: steps.clone(),
        })
    }

    fn git_fetch(
        &self,
        branch: Option<&str>,
        steps: &mut Vec<DrivePacketStepLog>,
    ) -> Result<(), StepFailure> {
        let repo = path_str(&self.config.repo_mirror_dir)?;
        let remote = self.config.git_remote.as_str();
        match branch {
            Some(target) => {
                self.run_git_step(
                    "git_fetch",
                    &["-C", &repo, "fetch", "--prune", remote, target],
                    None,
                    steps,
                    "git_fetch_failed",
                )?;
            }
            None => {
                self.run_git_step(
                    "git_fetch",
                    &["-C", &repo, "fetch", "--prune", remote],
                    None,
                    steps,
                    "git_fetch_failed",
                )?;
            }
        }
        Ok(())
    }

    fn git_worktree_add(
        &self,
        worktree: &Path,
        revision: &str,
        steps: &mut Vec<DrivePacketStepLog>,
    ) -> Result<(), StepFailure> {
        let repo = path_str(&self.config.repo_mirror_dir)?;
        let wt = path_str(worktree)?;
        self.run_git_step(
            "git_worktree_add",
            &[
                "-C", &repo, "worktree", "add", "--force", "--detach", &wt, revision,
            ],
            None,
            steps,
            "git_worktree_add_failed",
        )?;
        Ok(())
    }

    fn git_commit_and_push(
        &self,
        worktree: &Path,
        job: &DrivePacketClaimedJob,
        target_branch: &str,
        steps: &mut Vec<DrivePacketStepLog>,
        heartbeat: &mut dyn FnMut(),
    ) -> Result<String, StepFailure> {
        let wt = path_str(worktree)?;
        let author_name = format!("user.name={}", self.config.git_author_name);
        let author_email = format!("user.email={}", self.config.git_author_email);
        let commit_msg = build_commit_message(job);
        self.run_git_step(
            "git_commit",
            &[
                "-C",
                &wt,
                "-c",
                &author_name,
                "-c",
                &author_email,
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                &commit_msg,
            ],
            None,
            steps,
            "git_commit_failed",
        )?;
        let rev_out = self.run_git_step(
            "git_rev_parse_head",
            &["-C", &wt, "rev-parse", "--verify", "HEAD"],
            None,
            steps,
            "git_rev_parse_failed",
        )?;
        let head_sha = parse_commit_sha(&rev_out.stdout)?;
        heartbeat();

        let refspec = format!("HEAD:refs/heads/{target_branch}");
        self.run_git_step(
            "git_push",
            &["-C", &wt, "push", &self.config.git_remote, &refspec],
            None,
            steps,
            "git_push_failed",
        )?;
        Ok(head_sha)
    }

    fn cleanup_worktree(&self, worktree: &Path, steps: &mut Vec<DrivePacketStepLog>) {
        let Ok(repo) = path_str(&self.config.repo_mirror_dir) else {
            return;
        };
        let Ok(wt) = path_str(worktree) else {
            return;
        };
        let req = DriveIngestCommandRequest::sanitized(
            vec![
                self.config.git_binary.clone(),
                "-C".into(),
                repo,
                "worktree".into(),
                "remove".into(),
                "--force".into(),
                wt,
            ],
            None,
            self.config.git_timeout_secs,
            self.config.git_ssh_command.as_deref(),
        );
        if let Ok(out) = self.process.execute(req) {
            steps.push(DrivePacketStepLog {
                step_name: "git_worktree_cleanup".into(),
                exit_code: out.exit_code,
                summary: if out.exit_code == 0 {
                    "Removed ephemeral scratch worktree".into()
                } else {
                    sanitize_output("worktree cleanup exited non-zero", &out)
                },
            });
        }
    }

    fn run_git_step(
        &self,
        step_name: &str,
        args: &[&str],
        stdin: Option<Vec<u8>>,
        steps: &mut Vec<DrivePacketStepLog>,
        error_code: &'static str,
    ) -> Result<DriveIngestCommandOutput, StepFailure> {
        let mut argv = Vec::with_capacity(args.len() + 1);
        argv.push(self.config.git_binary.clone());
        argv.extend(args.iter().map(|s| (*s).to_string()));
        let mut req = DriveIngestCommandRequest::sanitized(
            argv,
            None,
            self.config.git_timeout_secs,
            self.config.git_ssh_command.as_deref(),
        );
        if let Some(bytes) = stdin {
            req = req.with_stdin(bytes);
        }
        self.execute_logged_step(step_name, req, steps, error_code)
    }

    fn run_verification_argv(
        &self,
        step_name: &str,
        argv: &[String],
        worktree: &Path,
        steps: &mut Vec<DrivePacketStepLog>,
        error_code: &'static str,
    ) -> Result<(), StepFailure> {
        let req = DriveIngestCommandRequest::sanitized(
            argv.to_vec(),
            Some(worktree.to_path_buf()),
            self.config.verify_timeout_secs,
            self.config.git_ssh_command.as_deref(),
        );
        self.execute_logged_step(step_name, req, steps, error_code)?;
        Ok(())
    }

    fn execute_logged_step(
        &self,
        step_name: &str,
        req: DriveIngestCommandRequest,
        steps: &mut Vec<DrivePacketStepLog>,
        error_code: &'static str,
    ) -> Result<DriveIngestCommandOutput, StepFailure> {
        let out = self.process.execute(req).map_err(|err| {
            let summary = sanitize_line(&format!("{step_name} transport error: {err}"), 400);
            steps.push(DrivePacketStepLog {
                step_name: step_name.into(),
                exit_code: -1,
                summary: summary.clone(),
            });
            StepFailure {
                error_code,
                detail: summary,
            }
        })?;
        if out.exit_code != 0 {
            let summary = sanitize_output(&format!("{step_name} failed"), &out);
            steps.push(DrivePacketStepLog {
                step_name: step_name.into(),
                exit_code: out.exit_code,
                summary: summary.clone(),
            });
            return Err(StepFailure {
                error_code,
                detail: summary,
            });
        }
        steps.push(DrivePacketStepLog {
            step_name: step_name.into(),
            exit_code: 0,
            summary: format!("{step_name} completed (exit 0)"),
        });
        Ok(out)
    }

    fn read_bounded_file(&self, path: &PathBuf, label: &str) -> Result<Vec<u8>, StepFailure> {
        let bytes = self.fs.read_bytes(path.clone()).map_err(|e| StepFailure {
            error_code: "drive_artifact_unreadable",
            detail: sanitize_line(
                &format!("cannot read `{label}` from Google Drive: {e}"),
                480,
            ),
        })?;
        if bytes.is_empty() || bytes.len() > MAX_PACKET_FILE_BYTES {
            return Err(StepFailure {
                error_code: "drive_artifact_bounds",
                detail: format!(
                    "Drive artifact `{label}` size {} outside 1..={MAX_PACKET_FILE_BYTES}",
                    bytes.len()
                ),
            });
        }
        Ok(bytes)
    }
}

fn build_commit_message(job: &DrivePacketClaimedJob) -> String {
    format!(
        concat!(
            "{}\n\nCorrelation-Id: {}\nPacket-Kind: {}\n",
            "Drive-Folder: {}\nPacket-Sha256: {}\nManifest-Sha256: {}"
        ),
        job.manifest.summary.trim(),
        job.correlation_id,
        job.manifest.packet_kind.as_str(),
        job.manifest.drive_folder_path,
        job.manifest.packet_sha256,
        job.manifest_sha256,
    )
}

fn parse_commit_sha(stdout: &[u8]) -> Result<String, StepFailure> {
    let raw = String::from_utf8_lossy(stdout);
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.len() != 40 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StepFailure {
            error_code: "invalid_head_revision",
            detail: format!("git rev-parse returned invalid 40-hex commit SHA `{trimmed}`"),
        });
    }
    Ok(trimmed)
}

fn path_str(path: &Path) -> Result<String, StepFailure> {
    path.to_str().map(str::to_owned).ok_or_else(|| StepFailure {
        error_code: "non_utf8_path",
        detail: "executor filesystem path is not valid UTF-8".into(),
    })
}

fn sanitize_output(prefix: &str, out: &DriveIngestCommandOutput) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let snippet = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !stdout.trim().is_empty() {
        stdout.trim()
    } else {
        "no diagnostic output"
    };
    sanitize_line(
        &format!("{prefix} (exit {}): {snippet}", out.exit_code),
        480,
    )
}

fn sanitize_line(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "command failed".into()
    } else {
        trimmed.to_string()
    }
}
