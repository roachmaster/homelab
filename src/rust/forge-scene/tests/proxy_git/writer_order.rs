//! The same projected Job consumer used by the installed writer, on two local Git clones.
use super::{git, World};
use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
use forge_core::task::Task;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::worker::workspace_sync::{
    CheckoutReceipt, WorkspaceJobOrder, WorkspaceWriterTask, WriterMessage,
};
use serde_json::json;
use uuid::Uuid;
const JOB: &str = "11200000-0000-4000-8000-000000000001";
const POD: &str = "11200000-0000-4000-8000-000000000002";

#[derive(Default)]
struct Rebase {
    git: World,
    remote_feature: String,
    proof: Option<CheckoutReceipt>,
}
impl Rebase {
    fn execute(&mut self) -> Result<(), String> {
        let f = self.git.fixture.as_ref().unwrap();
        self.remote_feature = git(
            f.git.as_ref(),
            &f.remote,
            &["rev-parse", "refs/heads/feature/codex"],
        );
        let lease = Uuid::new_v4();
        let payload = json!({"generation":1,"job_uid":JOB,"pod_uid":POD,"assignment":f.assignment,"kind":"Sync","main":f.main,"lease":lease,"repair":null});
        let bytes = serde_json::to_vec(&payload).unwrap();
        let order = WorkspaceJobOrder::read(
            &bytes[..],
            "workspace-job",
            "codex",
            &lease.to_string(),
            JOB,
            POD,
        )?;
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        match (WorkspaceWriterTask {
            git: f.git.as_ref(),
            fs: &fs,
            checkout: &f.repo,
            evidence: self.git.temp.as_deref().unwrap(),
            remote: f.remote.to_str().unwrap(),
            action: "prepare",
        })
        .run(order)?
        {
            WriterMessage::Prepared { checkout } if checkout.attempt.lease == lease => {
                self.proof = Some(checkout);
                Ok(())
            }
            other => Err(format!(
                "expected a prepared checkout for this lease, received {other:?}"
            )),
        }
    }
}
#[test]
fn the_installed_writer_rebases_both_fetched_references_in_the_assigned_checkout() {
    let steps=Steps::<Rebase>::new()
        .given("the proxy can fetch remote refs and rebase its persistent workspace",|w,_|w.git.seed())
        .when("main has advanced and the assigned feature branch carries compatible independent commits",|w,_|w.execute())
        .then("the proxy fetches the latest main and the latest assigned feature branch",|w,_|{
            let f=w.git.fixture.as_ref().unwrap();
            let proof=w.proof.as_ref().unwrap();
            ensure(proof.fetched_feature==w.remote_feature && proof.attempt.main_revision==f.main
                && git(f.git.as_ref(),&f.repo,&["rev-parse","refs/forge/observed-main"])==f.main &&
                git(f.git.as_ref(),&f.repo,&["rev-parse","refs/forge/observed-feature"])==w.remote_feature,"job recorded a different pair of fetched inputs")
        })
        .then("the feature branch is rebased cleanly onto main preserving the independent feature commits on top",|w,_|{
            let f=w.git.fixture.as_ref().unwrap();
            let proof=w.proof.as_ref().unwrap();
            ensure(git(f.git.as_ref(),&f.repo,&["rev-parse","HEAD^"])==f.main && git(f.git.as_ref(),&f.repo,&["rev-parse","HEAD"])==proof.candidate
                && git(f.git.as_ref(),&f.repo,&["show","-s","--format=%s","HEAD"])=="independent" &&
                git(f.git.as_ref(),&f.repo,&["status","--porcelain"]).is_empty(),"main ancestry or feature commit lost")
        })
        .then("the resulting source tree is allowed to differ from main by the agent's feature changes",|w,_|{
            let f=w.git.fixture.as_ref().unwrap();
            ensure(git(f.git.as_ref(),&f.repo,&["diff","--name-only",&f.main,"HEAD"])=="feature" && std::fs::read(f.repo.join("feature")).unwrap()==b"independent","independent delta missing")
        });
    verify_scenarios(
        include_str!("../../features/agent_proxy_workspace_sync.feature"),
        &steps,
        &["A clean rebase incorporates main and keeps the feature changes"],
    )
    .unwrap();
}

#[derive(Default)]
struct BranchOwner {
    git: World,
    branches: Vec<String>,
    rejected: bool,
}
#[test]
fn replacement_jobs_cannot_select_a_different_feature_branch() {
    let steps=Steps::<BranchOwner>::new()
        .given("Forge can bind an agent identity to one assigned feature branch",|w,_|w.git.seed())
        .when("the agent starts another task or a replacement worker takes over",|w,_|{
            let f=w.git.fixture.as_ref().unwrap();
            let fs=FsService::from_io(SystemFsClient::new(FsConfig::default()));
            for (index,branch) in ["feature/codex","feature/codex","feature/grok"].into_iter().enumerate(){
                let lease=Uuid::new_v4();
                let mut assignment=f.assignment.clone();
                assignment.branch=branch.into();
                let bytes=serde_json::to_vec(&json!({"generation":index+1,"job_uid":JOB,"pod_uid":POD,"assignment":assignment,"kind":"Sync","main":f.main,"lease":lease})).unwrap();
                let result=WorkspaceJobOrder::read(&bytes[..],"workspace-job","codex",&lease.to_string(),JOB,POD);
                if branch=="feature/grok" {
                    w.rejected=result.is_err();
                } else {
                    let outcome=(WorkspaceWriterTask{git:f.git.as_ref(),fs:&fs,checkout:&f.repo,evidence:w.git.temp.as_deref().unwrap(),remote:f.remote.to_str().unwrap(),action:"prepare"}).run(result?)?;
                    let WriterMessage::Prepared{checkout}=outcome else{return Err(format!("unexpected {outcome:?}"))};
                    w.branches.push(checkout.assigned_branch);
                }
            }
            Ok(())
        })
        .then("the worker uses the same assigned branch and an attempt to use another branch is rejected before checkout",|w,_|{
            let f=w.git.fixture.as_ref().unwrap();
            ensure(w.rejected && w.branches==["feature/codex","feature/codex"] &&
                git(f.git.as_ref(),&f.repo,&["symbolic-ref","--short","HEAD"])=="feature/codex" &&
                git(f.git.as_ref(),&f.repo,&["for-each-ref","--format=%(refname)","refs/heads/feature/grok"]).is_empty(),
                "replacement writer changed its persisted branch")
        });
    verify_scenarios(
        include_str!("../../features/forge_pipeline_branch_verification.feature"),
        &steps,
        &["Each agent works on one persistent feature branch"],
    )
    .unwrap();
}

#[test]
fn stopped_writer_supplies_self_contained_commit_and_tree_to_an_empty_verifier_checkout() {
    let mut world = Rebase::default();
    world.git.seed().unwrap();
    world.execute().unwrap();
    let checkout = world.proof.as_ref().unwrap();
    let receipt = checkout
        .bundle
        .as_ref()
        .expect("writer captured the candidate");
    let fixture = world.git.fixture.as_ref().unwrap();
    let root = world.git.temp.as_deref().unwrap();
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let bytes = receipt.read(&fs, &fixture.repo).unwrap();
    let input = root.join("verifier.bundle");
    std::fs::write(&input, bytes).unwrap();
    let verifier = root.join("verifier");
    git(
        fixture.git.as_ref(),
        root,
        &["init", "--bare", "--quiet", verifier.to_str().unwrap()],
    );
    git(
        fixture.git.as_ref(),
        &verifier,
        &[
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            input.to_str().unwrap(),
            "+refs/*:refs/forge-ci-import/*",
        ],
    );
    let tip = "refs/forge-ci-import/heads/feature/codex";
    assert_eq!(
        git(fixture.git.as_ref(), &verifier, &["rev-parse", tip]),
        checkout.candidate
    );
    assert_eq!(
        git(
            fixture.git.as_ref(),
            &verifier,
            &["rev-parse", &format!("{tip}^{{tree}}")]
        ),
        checkout.candidate_tree
    );
    git(
        fixture.git.as_ref(),
        &verifier,
        &["merge-base", "--is-ancestor", &fixture.main, tip],
    );
    assert_eq!(
        git(
            fixture.git.as_ref(),
            &verifier,
            &["show", &format!("{tip}:feature")]
        ),
        "independent"
    );
    assert_eq!(
        git(
            fixture.git.as_ref(),
            &fixture.remote,
            &["rev-parse", "refs/heads/feature/codex"]
        ),
        world.remote_feature
    );
    let stored = fixture.repo.join(".git/forge-verification.bundle");
    let mut changed = std::fs::read(&stored).unwrap();
    *changed.last_mut().unwrap() ^= 1;
    std::fs::write(&stored, changed).unwrap();
    assert!(receipt
        .read(&fs, &fixture.repo)
        .unwrap_err()
        .contains("differs"));
    std::fs::remove_file(&stored).unwrap();
    std::os::unix::fs::symlink(&input, &stored).unwrap();
    assert!(receipt.read(&fs, &fixture.repo).is_err());
}

#[test]
fn installed_writer_retains_edits_recorded_only_in_a_feature_merge() {
    let mut world = Rebase::default();
    world.git.seed().unwrap();
    let f = world.git.fixture.as_ref().unwrap();
    let g = f.git.as_ref();
    git(g, &f.repo, &["switch", "-c", "topic"]);
    super::save(g, &f.repo, "topic-only", "topic change");
    git(g, &f.repo, &["switch", "feature/codex"]);
    super::save(g, &f.repo, "first-parent", "feature change");
    git(g, &f.repo, &["merge", "--no-ff", "--no-commit", "topic"]);
    std::fs::write(f.repo.join("merge-only"), "integration edit").unwrap();
    git(g, &f.repo, &["add", "--", "merge-only"]);
    git(
        g,
        &f.repo,
        &["commit", "-qm", "integrate topic with an amendment"],
    );
    std::fs::write(f.repo.join("dirty"), "pending change").unwrap();

    world.execute().unwrap();
    let f = world.git.fixture.as_ref().unwrap();
    let proof = world.proof.as_ref().unwrap();
    for (path, expected) in [
        ("merge-only", "integration edit"),
        ("topic-only", "topic change"),
        ("first-parent", "feature change"),
        ("main-only", "new-main"),
        ("dirty", "pending change"),
    ] {
        assert_eq!(
            std::fs::read_to_string(f.repo.join(path)).ok().as_deref(),
            Some(expected),
            "{path}"
        );
    }
    assert_eq!(
        git(f.git.as_ref(), &f.repo, &["rev-parse", "HEAD^{tree}"]),
        proof.candidate_tree
    );
    git(
        f.git.as_ref(),
        &f.repo,
        &["merge-base", "--is-ancestor", &f.main, &proof.candidate],
    );
    assert_eq!(
        git(
            f.git.as_ref(),
            &f.remote,
            &["rev-parse", "refs/heads/feature/codex"]
        ),
        proof.fetched_feature
    );
}
