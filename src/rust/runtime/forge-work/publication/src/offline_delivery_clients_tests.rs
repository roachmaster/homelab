//! Offline coverage tests for `source_revision`, `publication_clients::{snapshot, git_repo}`,
//! `post_merge_provider`, and `delivery_ops`.

use std::path::Path;

use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::review_ports::{ReviewError, SnapshotPort};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::ci_contract::{LEGACY_PROFILE, SCOPED_PROFILE};
use crate::publication::durable_files::effective_uid;
use crate::publication::merge::MergeSourceSyncPort;
use crate::publication::post_merge_provider::PostMergeVerificationProvider;
use crate::publication::publication_clients::{
    CommandExecutor, GitRepositoryProvider, InspectedWorkspace, ProviderError, PublicationError,
    PublicationResult, SnapshotWorkspacesPort, WorkspaceSnapshotProvider,
};
use crate::publication::publication_config::parse_config;
use crate::publication::source_revision::{
    private_revision, VerifiedSourceSyncProvider, SOURCE_REVISION_MESSAGE, VERIFIED_REF,
};
use crate::publication::trusted_delivery::{DeliveryConfig, ForgeJenkinsPort};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;

struct ScriptExec {
    main_sha: String,
    tree_sha: String,
    cand_sha: String,
    verified_ref_out: String,
    fail_on: Option<&'static str>,
    ls_files: Vec<u8>,
}

impl CommandExecutor for ScriptExec {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        if let Some(bad) = self.fail_on {
            if argv.iter().any(|a| a == bad) {
                return Err(PublicationError::new("scripted_git_error"));
            }
        }
        if argv.iter().any(|a| a == "for-each-ref") {
            return Ok(self.verified_ref_out.clone().into_bytes());
        }
        if argv.iter().any(|a| a == "show") {
            return Ok(
                format!("{}\n{} {}\n", self.tree_sha, self.main_sha, self.cand_sha).into_bytes(),
            );
        }
        if argv.iter().any(|a| a == "ls-files") {
            return Ok(self.ls_files.clone());
        }
        if argv.iter().any(|a| a == "rev-parse") {
            return Ok(format!("{}\n", self.main_sha).into_bytes());
        }
        Ok(Vec::new())
    }
}

struct StubWsPort;
impl SnapshotWorkspacesPort for StubWsPort {
    fn inspect(&mut self, _: &Value) -> Result<InspectedWorkspace, ReviewError> {
        Err(ReviewError::Busy)
    }
}

struct StubGitArt;
impl crate::publication::artifact_source::GitArtifactGitPort for StubGitArt {
    fn run_git(&self, _: &Path, _: &[&str], _: f64) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

fn make_pub_cfg(root: &Path) -> crate::publication::publication_config::PublicationConfig {
    let worker = parse_worker_config(&json!({
        "worker_id": "worker-1",
        "owner": "fixture-owner",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": effective_uid(), "gid": 1001, "home": root.join("home")},
        "workspace_root": root.join("workspaces"),
        "state_root": root.join("state"),
        "projects": {"homelab": root.join("repo")},
        "profiles": {"codex-primary": {"backend": "codex", "model": "fixture", "modes": ["plan", "review"]}},
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    parse_config(
        &json!({
            "worker_config": root.join("w.json"),
            "repositories": {"homelab": "fixture/project"},
            "github_config_dir": root.join("home/.config/gh"),
        }),
        &worker,
        None,
    )
    .unwrap()
}

#[test]
fn source_revision_covers_sync_and_fail_closed_validation() {
    let root = std::env::temp_dir().join(format!("fpub-srev-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let cfg = make_pub_cfg(&root);
    let main_sha = "1".repeat(40);
    let tree_sha = "2".repeat(40);
    let cand_sha = "3".repeat(40);
    let merge_sha = "4".repeat(40);
    let prev_verified = "5".repeat(40);

    // private_revision empty, malformed, valid
    let mut git_empty = GitRepositoryProvider::new(
        cfg.clone(),
        Box::new(ScriptExec {
            main_sha: main_sha.clone(),
            tree_sha: tree_sha.clone(),
            cand_sha: cand_sha.clone(),
            verified_ref_out: String::new(),
            fail_on: None,
            ls_files: Vec::new(),
        }),
        None,
        None,
    );
    assert_eq!(private_revision(&mut git_empty, &repo).unwrap(), None);

    let mut git_bad = GitRepositoryProvider::new(
        cfg.clone(),
        Box::new(ScriptExec {
            main_sha: main_sha.clone(),
            tree_sha: tree_sha.clone(),
            cand_sha: cand_sha.clone(),
            verified_ref_out: "refs/heads/main bad".into(),
            fail_on: None,
            ls_files: Vec::new(),
        }),
        None,
        None,
    );
    assert!(private_revision(&mut git_bad, &repo).is_err());

    let mut git_ok = GitRepositoryProvider::new(
        cfg.clone(),
        Box::new(ScriptExec {
            main_sha: main_sha.clone(),
            tree_sha: tree_sha.clone(),
            cand_sha: cand_sha.clone(),
            verified_ref_out: format!("{VERIFIED_REF} {prev_verified}\n"),
            fail_on: None,
            ls_files: Vec::new(),
        }),
        None,
        None,
    );
    assert_eq!(
        private_revision(&mut git_ok, &repo).unwrap().as_deref(),
        Some(prev_verified.as_str())
    );

    let job = json!({"project_alias": "homelab"});
    let intent = json!({
        "merge_commit": merge_sha,
        "candidate_tree": tree_sha,
        "expected_main": main_sha,
        "candidate_commit": cand_sha,
    });
    let lease_ok = &|| Ok(());
    let lease_lost = &|| Err(PublicationError::new("lease_lost"));

    // Non-autonomous project collapses to SOURCE_REVISION_MESSAGE
    let mut provider = VerifiedSourceSyncProvider {
        config: cfg.clone(),
        git: git_ok,
    };
    let err = provider
        .synchronize(&json!({"project_alias": "other"}), &intent, lease_ok)
        .unwrap_err();
    assert!(matches!(err, ProviderError::Other(m) if m == SOURCE_REVISION_MESSAGE));

    // Lost lease -> collapses
    assert!(provider.synchronize(&job, &intent, lease_lost).is_err());

    // Malformed sha -> collapses
    assert!(provider
        .synchronize(&job, &json!({"merge_commit": "bad"}), lease_ok)
        .is_err());

    // Already matching verified ref -> Ok(()) immediately
    let mut provider_already = VerifiedSourceSyncProvider {
        config: cfg.clone(),
        git: GitRepositoryProvider::new(
            cfg.clone(),
            Box::new(ScriptExec {
                main_sha: main_sha.clone(),
                tree_sha: tree_sha.clone(),
                cand_sha: cand_sha.clone(),
                verified_ref_out: format!("{VERIFIED_REF} {merge_sha}\n"),
                fail_on: None,
                ls_files: Vec::new(),
            }),
            None,
            None,
        ),
    };
    provider_already
        .synchronize(&job, &intent, lease_ok)
        .unwrap();

    // Update path fails on post-read mismatch (verified_ref_out still prev_verified)
    assert!(provider.synchronize(&job, &intent, lease_ok).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn snapshot_create_inner_and_git_repo_cache_cover_branches() {
    let root = std::env::temp_dir().join(format!("fpub-snap-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("sub")).unwrap();
    std::fs::write(ws.join("sub/hello.txt"), b"hello world\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("hello.txt", ws.join("sub/rel_link")).unwrap();

    let mut snap = WorkspaceSnapshotProvider::new(
        Box::new(StubWsPort),
        Box::new(ScriptExec {
            main_sha: "1".repeat(40),
            tree_sha: "2".repeat(40),
            cand_sha: "3".repeat(40),
            verified_ref_out: String::new(),
            fail_on: None,
            ls_files: b"sub/hello.txt\0sub/rel_link\0sub/missing.txt\0".to_vec(),
        }),
    );
    // StubWsPort returns Busy on create
    assert!(snap.create(&json!({"workspace_digest": "abc"})).is_err());

    // Recover dirty git state + sync_agent_cache_clone
    let cfg = make_pub_cfg(&root);
    let clone = root.join("state/agent-branches/homelab/codex-primary/repo");
    std::fs::create_dir_all(clone.join(".git/rebase-merge")).unwrap();
    std::fs::write(clone.join(".git/MERGE_HEAD"), b"abc\n").unwrap();
    let mut git = GitRepositoryProvider::new(
        cfg,
        Box::new(ScriptExec {
            main_sha: "1".repeat(40),
            tree_sha: "2".repeat(40),
            cand_sha: "3".repeat(40),
            verified_ref_out: String::new(),
            fail_on: None,
            ls_files: Vec::new(),
        }),
        None,
        None,
    );
    let sha = git
        .sync_agent_cache_clone(
            "homelab",
            "codex-primary",
            "feature/agy",
            "https://example.invalid/repo.git",
            Some(&"1".repeat(40)),
            Some(&ws),
        )
        .unwrap();
    assert_eq!(sha, "1".repeat(40));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn post_merge_provider_validates_profiles_and_scopes() {
    let root = std::env::temp_dir().join(format!("fpub-pm-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let deliv_cfg_legacy = DeliveryConfig::parse(&json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "verification_profile": LEGACY_PROFILE,
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("gh"),
        "jenkins_binary": root.join("jenkins"),
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": root.join("jenkins.json"),
        "verifier": root.join("verify"),
    })).unwrap();
    let exec = || {
        Box::new(ScriptExec {
            main_sha: "1".repeat(40),
            tree_sha: "2".repeat(40),
            cand_sha: "3".repeat(40),
            verified_ref_out: String::new(),
            fail_on: None,
            ls_files: Vec::new(),
        })
    };
    assert!(PostMergeVerificationProvider::new(TrustedDeliveryPort::new(
        deliv_cfg_legacy.clone(),
        ForgeJenkinsPort::new(deliv_cfg_legacy, exec(), None),
        exec(),
        None
    ))
    .is_err());

    let mut deliv_scoped = DeliveryConfig::parse(&json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "verification_profile": SCOPED_PROFILE,
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("gh"),
        "jenkins_binary": root.join("jenkins"),
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": root.join("jenkins.json"),
        "verifier": root.join("verify"),
    })).unwrap();
    deliv_scoped.projects.clear();
    let mut pm = PostMergeVerificationProvider::new(TrustedDeliveryPort::new(
        deliv_scoped.clone(),
        ForgeJenkinsPort::new(deliv_scoped, exec(), None),
        exec(),
        None,
    ))
    .unwrap();
    // Missing/denied scope & lease fail closed
    assert!(
        crate::publication::post_merge::PostMergeProviderPort::prepare(
            &mut pm,
            &json!({}),
            &|| Ok(())
        )
        .is_err()
    );
    assert!(
        crate::publication::post_merge::PostMergeProviderPort::verify(
            &mut pm,
            &json!({}),
            &json!({}),
            &|| Ok(())
        )
        .is_err()
    );
    assert!(
        crate::publication::post_merge::PostMergeProviderPort::cancel(
            &mut pm,
            &json!({}),
            &json!({}),
            &|| Ok(())
        )
        .is_err()
    );
    let factory = crate::publication::post_merge_provider::PostMergeProviderFactory {
        config: make_pub_cfg(&root),
    };
    assert!(factory
        .create(exec(), exec(), std::sync::Arc::new(StubGitArt))
        .is_err());
    let _ = std::fs::remove_dir_all(&root);
}
