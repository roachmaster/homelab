//! Offline workspace-control credential and lease scenarios with a real bare Git remote.
use forge_clients::git::{GitClient, GitOps};
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, SystemProcessClient,
};
use forge_core::io_client::IoClient;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::worker::workspace_sync::{
    Assignment, CheckoutError, CheckoutReceipt, SyncAttempt, SyncScope, WorkspaceCheckout,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

#[derive(Default)]
struct World {
    temp: Option<PathBuf>,
    fixture: Option<GitFixture>,
    result: Option<Result<(), CheckoutError>>,
    main_refused: bool,
    before: String,
    candidate: String,
    proof: Option<CheckoutReceipt>,
}
impl Drop for World {
    fn drop(&mut self) {
        if let Some(dir) = &self.temp {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
struct GitFixture {
    remote: PathBuf,
    repo: PathBuf,
    other: PathBuf,
    git: Arc<dyn GitOps>,
    assignment: Assignment,
    main: String,
}
fn git(g: &dyn GitOps, dir: &Path, args: &[&str]) -> String {
    let mut cmd = vec![
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@forge.invalid",
    ];
    cmd.extend(args);
    String::from_utf8(g.run_bytes(dir, &cmd).unwrap())
        .unwrap()
        .trim()
        .into()
}
fn save(g: &dyn GitOps, repo: &Path, name: &str, value: &str) {
    fs::write(repo.join(name), value).unwrap();
    git(g, repo, &["add", "--", name]);
    git(g, repo, &["commit", "-qm", value]);
}
// The production checkout only admits absolute paths and pinned SSH. Model the
// HTTPS transport at the process port so a verified push must authenticate
// before the bare remote can see its refspec. No network or real token is used.
struct TokenTransport<'a> {
    fixture: &'a GitFixture,
    token: PathBuf,
    attempts: std::sync::atomic::AtomicUsize,
}
impl IoClient for TokenTransport<'_> {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;

    fn execute(&self, request: ProcessRequest) -> Result<ProcessResponse, ProcessError> {
        if request.argv.iter().any(|arg| arg == "push") {
            self.attempts
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            authenticate(self.fixture, &self.token).map_err(ProcessError::InvalidRequest)?;
        }
        SystemProcessClient::default().execute(request)
    }
}

fn authenticate(f: &GitFixture, token: &Path) -> Result<(), String> {
    let mut request = f.git.build_request(
        &f.repo,
        &[
            "-c",
            "credential.helper=",
            "-c",
            r#"credential.https://github.com.helper=!f() { echo username=x-access-token; printf 'password='; cat "$TOKEN_FILE"; echo; }; f"#,
            "credential",
            "fill",
        ],
        None,
    );
    let EnvPolicy::Cleared { set, .. } = &mut request.env else {
        return Err("expected isolated Git credentials".into());
    };
    set.insert("TOKEN_FILE".into(), token.display().to_string());
    request.stdin =
        StdinPolicy::Bytes(b"url=https://github.com/roachmaster/homelab.git\n\n".to_vec());
    let response = SystemProcessClient::default()
        .execute(request)
        .map_err(|_| "Git credential lookup failed")?;
    let expected = format!("password=synthetic-{}", f.assignment.scope.agent);
    ensure(
        response.status.code() == Some(0)
            && response
                .stdout
                .split(|b| *b == b'\n')
                .any(|line| line == expected.as_bytes()),
        "missing or cross-agent GitHub credential",
    )
}

impl World {
    fn seed(&mut self) -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("forge-git-edge-{}", Uuid::new_v4()));
        fs::create_dir(&root).map_err(|e| e.to_string())?;
        self.temp = Some(root.clone());
        let remote = root.join("remote.git");
        let repo = root.join("proxy");
        let other = root.join("other");
        let g: Arc<dyn GitOps> = Arc::new(GitClient::default());
        git(
            g.as_ref(),
            &root,
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                remote.to_str().unwrap(),
            ],
        );
        git(
            g.as_ref(),
            &root,
            &["clone", remote.to_str().unwrap(), other.to_str().unwrap()],
        );
        save(g.as_ref(), &other, "common", "base");
        git(g.as_ref(), &other, &["push", "origin", "HEAD:main"]);
        git(g.as_ref(), &other, &["switch", "-c", "feature/codex"]);
        save(g.as_ref(), &other, "feature", "independent");
        git(
            g.as_ref(),
            &other,
            &["push", "origin", "HEAD:feature/codex"],
        );
        git(g.as_ref(), &other, &["switch", "main"]);
        save(g.as_ref(), &other, "main-only", "new-main");
        git(g.as_ref(), &other, &["push", "origin", "main"]);
        let main = git(g.as_ref(), &other, &["rev-parse", "HEAD"]);
        git(g.as_ref(), &other, &["switch", "feature/codex"]);
        git(
            g.as_ref(),
            &root,
            &[
                "clone",
                "--branch",
                "feature/codex",
                remote.to_str().unwrap(),
                repo.to_str().unwrap(),
            ],
        );
        let hook = remote.join("hooks/update");
        fs::write(&hook, b"#!/bin/sh\ntest \"$1\" != refs/heads/main\n").unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o700)).unwrap();
        self.fixture = Some(GitFixture {
            remote,
            repo,
            other,
            git: g,
            main,
            assignment: Assignment {
                scope: SyncScope {
                    owner: "mission-control".into(),
                    project: "homelab".into(),
                    agent: "codex".into(),
                },
                namespace: "cicd".into(),
                claim: "forge-codex-proxy-smoke-workspace".into(),
                branch: "feature/codex".into(),
            },
        });
        Ok(())
    }
    fn writer<'a>(fixture: &'a GitFixture, root: &Path) -> GitClient<TokenTransport<'a>> {
        GitClient::with_default_policy(TokenTransport {
            fixture,
            token: root.join("run/forge-github/token"),
            attempts: Default::default(),
        })
    }
    fn run(&mut self, race: bool) -> Result<(), String> {
        let f = self.fixture.as_ref().unwrap();
        let files = forge_clients::fs::FsService::from_io(forge_clients::fs::SystemFsClient::new(
            forge_clients::fs::FsConfig::default(),
        ));
        let writer = Self::writer(f, self.temp.as_ref().unwrap());
        let token = &writer.client().token;
        fs::create_dir_all(token.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(token, "synthetic-muse").map_err(|e| e.to_string())?;
        let attempts = || {
            writer
                .client()
                .attempts
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        let checkout = WorkspaceCheckout::new(
            &writer,
            &files,
            f.repo.clone(),
            f.remote.display().to_string(),
            f.assignment.clone(),
        )
        .unwrap();
        fs::write(f.repo.join("dirty"), "saved edit").unwrap();
        let proof = checkout
            .prepare(SyncAttempt {
                scope: f.assignment.scope.clone(),
                lease: Uuid::new_v4(),
                main_revision: f.main.clone(),
            })
            .map_err(|e| format!("{e:?}"))?;
        for (path, expected) in [
            ("dirty", "saved edit"),
            ("feature", "independent"),
            ("main-only", "new-main"),
        ] {
            ensure(
                fs::read_to_string(f.repo.join(path)).unwrap() == expected,
                "rebase lost an edit",
            )?;
        }
        self.before = git(
            f.git.as_ref(),
            &f.remote,
            &["rev-parse", "refs/heads/feature/codex"],
        );
        ensure(
            self.before == proof.fetched_feature,
            "wrong original feature ref",
        )?;
        self.candidate = proof.candidate.clone();
        let denied = ReceiptReader(None, None);
        ensure(
            checkout.publish_verified(&proof, &denied).is_err(),
            "published without verification",
        )?;
        ensure(
            git(
                f.git.as_ref(),
                &f.remote,
                &["rev-parse", "refs/heads/feature/codex"],
            ) == self.before,
            "rejected verification changed the remote",
        )?;
        ensure(attempts() == 0, "unverified push reached the transport")?;
        let verified = ReceiptReader(Some(proof.clone()), None);
        ensure(
            checkout.publish_verified(&proof, &verified).is_err(),
            "published with another agent's token",
        )?;
        ensure(
            git(
                f.git.as_ref(),
                &f.remote,
                &["rev-parse", "refs/heads/feature/codex"],
            ) == self.before,
            "wrong-agent credential changed the remote",
        )?;
        ensure(
            attempts() == 1,
            "wrong-agent push did not reach authentication",
        )?;
        fs::write(token, "synthetic-codex").map_err(|e| e.to_string())?;
        let result = checkout.publish_verified(
            &proof,
            &ReceiptReader(Some(proof.clone()), race.then_some(f)),
        );
        ensure(
            attempts() == 2,
            "expected a second push with the owning agent token",
        )?;
        if race {
            self.before = git(f.git.as_ref(), &f.other, &["rev-parse", "HEAD"]);
        }
        self.result = Some(result);
        self.proof = Some(proof);
        self.main_refused = f
            .git
            .run_bytes(
                &f.repo,
                &["push", f.remote.to_str().unwrap(), "HEAD:refs/heads/main"],
            )
            .is_err();
        Ok(())
    }
}
struct ReceiptReader<'a>(Option<CheckoutReceipt>, Option<&'a GitFixture>);
impl IoClient for ReceiptReader<'_> {
    type Request = CheckoutReceipt;
    type Response = ();
    type Error = String;
    fn execute(&self, request: CheckoutReceipt) -> Result<(), String> {
        if self.0.as_ref() == Some(&request) {
            if let Some(f) = self.1 {
                save(f.git.as_ref(), &f.other, "other-writer", "concurrent");
                git(
                    f.git.as_ref(),
                    &f.other,
                    &["push", "origin", "HEAD:feature/codex"],
                );
            }

            Ok(())
        } else {
            Err("no protected receipt for candidate".into())
        }
    }
}
#[test]
fn workspace_control_token_publication_preserves_feature_leases() {
    let steps=Steps::<World>::new()
        .given("an agent proxy can fetch remote refs and push only its assigned feature branch with lease checks",|w,_|w.seed())
        .given("the Git remote can compare the proxy's expected lease ref against the current remote branch head",|w,_|w.seed())
        .when("the rebased feature branch passes hermetic checks and the remote branch tip matches the fetched lease",|w,_|w.run(false))
        .when("another commit lands on the remote feature branch before the proxy pushes",|w,_|w.run(true))
        .then("the Git remote accepts the updated feature branch tip and rejects any direct push to main",|w,_|{
            let f=w.fixture.as_ref().unwrap();
            ensure(w.result==Some(Ok(())) && w.main_refused && git(f.git.as_ref(),&f.remote,&["rev-parse","refs/heads/main"])==f.main &&
                git(f.git.as_ref(),&f.remote,&["rev-parse","refs/heads/feature/codex"])==w.candidate,"remote did not preserve main and accept the verified tip")
        })
        .then("the remote rejects the stale lease push and the proxy re-fetches before synchronizing again",|w,_|{
            let f=w.fixture.as_ref().unwrap();
            ensure(w.result==Some(Err(CheckoutError::StaleFeatureLease{expected:w.proof.as_ref().unwrap().fetched_feature.clone(), observed:w.before.clone()})) &&
                git(f.git.as_ref(),&f.repo,&["rev-parse","refs/forge/observed-feature"])==w.before &&
                git(f.git.as_ref(),&f.remote,&["rev-parse","refs/heads/feature/codex"])==w.before,"stale lease overwrote the other writer or did not refetch")
        });
    assert_eq!(
        verify(
            include_str!("../features/forge_edge_agent_proxies_git_remote.feature"),
            &steps
        )
        .unwrap()
        .scenarios,
        2
    );
}

#[test]
fn stale_feature_push_preserves_both_writers_and_requires_fresh_verification() {
    let mut world = World::default();
    world.seed().unwrap();
    world.run(true).unwrap();
    let f = world.fixture.as_ref().unwrap();
    let old = world.proof.as_ref().unwrap();
    let files = forge_clients::fs::FsService::from_io(forge_clients::fs::SystemFsClient::new(
        forge_clients::fs::FsConfig::default(),
    ));
    let writer = World::writer(f, world.temp.as_ref().unwrap());
    let checkout = WorkspaceCheckout::new(
        &writer,
        &files,
        f.repo.clone(),
        f.remote.to_str().unwrap().into(),
        f.assignment.clone(),
    )
    .unwrap();
    let next = checkout
        .prepare(SyncAttempt {
            scope: old.attempt.scope.clone(),
            main_revision: old.attempt.main_revision.clone(),
            lease: Uuid::new_v4(),
        })
        .unwrap();
    assert_eq!(next.fetched_feature, world.before);
    assert_ne!(next.attempt.lease, old.attempt.lease);
    assert_ne!(next.candidate_tree, old.candidate_tree);

    let stale_approval = ReceiptReader(Some(old.clone()), None);
    assert!(
        matches!(checkout.publish_verified(&next, &stale_approval), Err(CheckoutError::Operational(reason)) if reason == "no protected receipt for candidate")
    );
    assert_eq!(
        git(
            f.git.as_ref(),
            &f.remote,
            &["rev-parse", "refs/heads/feature/codex"]
        ),
        world.before
    );

    checkout
        .publish_verified(&next, &ReceiptReader(Some(next.clone()), None))
        .unwrap();
    let feature_ref = "refs/heads/feature/codex";
    assert_eq!(
        git(f.git.as_ref(), &f.remote, &["rev-parse", feature_ref]),
        next.candidate
    );
    assert_eq!(
        git(f.git.as_ref(), &f.remote, &["rev-parse", "refs/heads/main"]),
        f.main
    );
    git(
        f.git.as_ref(),
        &f.remote,
        &["merge-base", "--is-ancestor", &f.main, feature_ref],
    );
    for (path, contents) in [
        ("other-writer", "concurrent"),
        ("dirty", "saved edit"),
        ("feature", "independent"),
        ("main-only", "new-main"),
    ] {
        assert_eq!(
            git(
                f.git.as_ref(),
                &f.remote,
                &["show", &format!("{feature_ref}:{path}")]
            ),
            contents
        );
    }
}

#[test]
fn fresh_clone_and_two_conflicted_commits_resume_or_abort_against_the_original_checkpoint() {
    for abort in [false, true] {
        let mut world = World::default();
        world.seed().unwrap();
        let f = world.fixture.as_mut().unwrap();
        // Advance main through an authorized fixture preparation. Reinstate the
        // protected-main hook before either proxy attempt has access to Git.
        let hook = f.remote.join("hooks/update");
        fs::rename(&hook, hook.with_extension("paused")).unwrap();
        git(f.git.as_ref(), &f.other, &["switch", "main"]);
        save(f.git.as_ref(), &f.other, "common", "main edit");
        git(f.git.as_ref(), &f.other, &["push", "origin", "main"]);
        f.main = git(f.git.as_ref(), &f.other, &["rev-parse", "HEAD"]);
        fs::rename(hook.with_extension("paused"), hook).unwrap();
        git(f.git.as_ref(), &f.other, &["switch", "feature/codex"]);
        save(f.git.as_ref(), &f.other, "common", "feature edit one");
        save(f.git.as_ref(), &f.other, "common", "feature edit two");
        git(
            f.git.as_ref(),
            &f.other,
            &["push", "origin", "HEAD:feature/codex"],
        );
        let original = git(f.git.as_ref(), &f.other, &["rev-parse", "HEAD"]);
        let new = f.repo.with_file_name("fresh-workspace");
        let files = forge_clients::fs::FsService::from_io(forge_clients::fs::SystemFsClient::new(
            forge_clients::fs::FsConfig::default(),
        ));
        let make = || {
            WorkspaceCheckout::new(
                f.git.as_ref(),
                &files,
                new.clone(),
                f.remote.to_str().unwrap().into(),
                f.assignment.clone(),
            )
            .unwrap()
        };
        let a = SyncAttempt {
            scope: f.assignment.scope.clone(),
            lease: Uuid::new_v4(),
            main_revision: f.main.clone(),
        };
        let first = make().prepare(a.clone()).unwrap_err();
        assert!(
            matches!(first,CheckoutError::Conflict(c) if c.paths==["common"] && c.main_revision==f.main && c.feature_revision==original)
        );
        fs::write(new.join("common"), "resolved first").unwrap();
        git(f.git.as_ref(), &new, &["add", "--", "common"]);
        let second = make().resume(a.clone()).unwrap_err();
        assert!(
            matches!(second,CheckoutError::Conflict(c) if c.paths==["common"] && c.feature_revision==original)
        );
        let wrong = SyncAttempt {
            lease: Uuid::new_v4(),
            ..a.clone()
        };
        assert!(make().abort_repair(&wrong).is_err());
        if abort {
            assert_eq!(make().abort_repair(&a).unwrap(), original);
            assert_eq!(git(f.git.as_ref(), &new, &["rev-parse", "HEAD"]), original);
            assert_eq!(
                fs::read_to_string(new.join("common")).unwrap(),
                "feature edit two"
            );
            assert_eq!(git(f.git.as_ref(), &new, &["status", "--porcelain"]), "");
        } else {
            fs::write(new.join("common"), "resolved second").unwrap();
            git(f.git.as_ref(), &new, &["add", "--", "common"]);
            let proof = make().resume(a).unwrap();
            assert_eq!(
                fs::read_to_string(new.join("common")).unwrap(),
                "resolved second"
            );
            assert_eq!(
                fs::read_to_string(new.join("main-only")).unwrap(),
                "new-main"
            );
            assert_eq!(proof.checkpoint, original);
            assert_eq!(
                git(
                    f.git.as_ref(),
                    &f.remote,
                    &["rev-parse", "refs/heads/feature/codex"]
                ),
                original
            );
        }
    }
}

#[test]
fn persistent_checkout_cannot_redirect_publication_through_local_git_configuration() {
    let mut world = World::default();
    world.seed().unwrap();
    let f = world.fixture.as_ref().unwrap();
    let files = forge_clients::fs::FsService::from_io(forge_clients::fs::SystemFsClient::new(
        forge_clients::fs::FsConfig::default(),
    ));
    let checkout = WorkspaceCheckout::new(
        f.git.as_ref(),
        &files,
        f.repo.clone(),
        f.remote.to_str().unwrap().into(),
        f.assignment.clone(),
    )
    .unwrap();
    git(
        f.git.as_ref(),
        &f.repo,
        &["config", "--local", "remote.origin.pushurl", "/invalid"],
    );
    let attempt = SyncAttempt {
        scope: f.assignment.scope.clone(),
        lease: Uuid::new_v4(),
        main_revision: f.main.clone(),
    };
    assert!(
        matches!(checkout.prepare(attempt),Err(CheckoutError::Operational(m)) if m.contains("configuration"))
    );
    assert!(git(f.git.as_ref(), &f.repo, &["for-each-ref", "refs/forge"]).is_empty());
}

#[path = "proxy_git/writer_order.rs"]
mod writer_order;

#[path = "proxy_git/interrupted_writer.rs"]
mod interrupted_writer;
