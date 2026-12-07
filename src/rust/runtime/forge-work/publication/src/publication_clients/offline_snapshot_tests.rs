//! Direct offline tests for `publication_clients::snapshot`, `git_prepare`, and `parent_environment`.

use std::path::Path;

use serde_json::{json, Value};
use uuid::Uuid;

use super::snapshot::read_no_follow;
use super::*;
use crate::publication::durable_files::effective_uid;

struct StubExec {
    ls_files: Vec<u8>,
}

impl CommandExecutor for StubExec {
    fn execute(
        &mut self,
        argv: &[String],
        _: &[(String, String)],
        _: Option<&Path>,
        _: Option<&[u8]>,
        _: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.iter().any(|a| a == "ls-files") {
            return Ok(self.ls_files.clone());
        }
        Ok(Vec::new())
    }
}

struct StubWs;
impl SnapshotWorkspacesPort for StubWs {
    fn inspect(&mut self, _: &Value) -> Result<InspectedWorkspace, ReviewError> {
        Err(ReviewError::Busy)
    }
}

#[test]
fn snapshot_create_inner_covers_files_symlinks_deletions_and_guards() {
    let root = std::env::temp_dir().join(format!("fpub-sni-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("sub")).unwrap();
    std::fs::write(ws.join("sub/good.txt"), b"hello world\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            ws.join("sub/good.txt"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::os::unix::fs::symlink("good.txt", ws.join("sub/rel")).unwrap();
    }

    let mut provider = WorkspaceSnapshotProvider::new(
        Box::new(StubWs),
        Box::new(StubExec {
            ls_files: b"sub/good.txt\0sub/rel\0sub/deleted.txt\0".to_vec(),
        }),
    );
    let mut files = Vec::new();
    provider
        .create_inner(&ws, &"a".repeat(64), &mut files)
        .unwrap();
    assert_eq!(files.len(), 2);
    assert!(files[0].executable || files[1].executable);

    // Parent symlink rejection & non-UTF8 / relative traversal rejection
    let mut bad_files = Vec::new();
    provider.execute = Box::new(StubExec {
        ls_files: b"\xff\0".to_vec(),
    });
    assert!(provider
        .create_inner(&ws, &"a".repeat(64), &mut bad_files)
        .is_err());

    provider.execute = Box::new(StubExec {
        ls_files: b"../escape\0".to_vec(),
    });
    assert!(provider
        .create_inner(&ws, &"a".repeat(64), &mut bad_files)
        .is_err());

    // Symlink in parent directory rejected
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(ws.join("sub"), ws.join("linked_dir")).unwrap();
        provider.execute = Box::new(StubExec {
            ls_files: b"linked_dir/good.txt\0".to_vec(),
        });
        assert!(provider
            .create_inner(&ws, &"a".repeat(64), &mut bad_files)
            .is_err());
    }

    // read_no_follow truncates at limit and rejects symlink
    assert_eq!(
        read_no_follow(&ws.join("sub/good.txt"), 5).unwrap(),
        b"hello"
    );
    assert!(read_no_follow(&ws.join("sub/rel"), 100).is_err());

    // parent_environment contains expected deterministic env keys
    let worker = crate::worker::config::parse_config(&json!({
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
    let pub_cfg = crate::publication::publication_config::parse_config(
        &json!({
            "worker_config": root.join("w.json"),
            "repositories": {"homelab": "fixture/project"},
            "github_config_dir": root.join("home/.config/gh"),
        }),
        &worker,
        None,
    )
    .unwrap();
    let env = parent_environment(&pub_cfg);
    assert!(env.iter().any(|(k, _)| k == "GH_CONFIG_DIR"));
    let _ = std::fs::remove_dir_all(&root);
}
