use crate::worker::review_ports::{ReviewSnapshot, SnapshotFileData};
use serde_json::json;

use super::github::urlencode;
use super::*;

#[test]
fn guard_rejects_private_and_token_material() {
    assert_eq!(
        artifact_guard("src/.env.production", b"x")
            .unwrap_err()
            .code(),
        "private_or_generated_artifact"
    );
    assert!(artifact_guard("src/.env.example", b"x").is_ok());
    assert_eq!(
        artifact_guard("home/.config/gh/hosts.yml", b"x")
            .unwrap_err()
            .code(),
        "private_or_generated_artifact"
    );
    let key = concat!(
        "-----BEGIN OPENSSH ",
        "PRIVATE KEY-----\nAAAAB3NzaC1yc2EAAAADAQABAAABAQC7\nrest"
    )
    .as_bytes();
    assert_eq!(
        artifact_guard("src/a.txt", key).unwrap_err().code(),
        "private_key_artifact"
    );
    let token = format!("ghp_{}", "Ab1x".repeat(9));
    assert_eq!(
        artifact_guard("src/a.txt", token.as_bytes())
            .unwrap_err()
            .code(),
        "access_token_artifact"
    );
    // A placeholder of repeated glyphs is not a token.
    let placeholder = format!("ghp_{}", "a".repeat(36));
    assert!(artifact_guard("src/a.txt", placeholder.as_bytes()).is_ok());
    assert!(artifact_guard("src/main.rs", b"fn main() {}").is_ok());
}

#[test]
fn safe_paths() {
    assert!(safe_relative("a/b.rs").is_ok());
    assert_eq!(
        safe_relative("../x").unwrap_err().code(),
        "unsafe_artifact_path"
    );
    assert_eq!(
        safe_relative("a/.git/config").unwrap_err().code(),
        "unsafe_artifact_path"
    );
    assert_eq!(
        safe_relative("/abs").unwrap_err().code(),
        "unsafe_artifact_path"
    );
    assert!(safe_link("a/b.rs", "../c.rs").is_ok());
    assert_eq!(
        safe_link("a.rs", "../x").unwrap_err().code(),
        "unsafe_artifact_symlink"
    );
    assert_eq!(
        safe_link("a/b.rs", "../../x").unwrap_err().code(),
        "unsafe_artifact_symlink"
    );
}

#[test]
fn branch_names() {
    let job = json!({"publication_id": "123e4567-e89b-42d3-a456-426614174000"});
    assert_eq!(
        branch_name(&job, None).unwrap(),
        "forge/task-123e4567-e89b-42d3-a456-426614174000"
    );
    let explicit = json!({"branch_name": "feature/x", "publication_id": "123e4567-e89b-42d3-a456-426614174000"});
    assert_eq!(branch_name(&explicit, None).unwrap(), "feature/x");
    let main =
        json!({"branch_name": "main", "publication_id": "123e4567-e89b-42d3-a456-426614174000"});
    assert_eq!(
        branch_name(&main, None).unwrap_err().code(),
        "invalid_publication_identity"
    );
}

#[test]
fn command_runner_bounds_output_and_status() {
    let mut executor = ProcessCommandExecutor::default();
    let out = executor
        .execute(
            &["/bin/echo".to_string(), "hello".to_string()],
            &[],
            None,
            None,
            10.0,
        )
        .unwrap();
    assert_eq!(out, b"hello\n");
    let failed = executor.execute(
        &[
            "/bin/sh".to_string(),
            "-c".to_string(),
            "exit 3".to_string(),
        ],
        &[],
        None,
        None,
        10.0,
    );
    assert_eq!(failed.unwrap_err().code(), "publication_command_failed");
    let missing = executor.execute(&["/nonexistent/binary".to_string()], &[], None, None, 10.0);
    assert_eq!(
        missing.unwrap_err().code(),
        "publication_command_unavailable"
    );
}

#[test]
fn command_executor_maps_truncation_and_unconfirmed_cleanup_over_memory_client() {
    let double = forge_clients::process::boot::memory::MemoryProcessClient::new();
    double.push_exit(0, b"git-ok\n", b"");
    double.push_truncated(
        forge_clients::process::ExitStatus::Exited(0),
        vec![b'x'; 32],
        Vec::new(),
        true,
        false,
    );
    double.push_timeout(Duration::from_secs(10), true);
    double.push_timeout(Duration::from_secs(10), false);
    double.push_response(ProcessResponse {
        status: forge_clients::process::ExitStatus::Exited(0),
        stdout: Vec::new(),
        stderr: Vec::new(),
        timed_out: false,
        stdout_truncated: false,
        stderr_truncated: false,
        cleanup_confirmed: false,
    });

    let mut executor = ProcessCommandExecutor::new(double.clone());
    let argv = vec!["/usr/bin/git".to_string(), "status".to_string()];
    let env = vec![("PATH".to_string(), "/usr/bin".to_string())];

    assert_eq!(
        executor
            .execute(&argv, &env, Some(Path::new("/repo")), Some(b"in"), 10.0)
            .unwrap(),
        b"git-ok\n"
    );
    assert_eq!(
        executor
            .execute(&argv, &env, None, None, 10.0)
            .unwrap_err()
            .code(),
        "publication_command_output_limit"
    );
    assert_eq!(
        executor
            .execute(&argv, &env, None, None, 10.0)
            .unwrap_err()
            .code(),
        "publication_command_timeout"
    );
    assert_eq!(
        executor
            .execute(&argv, &env, None, None, 10.0)
            .unwrap_err()
            .code(),
        "publication_launcher_uncertain"
    );
    assert_eq!(
        executor
            .execute(&argv, &env, None, None, 10.0)
            .unwrap_err()
            .code(),
        "publication_launcher_uncertain"
    );

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 5);
    assert_eq!(
        recorded[0].stdio,
        StdioPolicy::Capture {
            max_stdout: Some(MAX_COMMAND_OUTPUT),
            max_stderr: Some(MAX_COMMAND_OUTPUT),
            discard_stderr: false,
        }
    );
    assert_eq!(
        recorded[0].teardown,
        TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        }
    );
    assert_eq!(recorded[0].cwd, Some(PathBuf::from("/repo")));
    assert_eq!(recorded[0].stdin, StdinPolicy::Bytes(b"in".to_vec()));
}

#[test]
fn urlencode_matches_quote_plus() {
    let query = urlencode(&[("head", "owner:feature/x".to_string())]);
    assert_eq!(query, "head=owner%3Afeature%2Fx");
}

#[test]
fn prepare_builds_a_real_candidate_clone() {
    // A full ephemeral prepare against a real local git
    // repository: clone, base check, snapshot write,
    // commit, main merge, verify.
    let root = std::env::temp_dir().join(format!("forge-pub-clients-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let canonical = root.join("canonical");
    let run = |argv: &[&str], cwd: Option<&Path>| -> Vec<u8> {
        let mut executor = ProcessCommandExecutor::default();
        let env: Vec<(String, String)> = vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("GIT_AUTHOR_NAME".into(), "Forge Test".into()),
            ("GIT_COMMITTER_NAME".into(), "Forge Test".into()),
            ("GIT_AUTHOR_EMAIL".into(), "forge@example.test".into()),
            ("GIT_COMMITTER_EMAIL".into(), "forge@example.test".into()),
        ];
        executor
            .execute(
                &argv.iter().map(|part| part.to_string()).collect::<Vec<_>>(),
                &env,
                cwd,
                None,
                30.0,
            )
            .unwrap()
    };
    run(
        &[
            "/usr/bin/git",
            "init",
            "--quiet",
            "-b",
            "main",
            canonical.to_str().unwrap(),
        ],
        None,
    );
    std::fs::write(canonical.join("file.txt"), "base\n").unwrap();
    run(
        &[
            "/usr/bin/git",
            "-C",
            canonical.to_str().unwrap(),
            "add",
            "--all",
        ],
        None,
    );
    run(
        &[
            "/usr/bin/git",
            "-C",
            canonical.to_str().unwrap(),
            "commit",
            "--quiet",
            "-m",
            "base",
        ],
        None,
    );
    let base = String::from_utf8(run(
        &[
            "/usr/bin/git",
            "-C",
            canonical.to_str().unwrap(),
            "rev-parse",
            "HEAD",
        ],
        None,
    ))
    .unwrap()
    .trim()
    .to_string();

    let worker = crate::worker::config::WorkerConfig {
        worker_id: "worker-1".to_string(),
        owner: "owner".to_string(),
        database: crate::worker::config_profile::DatabaseConfig {
            host: PathBuf::from("/run/postgresql"),
            port: 5432,
            name: "forge".to_string(),
            user: "forge".to_string(),
            reconciler_user: "forge_coding_reconciler".to_string(),
            passfile: None,
        },
        account: crate::worker::config_profile::AccountConfig {
            user: "forge".to_string(),
            uid: 1000,
            gid: 1000,
            home: root.join("home"),
        },
        workspace_root: root.join("workspaces"),
        state_root: root.join("state"),
        projects: vec![("homelab".to_string(), canonical.clone())],
        profiles: Vec::new(),
        binaries: Vec::new(),
        allow_implement: false,
        usage: None,
        autonomous_projects: vec!["homelab".to_string()],
        codex_session_ttl_seconds: 3600,
        usage_only_profiles: Vec::new(),
        external_reviews: false,
        grok_transport: "headless-v1".to_string(),
        resource_profile: "forge-native".to_string(),
        build_results_root: None,
        source_path: None,
    };
    let raw = json!({
        "worker_config": "/srv/worker.json",
        "repositories": {"homelab": "roachmaster/homelab"},
        "github_config_dir": root.join("home").join(".config/gh").to_string_lossy(),
    });
    let config = crate::publication::publication_config::parse_config(&raw, &worker, None).unwrap();
    let canonical_text = canonical.to_string_lossy().into_owned();
    let mut provider = GitRepositoryProvider::new(
        config,
        Box::new(ProcessCommandExecutor::default()),
        Some(Box::new(move |_| canonical_text.clone())),
        None,
    );
    let publication_id = "123e4567-e89b-42d3-a456-426614174000";
    let job = json!({
        "publication_id": publication_id,
        "task_id": "123e4567-e89b-42d3-a456-426614174001",
        "attempt_id": "123e4567-e89b-42d3-a456-426614174002",
        "base_revision": base,
        "workspace_digest": "digest-1",
        "project_alias": "homelab",
    });
    let snapshot = ReviewSnapshot {
        files: vec![
            SnapshotFileData {
                path: "file.txt".to_string(),
                kind: "file".to_string(),
                data: b"changed\n".to_vec(),
                executable: false,
            },
            SnapshotFileData {
                path: "new.txt".to_string(),
                kind: "file".to_string(),
                data: b"new\n".to_vec(),
                executable: false,
            },
        ],
        workspace_digest: "digest-1".to_string(),
    };
    let (repository, head) = provider.prepare(&job, &snapshot).unwrap();
    assert_ne!(head, base);
    let shown = String::from_utf8(run(
        &[
            "/usr/bin/git",
            "-C",
            repository.to_str().unwrap(),
            "show",
            &format!("{head}:file.txt"),
        ],
        None,
    ))
    .unwrap();
    assert_eq!(shown, "changed\n");
    let tree = String::from_utf8(run(
        &[
            "/usr/bin/git",
            "-C",
            repository.to_str().unwrap(),
            "ls-tree",
            "--name-only",
            &head,
        ],
        None,
    ))
    .unwrap();
    assert!(tree.contains("new.txt"));
    provider.verify(&repository, &head).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn prepared_candidate_replays_or_preserves_conflict_evidence() {
    for conflict in [false, true] {
        // A full ephemeral prepare against a real local git
        // repository: clone, base check, snapshot write,
        // commit, main merge, verify.
        let root = std::env::temp_dir().join(format!(
            "forge-pub-replay-{}-{conflict}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let canonical = root.join("canonical");
        let run = |argv: &[&str], cwd: Option<&Path>| -> Vec<u8> {
            let mut executor = ProcessCommandExecutor::default();
            let env: Vec<(String, String)> = vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("GIT_AUTHOR_NAME".into(), "Forge Test".into()),
                ("GIT_COMMITTER_NAME".into(), "Forge Test".into()),
                ("GIT_AUTHOR_EMAIL".into(), "forge@example.test".into()),
                ("GIT_COMMITTER_EMAIL".into(), "forge@example.test".into()),
            ];
            executor
                .execute(
                    &argv.iter().map(|part| part.to_string()).collect::<Vec<_>>(),
                    &env,
                    cwd,
                    None,
                    30.0,
                )
                .unwrap()
        };
        run(
            &[
                "/usr/bin/git",
                "init",
                "--quiet",
                "-b",
                "main",
                canonical.to_str().unwrap(),
            ],
            None,
        );
        std::fs::write(canonical.join("file.txt"), "base\n").unwrap();
        run(
            &[
                "/usr/bin/git",
                "-C",
                canonical.to_str().unwrap(),
                "add",
                "--all",
            ],
            None,
        );
        run(
            &[
                "/usr/bin/git",
                "-C",
                canonical.to_str().unwrap(),
                "commit",
                "--quiet",
                "-m",
                "base",
            ],
            None,
        );
        let base = String::from_utf8(run(
            &[
                "/usr/bin/git",
                "-C",
                canonical.to_str().unwrap(),
                "rev-parse",
                "HEAD",
            ],
            None,
        ))
        .unwrap()
        .trim()
        .to_string();

        let worker = crate::worker::config::WorkerConfig {
            worker_id: "worker-1".to_string(),
            owner: "owner".to_string(),
            database: crate::worker::config_profile::DatabaseConfig {
                host: PathBuf::from("/run/postgresql"),
                port: 5432,
                name: "forge".to_string(),
                user: "forge".to_string(),
                reconciler_user: "forge_coding_reconciler".to_string(),
                passfile: None,
            },
            account: crate::worker::config_profile::AccountConfig {
                user: "forge".to_string(),
                uid: 1000,
                gid: 1000,
                home: root.join("home"),
            },
            workspace_root: root.join("workspaces"),
            state_root: root.join("state"),
            projects: vec![("homelab".to_string(), canonical.clone())],
            profiles: Vec::new(),
            binaries: Vec::new(),
            allow_implement: false,
            usage: None,
            autonomous_projects: vec!["homelab".to_string()],
            codex_session_ttl_seconds: 3600,
            usage_only_profiles: Vec::new(),
            external_reviews: false,
            grok_transport: "headless-v1".to_string(),
            resource_profile: "forge-native".to_string(),
            build_results_root: None,
            source_path: None,
        };
        let raw = json!({
            "worker_config": "/srv/worker.json",
            "repositories": {"homelab": "roachmaster/homelab"},
            "github_config_dir": root.join("home").join(".config/gh").to_string_lossy(),
        });
        let config =
            crate::publication::publication_config::parse_config(&raw, &worker, None).unwrap();
        let canonical_text = canonical.to_string_lossy().into_owned();
        let mut provider = GitRepositoryProvider::new(
            config,
            Box::new(ProcessCommandExecutor::default()),
            Some(Box::new(move |_| canonical_text.clone())),
            None,
        );
        let publication_id = "123e4567-e89b-42d3-a456-426614174000";
        let job = json!({
            "publication_id": publication_id,
            "task_id": "123e4567-e89b-42d3-a456-426614174001",
            "attempt_id": "123e4567-e89b-42d3-a456-426614174002",
            "base_revision": base,
            "workspace_digest": "digest-1",
            "project_alias": "homelab",
        });
        let snapshot = ReviewSnapshot {
            files: vec![
                SnapshotFileData {
                    path: "file.txt".to_string(),
                    kind: "file".to_string(),
                    data: b"changed\n".to_vec(),
                    executable: false,
                },
                SnapshotFileData {
                    path: "new.txt".to_string(),
                    kind: "file".to_string(),
                    data: b"new\n".to_vec(),
                    executable: false,
                },
            ],
            workspace_digest: "digest-1".to_string(),
        };
        let main_file = if conflict { "file.txt" } else { "upstream.txt" };
        std::fs::write(canonical.join(main_file), "upstream\n").unwrap();
        run(&["/usr/bin/git", "add", "--all"], Some(&canonical));
        run(
            &["/usr/bin/git", "commit", "--quiet", "-m", "advance main"],
            Some(&canonical),
        );
        let main = run(&["/usr/bin/git", "rev-parse", "HEAD"], Some(&canonical));
        let first = provider.prepare_inner(&job, &snapshot, true);
        if conflict {
            let first = first.unwrap_err();
            let ProviderError::Publication(PublicationError::Conflict(conflict)) = first else {
                panic!("expected a source conflict, got {first:?}");
            };
            assert_eq!(conflict.conflict_paths, ["file.txt"]);
            assert_eq!(
                conflict.integration_base,
                String::from_utf8_lossy(&main).trim()
            );
            let receipt = provider
                .config
                .state_root()
                .join(publication_id)
                .join("prepared-source.json");
            let bytes = std::fs::read(&receipt).unwrap();
            let evidence: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(evidence["conflict_paths"], json!(["file.txt"]));
            assert_eq!(
                evidence["candidate_commit"],
                conflict.candidate_commit.as_str()
            );
            assert_eq!(
                evidence["authored_commit"],
                conflict.authored_commit.as_str()
            );

            let replay = provider.prepare_inner(&job, &snapshot, true).unwrap_err();
            let ProviderError::Publication(PublicationError::Conflict(replayed)) = replay else {
                panic!("expected the saved source conflict, got {replay:?}");
            };
            assert_eq!(replayed, conflict);
            assert_eq!(std::fs::read(receipt).unwrap(), bytes);
        } else {
            let (repository, head) = first.unwrap();
            assert_eq!(
                provider.prepare_inner(&job, &snapshot, true).unwrap(),
                (repository.clone(), head.clone())
            );
            assert_eq!(
                std::fs::read(repository.join("upstream.txt")).unwrap(),
                b"upstream\n"
            );
            assert_eq!(
                std::fs::read(repository.join("file.txt")).unwrap(),
                b"changed\n"
            );
            provider.verify(&repository, &head).unwrap();
            std::fs::write(repository.join("untracked.txt"), b"dirty").unwrap();
            let error = provider.prepare_inner(&job, &snapshot, true).unwrap_err();
            assert!(
                matches!(&error, ProviderError::Publication(PublicationError::Code(code))
                    if code == "verified_source_changed"),
                "expected the dirty candidate to be rejected, got {error:?}"
            );
        }
        assert_eq!(
            run(&["/usr/bin/git", "rev-parse", "HEAD"], Some(&canonical)),
            main
        );
        assert!(run(&["/usr/bin/git", "status", "--porcelain"], Some(&canonical)).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn workspace_pr_reconciles_a_lost_create_response_and_replay() {
    use std::collections::VecDeque;

    struct GitHub(VecDeque<(&'static str, PublicationResult<Value>)>);

    impl CommandExecutor for GitHub {
        fn execute(
            &mut self,
            argv: &[String],
            _env: &[(String, String)],
            _cwd: Option<&Path>,
            data: Option<&[u8]>,
            _timeout_seconds: f64,
        ) -> PublicationResult<Vec<u8>> {
            let (method, result) = self.0.pop_front().expect("unexpected GitHub request");
            assert_eq!(argv[5], method);
            if method == "POST" {
                assert_eq!(argv[8], "repos/fixture/project/pulls");
                let body: Value = serde_json::from_slice(data.unwrap()).unwrap();
                assert_eq!(body["head"], "feature/codex");
                assert_eq!(body["base"], "main");
                assert_eq!(body["draft"], false);
            } else {
                assert!(argv[8].contains("state=all&head=fixture%3Afeature%2Fcodex&base=main"));
                assert!(data.is_none());
            }
            result.map(|body| serde_json::to_vec(&body).unwrap())
        }
    }

    let worker = crate::worker::config::parse_config(&json!({
        "worker_id": "fixture-worker",
        "owner": "fixture-owner",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge", "user": "fixture"},
        "account": {"user": "fixture", "uid": 1000, "gid": 1000, "home": "/srv/home"},
        "workspace_root": "/srv/workspaces",
        "state_root": "/srv/state",
        "projects": {"homelab": "/srv/source"},
        "profiles": {"codex-primary": {"backend": "codex", "model": "fixture", "modes": ["plan"]}},
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let config = crate::publication::publication_config::parse_config(
        &json!({
            "worker_config": "/srv/worker.json",
            "repositories": {"homelab": "fixture/project"},
            "github_config_dir": "/srv/home/.config/gh",
        }),
        &worker,
        None,
    )
    .unwrap();

    let workspace = crate::event_delivery::WorkspacePvcReady {
        owner: "fixture-owner".into(),
        project: "homelab".into(),
        agent: "codex".into(),
        namespace: "cicd".into(),
        claim: "forge-codex-proxy-smoke-workspace".into(),
        lease: ::uuid::Uuid::new_v4(),
        branch: "feature/codex".into(),
        head_sha: "a".repeat(40),
    };
    let item = ::uuid::Uuid::new_v4();
    let open = json!({
        "number": 24,
        "state": "open",
        "html_url": "https://github.com/fixture/project/pull/24",
        "head": {"ref": workspace.branch, "sha": workspace.head_sha, "repo": {"full_name": "fixture/project"}},
        "base": {"ref": "main", "repo": {"full_name": "fixture/project"}},
    });
    let mut merged = open.clone();
    merged["state"] = json!("closed");
    merged["merged_at"] = json!("2026-12-13T00:00:00Z");
    let mut stale = open.clone();
    stale["head"]["sha"] = json!("b".repeat(40));

    let mut client = GitHubPullRequestClient::new(
        config,
        Box::new(GitHub(VecDeque::from([
            ("GET", Ok(json!([]))),
            ("POST", Err(PublicationError::new("lost_response"))),
            ("GET", Ok(json!([open]))),
            ("GET", Ok(json!([merged]))),
            ("GET", Ok(json!([stale]))),
        ]))),
    );
    let prepare = |client: &mut GitHubPullRequestClient| {
        use crate::event_delivery::StageOneArtifactRef;
        client.prepare_workspace_pr_ready(
            workspace.clone(),
            item,
            "c".repeat(40),
            StageOneArtifactRef {
                locator: "artifact/unit".into(),
                sha256: "d".repeat(64),
            },
            StageOneArtifactRef {
                locator: "artifact/component".into(),
                sha256: "e".repeat(64),
            },
        )
    };
    let first = prepare(&mut client).unwrap();
    let replay = prepare(&mut client).unwrap();
    assert_eq!(first.to_payload().unwrap(), replay.to_payload().unwrap());
    assert_eq!(first.subject(), "forge.workspaces.pr-ready.codex");
    let crate::event_delivery::DeliveryKind::WorkspacePrReady(ready) = first.kind else {
        panic!("expected PR-ready");
    };
    assert_eq!(ready.pr_number, 24);
    assert_eq!(
        client
            .reconcile_workspace_pr(&workspace, item)
            .unwrap_err()
            .code(),
        "pull_request_identity_changed"
    );
}
