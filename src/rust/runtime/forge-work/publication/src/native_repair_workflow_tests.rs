use super::*;
use crate::publication::publication::tests::{config, job};
use crate::publication::publication_clients::ProcessCommandExecutor;
use crate::worker::review_job::gate_manifest_sha256;
use std::os::unix::fs::DirBuilderExt;

const MERGE: &str = "123e4567-e89b-42d3-a456-426614174051";
const BUILD_ACTION: &str = "123e4567-e89b-42d3-a456-426614174052";

struct BuildReference;

impl RepairNativeCiPort for BuildReference {
    fn build_reference(&mut self, job: &Value) -> RepairResult<Value> {
        assert_eq!(job["merge_id"], MERGE);
        Ok(build())
    }
}

fn build() -> Value {
    json!({"build_number": 17, "action_id": BUILD_ACTION})
}

fn allow() -> RepairResult<()> {
    Ok(())
}

fn git_provider(config: &PublicationConfig, remote: &Path) -> GitRepositoryProvider {
    let remote = remote.to_string_lossy().into_owned();
    GitRepositoryProvider::new(
        config.clone(),
        Box::new(ProcessCommandExecutor::default()),
        Some(Box::new(move |alias| {
            assert_eq!(alias, "homelab");
            remote.clone()
        })),
        None,
    )
}

fn git(git: &mut GitRepositoryProvider, repository: Option<&Path>, args: &[&str]) -> String {
    git.git_text(repository, args, false, 15.0)
        .unwrap_or_else(|error| panic!("fixture Git operation {args:?} failed: {error}"))
}

fn commit(git_runner: &mut GitRepositoryProvider, repository: &Path, message: &str) -> String {
    git(git_runner, Some(repository), &["add", "--all", "--", "."]);
    git(
        git_runner,
        Some(repository),
        &["commit", "--quiet", "--no-gpg-sign", "-m", message],
    );
    git(git_runner, Some(repository), &["rev-parse", "HEAD"])
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("forge-native-repair-{}", Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    _scratch: Scratch,
    provider: BranchFirstRepairProvider,
    job: Value,
    reviewed: PathBuf,
    base: String,
    main: String,
    candidate: String,
}

impl Fixture {
    fn new(conflict: bool) -> Self {
        let scratch = Scratch::new();
        let canonical = scratch.0.join("canonical");
        let mut config = config();
        config.worker.state_root = scratch.0.join("state");
        config.worker.projects = vec![("homelab".to_string(), canonical.clone())];
        let mut git_runner = git_provider(&config, &canonical);
        git(
            &mut git_runner,
            None,
            &[
                "init",
                "--quiet",
                "--initial-branch=main",
                &canonical.to_string_lossy(),
            ],
        );
        std::fs::write(canonical.join("common.txt"), b"original line\n").unwrap();
        let base = commit(&mut git_runner, &canonical, "base");

        let mut candidates = ReviewedCandidateProvider::new(
            config.state_root(),
            json!(config.checks),
            json!(config.required_hosted_checks),
            config.jenkins_verification_profile.clone(),
            config.worker.projects.iter().cloned().collect(),
            Box::new(git_provider(&config, &canonical)),
            None,
        );
        let mut job = job();
        let review = candidates
            .directory(job["review_id"].as_str().unwrap())
            .unwrap();
        std::fs::create_dir_all(&review).unwrap();
        let reviewed = review.join("repository");
        git(
            &mut git_runner,
            None,
            &[
                "clone",
                "--quiet",
                "--no-local",
                "--no-checkout",
                "--",
                &canonical.to_string_lossy(),
                &reviewed.to_string_lossy(),
            ],
        );
        git(
            &mut git_runner,
            Some(&reviewed),
            &["checkout", "--quiet", "--detach", &base],
        );
        std::fs::write(reviewed.join("author-only.txt"), b"author retained\n").unwrap();
        if conflict {
            std::fs::write(reviewed.join("common.txt"), b"author line\n").unwrap();
            std::fs::write(canonical.join("common.txt"), b"main line\n").unwrap();
        }
        let candidate = commit(&mut git_runner, &reviewed, "candidate");
        std::fs::write(canonical.join("main-only.txt"), b"main retained\n").unwrap();
        let main = commit(&mut git_runner, &canonical, "main advance");
        let tree =
            crate::worker::review_candidate::tree_map(&mut git_runner, &reviewed, &candidate)
                .unwrap();
        let gate_source = gate_source_digest(&tree, &config.jenkins_verification_profile);
        let gate = gate_manifest_sha256(
            &json!(config.checks),
            &json!(config.required_hosted_checks),
            Some(&gate_source),
        );
        job["candidate_commit"] = json!(candidate);
        job["integration_base"] = json!(main);
        job["base_revision"] = json!(base);
        job["gate_manifest_sha256"] = json!(gate);
        job["merge_id"] = json!(MERGE);
        candidates
            .record(
                &job,
                &json!({
                    "review_id": job["review_id"],
                    "task_id": job["task_id"],
                    "attempt_id": job["attempt_id"],
                    "candidate_commit": candidate,
                    "workspace_digest": job["workspace_digest"],
                    "gate_source_sha256": gate_source,
                    "gate_manifest_sha256": gate,
                    "checks_passed": true,
                    "native_ci": {"build_number": 17},
                }),
            )
            .unwrap();
        let provider = BranchFirstRepairProvider::new(
            config,
            git_runner,
            candidates,
            Box::new(BuildReference),
        );
        Self {
            _scratch: scratch,
            provider,
            job,
            reviewed,
            base,
            main,
            candidate,
        }
    }

    fn revision(&mut self, repository: &Path) -> String {
        git(
            &mut self.provider.git,
            Some(repository),
            &["rev-parse", "HEAD"],
        )
    }

    fn parents(&mut self, repository: &Path) -> Vec<String> {
        git(
            &mut self.provider.git,
            Some(repository),
            &["show", "-s", "--format=%P", "HEAD"],
        )
        .split_whitespace()
        .map(str::to_string)
        .collect()
    }

    fn prepare_merge(&mut self) -> Value {
        self.provider
            .prepare(&self.job, &self.main, &mut allow)
            .unwrap()
    }

    fn local_prepare(&mut self) -> Value {
        self.provider
            .prepare_local(
                &self.job,
                &self.reviewed,
                Some(&json!({"candidate_commit": self.candidate})),
                &build(),
                &mut allow,
            )
            .unwrap()
    }
}

#[test]
fn approved_merge_conflict_produces_a_separate_unapproved_seed_and_preserves_original_evidence() {
    let mut fixture = Fixture::new(true);
    let original_id = fixture.job["review_id"].as_str().unwrap().to_string();
    let original = fixture.provider.candidates.read(&original_id).unwrap();
    let outcome = fixture.prepare_merge();

    assert_eq!(outcome["reason"], "merge_main_requires_reverification");
    assert_eq!(outcome["tested_candidate_commit"], fixture.candidate);
    assert_eq!(outcome["integration_base"], fixture.main);
    assert_eq!(outcome["build"], build());
    assert_eq!(outcome["no_merge_confirmed"], true);
    assert_eq!(
        outcome["delivery_failure"]["conflict_paths"],
        json!(["common.txt"])
    );
    assert_eq!(outcome["findings"][0]["path"], "common.txt");
    assert_eq!(
        outcome["findings"][0]["evidence_digest"],
        outcome["evidence_digest"]
    );
    let seed_id = outcome["source_review_id"].as_str().unwrap();
    assert_ne!(seed_id, original_id);
    let seed = fixture
        .provider
        .candidates
        .directory(seed_id)
        .unwrap()
        .join("repository");
    let manifest = fixture.provider.candidates.read(seed_id).unwrap();
    assert_eq!(manifest["candidate_commit"], outcome["candidate_commit"]);
    assert_eq!(
        manifest["gate_manifest_sha256"],
        outcome["gate_manifest_sha256"]
    );
    assert_eq!(manifest["checks_passed"], false);
    assert_eq!(manifest["repair_requires_new_workspace"], true);
    assert!(manifest.get("native_ci").is_none());
    let mut acquire = fixture.job.clone();
    acquire["review_id"] = json!(seed_id);
    acquire["candidate_commit"] = outcome["candidate_commit"].clone();
    acquire["gate_manifest_sha256"] = outcome["gate_manifest_sha256"].clone();
    assert_eq!(
        fixture
            .provider
            .candidates
            .acquire(&acquire)
            .unwrap_err()
            .to_string(),
        "publication error: review_authorization_changed"
    );

    assert_eq!(
        fixture.parents(&seed),
        [fixture.candidate.clone(), fixture.main.clone()]
    );
    let conflict = std::fs::read_to_string(seed.join("common.txt")).unwrap();
    assert!(conflict.contains("<<<<<<< HEAD\n"));
    assert!(conflict.contains("author line\n"));
    assert!(conflict.contains("main line\n"));
    assert_eq!(
        std::fs::read(seed.join("author-only.txt")).unwrap(),
        b"author retained\n"
    );
    assert_eq!(
        std::fs::read(seed.join("main-only.txt")).unwrap(),
        b"main retained\n"
    );
    assert_eq!(
        fixture.provider.candidates.read(&original_id).unwrap(),
        original
    );
    let reviewed = fixture.reviewed.clone();
    assert_eq!(fixture.revision(&reviewed), fixture.candidate);
    assert_eq!(fixture.prepare_merge(), outcome);
}

#[test]
fn local_repair_replaces_the_candidate_once_and_retains_the_tested_workspace() {
    let mut fixture = Fixture::new(false);
    let outcome = fixture.local_prepare();
    assert_eq!(outcome["conflict_paths"], json!([]));
    let reviewed = fixture.reviewed.clone();
    let original = reviewed.parent().unwrap().join("repository.tested");
    let install = reviewed.parent().unwrap().join("local-seed-install.json");
    let receipt = parse_private_json(&install).unwrap();
    assert_eq!(receipt["tested_candidate"], fixture.candidate);
    assert_eq!(receipt["current_main"], fixture.main);
    assert_eq!(receipt["candidate_commit"], outcome["candidate_commit"]);
    assert_eq!(fixture.revision(&original), fixture.candidate);
    assert_eq!(fixture.revision(&reviewed), outcome["candidate_commit"]);
    assert_eq!(
        fixture.parents(&reviewed),
        [fixture.candidate.clone(), fixture.main.clone()]
    );
    assert_eq!(
        std::fs::read(reviewed.join("main-only.txt")).unwrap(),
        b"main retained\n"
    );
    assert!(!original.join("main-only.txt").exists());

    assert_eq!(fixture.local_prepare(), outcome);
    fixture.job["integration_base"] = json!(fixture.base);
    let changed = fixture
        .provider
        .prepare_local(&fixture.job, &fixture.reviewed, None, &build(), &mut allow)
        .unwrap_err();
    assert_eq!(
        changed.to_string(),
        "publication error: native_repair_tested_source_changed"
    );
    assert_eq!(fixture.revision(&reviewed), outcome["candidate_commit"]);
    assert_eq!(fixture.revision(&original), fixture.candidate);
    assert_eq!(parse_private_json(&install).unwrap(), receipt);
}

#[test]
fn a_lost_lease_preserves_the_interrupted_seed_without_installing_or_publishing_it() {
    let mut fixture = Fixture::new(false);
    let reviewed = fixture.reviewed.clone();
    let mut renewals = 0;
    let lose_on_fetch = &mut || {
        renewals += 1;
        if renewals == 2 {
            Err(ReviewError::code("publication_lease_lost"))
        } else {
            Ok(())
        }
    };
    let error = fixture
        .provider
        .prepare_local(&fixture.job, &reviewed, None, &build(), lose_on_fetch)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "publication error: publication_lease_lost"
    );
    let parent = reviewed.parent().unwrap();
    let staging = parent.join("delivery-repair");
    assert!(staging.join("seed-intent.json").exists());
    assert!(staging.join("repository").exists());
    assert!(!staging.join("seed-result.json").exists());
    assert!(!parent.join("local-seed-install.json").exists());
    assert!(!parent.join("repository.tested").exists());
    assert_eq!(fixture.revision(&reviewed), fixture.candidate);

    let outcome = fixture.local_prepare();
    let interrupted: Vec<_> = std::fs::read_dir(&staging)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("repository.interrupted-")
        })
        .collect();
    assert_eq!(interrupted.len(), 1);
    assert_eq!(fixture.revision(&interrupted[0]), fixture.candidate);
    assert_eq!(fixture.revision(&reviewed), outcome["candidate_commit"]);
    assert!(staging.join("seed-result.json").exists());
}

#[test]
fn already_integrated_main_still_produces_explicit_source_parents_for_fresh_review() {
    let mut fixture = Fixture::new(false);
    fixture.job["integration_base"] = json!(fixture.base);
    let outcome = fixture.local_prepare();
    assert_eq!(outcome["integration_base"], fixture.base);
    assert_eq!(outcome["conflict_paths"], json!([]));
    assert_ne!(outcome["candidate_commit"], fixture.candidate);
    let reviewed = fixture.reviewed.clone();
    assert_eq!(
        fixture.parents(&reviewed),
        [fixture.candidate.clone(), fixture.base.clone()]
    );
    assert!(reviewed.join("author-only.txt").is_file());
    assert!(!reviewed.join("main-only.txt").exists());
}
