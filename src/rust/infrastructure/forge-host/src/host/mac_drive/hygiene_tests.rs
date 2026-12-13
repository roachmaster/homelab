//! Unit and local bare-mirror tests for idempotent Mac worker startup hygiene
//! (mirror `origin` remote + SSH deploy-key presence).

use super::{
    ensure_deploy_key, ensure_mac_drive_hygiene, ensure_mirror_remote, extract_ssh_identity_file,
    DeployKeyStatus, MacDriveHygieneError, MacDriveHygieneSpec, MacDriveWorkerConfig,
    MirrorRemoteEnsureOutcome,
};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_core::io_client::IoClient;
use forge_work::drive_packet::fresh_drive_uuid;
use forge_work::worker::drive_ingest::{
    DriveIngestCommandOutput, DriveIngestCommandRequest, SystemDriveIngestProcess,
};
use serde_json::json;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct ScriptedGit {
    replies: Arc<Mutex<VecDeque<DriveIngestCommandOutput>>>,
    calls: Arc<Mutex<Vec<DriveIngestCommandRequest>>>,
}

impl ScriptedGit {
    fn push(&self, exit_code: i32, stdout: &str, stderr: &str) {
        self.replies
            .lock()
            .unwrap()
            .push_back(DriveIngestCommandOutput {
                exit_code,
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            });
    }

    fn argvs(&self) -> Vec<Vec<String>> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.argv.clone())
            .collect()
    }
}

impl IoClient for ScriptedGit {
    type Request = DriveIngestCommandRequest;
    type Response = DriveIngestCommandOutput;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.lock().unwrap().push(request);
        Ok(self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(DriveIngestCommandOutput {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            }))
    }
}

fn sample_spec(expected_remote_url: Option<&str>) -> MacDriveHygieneSpec {
    MacDriveHygieneSpec {
        repo_mirror_dir: PathBuf::from("/var/lib/forge/homelab.git"),
        git_binary: "/usr/bin/git".into(),
        git_remote: "origin".into(),
        expected_remote_url: expected_remote_url.map(str::to_owned),
        git_ssh_command: Some(
            "/usr/bin/ssh -i /Users/op/.ssh/forge_mac_drive_ed25519 -o IdentitiesOnly=yes".into(),
        ),
        deploy_key_path: None,
        git_timeout_secs: 60,
    }
}

#[test]
fn mirror_remote_ensure_is_idempotent_and_repairs_missing_drifted_and_duplicated_origin() {
    let expected = "git@github.com:roachmaster/homelab.git";
    let spec = sample_spec(Some(expected));

    // 1. Already correctly configured -> Unchanged with zero mutating git commands.
    let proc = ScriptedGit::default();
    proc.push(0, &format!("{expected}\n"), "");
    let res = ensure_mirror_remote(&spec, &proc).unwrap();
    assert_eq!(
        res,
        MirrorRemoteEnsureOutcome::Unchanged {
            remote: "origin".into(),
            url: expected.into(),
        }
    );
    assert_eq!(proc.argvs().len(), 1);
    assert_eq!(
        proc.argvs()[0],
        vec![
            "/usr/bin/git",
            "--git-dir",
            "/var/lib/forge/homelab.git",
            "config",
            "--get-all",
            "remote.origin.url",
        ]
    );

    // 2. Missing origin -> runs `remote add`, then a second run is Unchanged with 1 read-only call.
    let proc_add = ScriptedGit::default();
    proc_add.push(1, "", ""); // config --get-all -> missing
    proc_add.push(0, "", ""); // remote add
    proc_add.push(0, &format!("{expected}\n"), ""); // second run inspect -> matches
    let first = ensure_mirror_remote(&spec, &proc_add).unwrap();
    assert_eq!(
        first,
        MirrorRemoteEnsureOutcome::Added {
            remote: "origin".into(),
            url: expected.into(),
        }
    );
    let second = ensure_mirror_remote(&spec, &proc_add).unwrap();
    assert_eq!(
        second,
        MirrorRemoteEnsureOutcome::Unchanged {
            remote: "origin".into(),
            url: expected.into(),
        }
    );
    assert_eq!(proc_add.argvs().len(), 3);
    assert_eq!(
        proc_add.argvs()[1],
        vec![
            "/usr/bin/git",
            "--git-dir",
            "/var/lib/forge/homelab.git",
            "remote",
            "add",
            "--",
            "origin",
            expected,
        ]
    );

    // 3. Drifted single URL -> runs `remote set-url` without duplicating.
    let proc_drift = ScriptedGit::default();
    proc_drift.push(0, "https://github.com/old/repo.git\n", "");
    proc_drift.push(0, "", "");
    let updated = ensure_mirror_remote(&spec, &proc_drift).unwrap();
    assert_eq!(
        updated,
        MirrorRemoteEnsureOutcome::Updated {
            remote: "origin".into(),
            previous_urls: vec!["https://github.com/old/repo.git".into()],
            url: expected.into(),
        }
    );
    assert_eq!(
        proc_drift.argvs()[1],
        vec![
            "/usr/bin/git",
            "--git-dir",
            "/var/lib/forge/homelab.git",
            "remote",
            "set-url",
            "--",
            "origin",
            expected,
        ]
    );

    // 4. Duplicate remote URLs -> collapses to a single entry via `config --replace-all`.
    let proc_dup = ScriptedGit::default();
    proc_dup.push(
        0,
        &format!("{expected}\nhttps://github.com/stale/repo.git\n"),
        "",
    );
    proc_dup.push(0, "", "");
    let dedup = ensure_mirror_remote(&spec, &proc_dup).unwrap();
    assert_eq!(
        dedup,
        MirrorRemoteEnsureOutcome::Deduplicated {
            remote: "origin".into(),
            previous_urls: vec![expected.into(), "https://github.com/stale/repo.git".into()],
            url: expected.into(),
        }
    );
    assert_eq!(
        proc_dup.argvs()[1],
        vec![
            "/usr/bin/git",
            "--git-dir",
            "/var/lib/forge/homelab.git",
            "config",
            "--replace-all",
            "remote.origin.url",
            expected,
        ]
    );

    // 5. Verification-only mode (expected_remote_url = None) reports missing or duplicated remotes.
    let verify_only = sample_spec(None);
    let proc_missing = ScriptedGit::default();
    proc_missing.push(1, "", "");
    assert_eq!(
        ensure_mirror_remote(&verify_only, &proc_missing).unwrap_err(),
        MacDriveHygieneError::MirrorRemoteMissing {
            remote: "origin".into()
        }
    );
}

#[test]
fn deploy_key_ensure_is_idempotent_and_detects_missing_empty_or_mismatched_keys() {
    let key_path = PathBuf::from("/Users/op/.ssh/forge_mac_drive_ed25519");
    let ssh_cmd = "/usr/bin/ssh -i /Users/op/.ssh/forge_mac_drive_ed25519 -o IdentitiesOnly=yes";
    assert_eq!(
        extract_ssh_identity_file(ssh_cmd).unwrap(),
        Some(key_path.clone())
    );
    assert_eq!(
        extract_ssh_identity_file("/usr/bin/ssh -o IdentityFile=/Users/op/.ssh/alt_key").unwrap(),
        Some(PathBuf::from("/Users/op/.ssh/alt_key"))
    );

    // Missing key is detected cleanly.
    let fs_empty = FsService::from_io(MemoryFsClient::new());
    assert_eq!(
        ensure_deploy_key(None, Some(ssh_cmd), &fs_empty).unwrap_err(),
        MacDriveHygieneError::DeployKeyMissing {
            path: key_path.clone()
        }
    );

    // Empty / whitespace-only key is rejected cleanly.
    let mem_blank = MemoryFsClient::new();
    mem_blank.seed_file(&key_path, b"   \n");
    let fs_blank = FsService::from_io(mem_blank);
    assert_eq!(
        ensure_deploy_key(None, Some(ssh_cmd), &fs_blank).unwrap_err(),
        MacDriveHygieneError::DeployKeyEmpty {
            path: key_path.clone()
        }
    );

    // Mismatched explicit deploy_key_path vs git_ssh_command -i is rejected.
    let mem_ok = MemoryFsClient::new();
    let key_bytes =
        b"-----BEGIN OPENSSH PRIVATE KEY-----\nTESTKEY\n-----END OPENSSH PRIVATE KEY-----\n";
    mem_ok.seed_file(&key_path, key_bytes);
    let fs_ok = FsService::from_io(mem_ok);
    assert_eq!(
        ensure_deploy_key(
            Some(Path::new("/Users/op/.ssh/different_key")),
            Some(ssh_cmd),
            &fs_ok,
        )
        .unwrap_err(),
        MacDriveHygieneError::DeployKeyPathMismatch {
            configured: PathBuf::from("/Users/op/.ssh/different_key"),
            ssh_command: key_path.clone(),
        }
    );

    // Present key succeeds idempotently (second run returns identical status and changes nothing).
    let first = ensure_deploy_key(Some(&key_path), Some(ssh_cmd), &fs_ok).unwrap();
    let second = ensure_deploy_key(Some(&key_path), Some(ssh_cmd), &fs_ok).unwrap();
    assert_eq!(
        first,
        DeployKeyStatus {
            path: key_path,
            byte_len: key_bytes.len(),
        }
    );
    assert_eq!(first, second);
}

#[test]
fn combined_hygiene_converges_real_bare_git_mirror_idempotently() {
    let tmp = std::env::temp_dir().join(format!("mac-drive-hygiene-{}", fresh_drive_uuid()));
    let mirror = tmp.join("homelab.git");
    let key_file = tmp.join("deploy_ed25519");
    std::fs::create_dir_all(&mirror).unwrap();
    std::fs::write(
        &key_file,
        "-----BEGIN OPENSSH PRIVATE KEY-----\nLOCAL-TEST\n-----END OPENSSH PRIVATE KEY-----\n",
    )
    .unwrap();

    // Initialize an actual bare mirror via SystemDriveIngestProcess (no network).
    let proc = SystemDriveIngestProcess;
    let init_req = DriveIngestCommandRequest::sanitized(
        vec![
            "git".into(),
            "init".into(),
            "--bare".into(),
            mirror.to_string_lossy().into_owned(),
        ],
        None,
        30,
        None,
    );
    let init_out = proc.execute(init_req).unwrap();
    assert_eq!(init_out.exit_code, 0, "git init --bare failed");

    let expected_url = "git@github.com:roachmaster/homelab.git";
    let cfg_json = json!({
        "worker_id": "mac-mini-hygiene-0",
        "dispatch_url": "http://127.0.0.1:18083/forge/v1/dispatch",
        "credential_file": "/run/secrets/drive-packet.token",
        "jetstream_url": "nats://127.0.0.1:14222",
        "jetstream_credential_dir": "/run/secrets/jetstream",
        "drive_mount_root": "/Volumes/ForgeSSD",
        "repo_mirror_dir": mirror.to_string_lossy(),
        "scratch_worktree_root": "/var/lib/forge/scratch",
        "git_binary": "git",
        "git_remote": "origin",
        "git_remote_url": expected_url,
        "git_ssh_command": format!("/usr/bin/ssh -i {} -o IdentitiesOnly=yes", key_file.display()),
        "deploy_key_path": key_file.to_string_lossy(),
        "candidate_test_argv": ["git", "status", "--short"],
    });
    let cfg = MacDriveWorkerConfig::from_json_bytes(cfg_json.to_string().as_bytes()).unwrap();
    let spec = cfg.hygiene_spec();

    let fs = FsService::from_io(forge_clients::fs::SystemFsClient::new(
        forge_clients::fs::FsConfig::default(),
    ));

    // Run 1: mirror has no `origin` -> adds it cleanly and confirms deploy key present.
    let run1 = ensure_mac_drive_hygiene(&spec, &fs, &proc).unwrap();
    assert_eq!(
        run1.mirror_remote,
        MirrorRemoteEnsureOutcome::Added {
            remote: "origin".into(),
            url: expected_url.into(),
        }
    );
    assert_eq!(run1.deploy_key.path, key_file);

    // Run 2: idempotent -> Unchanged, no duplicate origin entries in bare mirror config.
    let run2 = ensure_mac_drive_hygiene(&spec, &fs, &proc).unwrap();
    assert_eq!(
        run2.mirror_remote,
        MirrorRemoteEnsureOutcome::Unchanged {
            remote: "origin".into(),
            url: expected_url.into(),
        }
    );
    assert_eq!(run2.deploy_key, run1.deploy_key);

    // Simulate drift + duplicate URLs -> Run 3 collapses to single expected URL, Run 4 is Unchanged.
    let add_dup = DriveIngestCommandRequest::sanitized(
        vec![
            "git".into(),
            "--git-dir".into(),
            mirror.to_string_lossy().into_owned(),
            "config".into(),
            "--add".into(),
            "remote.origin.url".into(),
            "https://github.com/drifted/homelab.git".into(),
        ],
        None,
        30,
        None,
    );
    assert_eq!(proc.execute(add_dup).unwrap().exit_code, 0);

    let run3 = ensure_mac_drive_hygiene(&spec, &fs, &proc).unwrap();
    assert!(matches!(
        run3.mirror_remote,
        MirrorRemoteEnsureOutcome::Deduplicated { .. }
    ));

    let run4 = ensure_mac_drive_hygiene(&spec, &fs, &proc).unwrap();
    assert_eq!(
        run4.mirror_remote,
        MirrorRemoteEnsureOutcome::Unchanged {
            remote: "origin".into(),
            url: expected_url.into(),
        }
    );

    // Removing the deploy key causes startup hygiene to fail immediately with DeployKeyMissing.
    std::fs::remove_file(&key_file).unwrap();
    assert_eq!(
        ensure_mac_drive_hygiene(&spec, &fs, &proc).unwrap_err(),
        MacDriveHygieneError::DeployKeyMissing { path: key_file }
    );

    let _ = std::fs::remove_dir_all(&tmp);
}
