//! Offline unit tests for `DrivePacketPodExecutor` over `MemoryFsClient` and scripted `IoClient`
//! subprocess doubles (covering `Plan`, `CandidateTest`, `PullRequest`, SHA-256 tamper rejection,
//! verification failure rollback/cleanup, cleared env policy, and `main`-updated detection).

use super::{
    DriveIngestCommandOutput, DriveIngestCommandRequest, DriveIngestExecutorConfig,
    DrivePacketPodExecutor,
};
use crate::drive_packet::{
    DrivePacketClaimedJob, DrivePacketKind, DrivePacketManifest, DrivePacketSettleOutcome,
};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::process::EnvPolicy;
use forge_core::io_client::IoClient;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct ScriptedProcess {
    calls: Arc<Mutex<Vec<DriveIngestCommandRequest>>>,
    replies: Arc<Mutex<VecDeque<Result<DriveIngestCommandOutput, String>>>>,
}

impl ScriptedProcess {
    fn push_ok(&self, stdout: &str) {
        self.replies
            .lock()
            .unwrap()
            .push_back(Ok(DriveIngestCommandOutput {
                exit_code: 0,
                stdout: stdout.as_bytes().to_vec(),
                stderr: Vec::new(),
            }));
    }

    fn push_exit(&self, code: i32, stderr: &str) {
        self.replies
            .lock()
            .unwrap()
            .push_back(Ok(DriveIngestCommandOutput {
                exit_code: code,
                stdout: Vec::new(),
                stderr: stderr.as_bytes().to_vec(),
            }));
    }

    fn recorded(&self) -> Vec<DriveIngestCommandRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl IoClient for ScriptedProcess {
    type Request = DriveIngestCommandRequest;
    type Response = DriveIngestCommandOutput;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.lock().unwrap().push(request);
        self.replies.lock().unwrap().pop_front().unwrap_or_else(|| {
            Ok(DriveIngestCommandOutput {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        })
    }
}

fn base_config() -> DriveIngestExecutorConfig {
    DriveIngestExecutorConfig {
        worker_id: "mac-mini-pod-0".into(),
        drive_mount_root: PathBuf::from("/mnt/google-drive"),
        repo_mirror_dir: PathBuf::from("/var/lib/forge/homelab-mirror.git"),
        scratch_worktree_root: PathBuf::from("/var/lib/forge/scratch-worktrees"),
        git_binary: "/usr/bin/git".into(),
        git_remote: "origin".into(),
        git_author_name: "Forge Mac Drive Bot".into(),
        git_author_email: "forge-mac-bot@homelab.local".into(),
        git_ssh_command: Some("ssh -i /run/secrets/git_ed25519 -o BatchMode=yes".into()),
        plan_commit_subdir: "docs/plans".into(),
        candidate_test_argv: vec![
            "cargo".into(),
            "test".into(),
            "--workspace".into(),
            "--lib".into(),
        ],
        pull_request_verify_argv: Some(vec!["cargo".into(), "check".into(), "--workspace".into()]),
        git_timeout_secs: 90,
        verify_timeout_secs: 600,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sample_job(manifest: DrivePacketManifest) -> DrivePacketClaimedJob {
    let manifest_sha256 = sha256_hex(&manifest.to_json_bytes().unwrap());
    DrivePacketClaimedJob {
        correlation_id: Uuid::parse_str("11111111-2222-4333-8444-555555555555").unwrap(),
        lease_token: Uuid::new_v4(),
        lease_expires_at_ms: 1_800_000_000_000,
        version: 2,
        last_seq: 2,
        current_stage: manifest.packet_kind.initial_stage().into(),
        manifest_sha256,
        manifest,
    }
}

#[test]
fn plan_packet_without_target_branch_verifies_drive_sha256_and_runs_zero_subprocesses() {
    let fs = MemoryFsClient::new();
    let plan_bytes = b"# Slice B Architecture Plan\n- JetStream consumer\n- Pod executor\n";
    fs.seed_file(
        "/mnt/google-drive/ide/slice-b-plan/PLAN_MANIFEST.md",
        plan_bytes,
    );
    let proc = ScriptedProcess::default();
    let executor =
        DrivePacketPodExecutor::new(base_config(), FsService::from_io(fs), proc.clone()).unwrap();

    let job = sample_job(DrivePacketManifest {
        schema_version: 1,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        packet_kind: DrivePacketKind::Plan,
        drive_folder_path: "ide/slice-b-plan".into(),
        drive_folder_id: Some("12RjFoRl7-n7Y_uKE__Z2RvSpaE7TJB62".into()),
        patch_file_name: None,
        bundle_file_name: None,
        manifest_file_name: Some("PLAN_MANIFEST.md".into()),
        packet_sha256: sha256_hex(plan_bytes),
        base_revision: None,
        target_branch: None,
        summary: "Validate staged Slice B architecture plan".into(),
    });

    let mut heartbeats = 0usize;
    let outcome = executor.execute_claimed_with_heartbeat(&job, &mut || heartbeats += 1);
    assert!(heartbeats >= 2);
    assert!(proc.recorded().is_empty());

    let DrivePacketSettleOutcome::Succeeded {
        final_stage,
        verified_file_name,
        pushed_branch,
        main_updated,
        steps,
        ..
    } = outcome
    else {
        panic!("expected Plan verification to succeed");
    };
    assert_eq!(final_stage, "drive.plan_ingested");
    assert_eq!(verified_file_name, "PLAN_MANIFEST.md");
    assert_eq!(pushed_branch, None);
    assert!(!main_updated);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].step_name, "verify_packet_sha256");
}

#[test]
fn candidate_test_runs_cleared_env_pipes_verified_patch_via_stdin_and_cleans_up_on_test_failure() {
    let fs = MemoryFsClient::new();
    let patch_bytes = b"diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n";
    fs.seed_file(
        "/mnt/google-drive/ide/slice-b-rc/candidate.patch",
        patch_bytes,
    );
    fs.seed_file(
        "/mnt/google-drive/ide/slice-b-rc/candidate-bundle.zip",
        b"PK\x03\x04bundle",
    );

    let proc = ScriptedProcess::default();
    // 1. git fetch, 2. worktree add, 3. apply --check, 4. apply --index
    for _ in 0..4 {
        proc.push_ok("");
    }
    // 5. cargo test fails with exit code 101!
    proc.push_exit(101, "test result: FAILED. 1 failed; 42 passed");
    // 6. cleanup worktree still runs!
    proc.push_ok("");

    let executor =
        DrivePacketPodExecutor::new(base_config(), FsService::from_io(fs), proc.clone()).unwrap();
    let job = sample_job(DrivePacketManifest {
        schema_version: 1,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        packet_kind: DrivePacketKind::CandidateTest,
        drive_folder_path: "ide/slice-b-rc".into(),
        drive_folder_id: None,
        patch_file_name: Some("candidate.patch".into()),
        bundle_file_name: Some("candidate-bundle.zip".into()),
        manifest_file_name: None,
        packet_sha256: sha256_hex(patch_bytes),
        base_revision: Some("ee58a1399edcca5fe5e2625ec973c2f9cab648a4".into()),
        target_branch: Some("rc/slice-b".into()),
        summary: "Run candidate test suite for Slice B".into(),
    });

    let outcome = executor.execute_claimed(&job);
    let DrivePacketSettleOutcome::Failed {
        final_stage,
        error_code,
        detail,
        steps,
    } = outcome
    else {
        panic!("expected failed candidate verification outcome");
    };
    assert_eq!(final_stage, "drive.candidate_test");
    assert_eq!(error_code, "candidate_verification_failed");
    assert!(detail.contains("101"));
    assert!(steps.iter().any(|s| s.step_name == "git_worktree_cleanup"));

    let calls = proc.recorded();
    assert_eq!(calls.len(), 6);
    // Verify zero-TOCTOU stdin patch piping and EnvPolicy::Cleared invariants.
    assert_eq!(calls[2].stdin.as_deref(), Some(&patch_bytes[..]));
    assert_eq!(calls[3].stdin.as_deref(), Some(&patch_bytes[..]));
    assert_eq!(
        calls[4].cwd,
        Some(PathBuf::from(
            "/var/lib/forge/scratch-worktrees/11111111-2222-4333-8444-555555555555"
        ))
    );
    let universal = calls[4].to_universal();
    match universal.env {
        EnvPolicy::Cleared { retain, set } => {
            assert!(retain.contains(&"PATH".to_string()));
            assert_eq!(
                set.get("GIT_TERMINAL_PROMPT").map(String::as_str),
                Some("0")
            );
            assert_eq!(
                set.get("GIT_CONFIG_NOSYSTEM").map(String::as_str),
                Some("1")
            );
            assert!(set.contains_key("GIT_SSH_COMMAND"));
        }
        other => panic!("expected EnvPolicy::Cleared, got {other:?}"),
    }
    // Crucially: git commit and git push never executed after verification failed!
    assert!(!calls.iter().any(|c| c.argv.iter().any(|a| a == "push")));
}

#[test]
fn pull_request_targeting_main_pushes_commit_with_trailers_and_flags_main_updated() {
    let fs = MemoryFsClient::new();
    let patch_bytes = b"diff --git a/src/lib.rs b/src/lib.rs\n";
    fs.seed_file(
        "/mnt/google-drive/ide/slice-b-pr/slice-b.patch",
        patch_bytes,
    );

    let proc = ScriptedProcess::default();
    let pushed_sha = "7c4a8d09ca3762af61e59520943dc26494f8941b";
    // fetch, worktree add, apply --check, apply --index, cargo check, commit
    for _ in 0..6 {
        proc.push_ok("");
    }
    // rev-parse HEAD
    proc.push_ok(&format!("{pushed_sha}\n"));
    // push origin HEAD:refs/heads/main
    proc.push_ok("");
    // cleanup worktree
    proc.push_ok("");

    let executor =
        DrivePacketPodExecutor::new(base_config(), FsService::from_io(fs), proc.clone()).unwrap();
    let job = sample_job(DrivePacketManifest {
        schema_version: 1,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        packet_kind: DrivePacketKind::PullRequest,
        drive_folder_path: "ide/slice-b-pr".into(),
        drive_folder_id: None,
        patch_file_name: Some("slice-b.patch".into()),
        bundle_file_name: None,
        manifest_file_name: None,
        packet_sha256: sha256_hex(patch_bytes),
        base_revision: Some("ee58a1399edcca5fe5e2625ec973c2f9cab648a4".into()),
        target_branch: Some("main".into()),
        summary: "Promote verified Slice B update to main".into(),
    });

    let outcome = executor.execute_claimed(&job);
    let DrivePacketSettleOutcome::Succeeded {
        final_stage,
        pushed_branch,
        result_revision,
        main_updated,
        ..
    } = outcome
    else {
        panic!("expected PullRequest push to main to succeed");
    };
    assert_eq!(final_stage, "drive.pull_request_pushed");
    assert_eq!(pushed_branch.as_deref(), Some("main"));
    assert_eq!(result_revision.as_deref(), Some(pushed_sha));
    assert!(main_updated);

    let calls = proc.recorded();
    let commit_call = calls
        .iter()
        .find(|c| c.argv.iter().any(|a| a == "commit"))
        .expect("expected git commit call");
    let msg_arg = commit_call.argv.last().unwrap();
    assert!(msg_arg.contains("Correlation-Id: 11111111-2222-4333-8444-555555555555"));
    assert!(msg_arg.contains("Packet-Kind: pull_request"));
    assert!(msg_arg.contains(&format!("Packet-Sha256: {}", sha256_hex(patch_bytes))));

    let push_call = calls
        .iter()
        .find(|c| c.argv.iter().any(|a| a == "push"))
        .expect("expected git push call");
    assert!(push_call.argv.contains(&"HEAD:refs/heads/main".to_string()));
}

#[test]
fn tampered_drive_file_sha256_fails_closed_before_spawning_any_subprocess() {
    let fs = MemoryFsClient::new();
    fs.seed_file(
        "/mnt/google-drive/ide/slice-b-tampered/slice-b.patch",
        b"tampered bytes on google drive",
    );
    let proc = ScriptedProcess::default();
    let executor =
        DrivePacketPodExecutor::new(base_config(), FsService::from_io(fs), proc.clone()).unwrap();

    let job = sample_job(DrivePacketManifest {
        schema_version: 1,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        packet_kind: DrivePacketKind::PullRequest,
        drive_folder_path: "ide/slice-b-tampered".into(),
        drive_folder_id: None,
        patch_file_name: Some("slice-b.patch".into()),
        bundle_file_name: None,
        manifest_file_name: None,
        packet_sha256: "f".repeat(64),
        base_revision: Some("ee58a1399edcca5fe5e2625ec973c2f9cab648a4".into()),
        target_branch: Some("main".into()),
        summary: "Tampered packet test".into(),
    });

    let outcome = executor.execute_claimed(&job);
    match outcome {
        DrivePacketSettleOutcome::Failed { error_code, .. } => {
            assert_eq!(error_code, "packet_sha256_mismatch");
        }
        other => panic!("expected packet_sha256_mismatch failure, got {other:?}"),
    }
    assert!(proc.recorded().is_empty());
}
