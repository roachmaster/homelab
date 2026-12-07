//! Drive the installed source observer against disposable Git objects and the scoped store port.
#[path = "publication_fixtures/config.rs"]
mod config;
use forge_clients::git::GitClient;
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::publication::{
    boot::memory::FakeStore,
    delivery_ops::create_source_observer,
    publication_clients::{
        CommandExecutor, ProcessCommandExecutor, PublicationError, PublicationResult,
    },
    trusted_delivery::{DeliveryConfig, ForgeJenkinsPort},
    trusted_delivery_provider::TrustedDeliveryPort,
};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const REPO: &str = "roachmaster/homelab";
const SOURCE: &str = include_str!("../features/forge_pipeline_release_branch.feature");

fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = vec![
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@forge.invalid",
    ];
    cmd.extend_from_slice(args);
    String::from_utf8(GitClient::default().run_bytes(dir, &cmd).unwrap())
        .unwrap()
        .trim()
        .into()
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Race {
    #[default]
    None,
    LostReply,
    MatchingCreatorLostReply,
    ConcurrentCreate,
    UnknownReadback,
    MissingRepository,
}

#[derive(Default)]
struct Effects {
    writes: Vec<(String, String)>,
    injected: bool,
}

#[derive(Clone)]
struct LocalRemote {
    canonical: PathBuf,
    remote: PathBuf,
    competing: String,
    race: Race,
    effects: Arc<Mutex<Effects>>,
}
impl CommandExecutor for LocalRemote {
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv[0] == "/usr/bin/gh" {
            assert_eq!(&argv[..3], ["/usr/bin/gh", "api", "--method"]);
            let answer = match (argv[3].as_str(), argv[4].as_str()) {
                ("GET", "repos/roachmaster/homelab/git/ref/heads/main") => {
                    assert_eq!(argv.len(), 5);
                    let main = git(&self.remote, &["rev-parse", "refs/heads/main"]);
                    json!({"ref":"refs/heads/main","object":{"type":"commit","sha":main}})
                }
                ("GET", "repos/roachmaster/homelab") => {
                    if self.race == Race::MissingRepository {
                        return Err(PublicationError::new("project identity unavailable"));
                    }
                    assert_eq!(argv.len(), 5);
                    json!({"node_id":"fixture-node","full_name":REPO})
                }
                ("POST", path) => {
                    assert_eq!(&argv[5..], ["--input", "-"]);
                    let body: serde_json::Value = serde_json::from_slice(data.unwrap()).unwrap();
                    if path == "graphql"
                        && body["query"]
                            .as_str()
                            .unwrap()
                            .starts_with("query ForgeReleaseTip(")
                    {
                        assert!(body["query"]
                            .as_str()
                            .unwrap()
                            .contains("qualifiedName:\"refs/heads/release\""));
                        assert_eq!(
                            body["variables"],
                            json!({"owner":"roachmaster","repo":"homelab"})
                        );
                        if self.race == Race::UnknownReadback
                            && !self.effects.lock().unwrap().writes.is_empty()
                        {
                            return Err(PublicationError::new("lost readback"));
                        }
                        let output = GitClient::default()
                            .run_bytes(
                                &self.remote,
                                &[
                                    "for-each-ref",
                                    "--format=%(refname) %(objectname)",
                                    "refs/heads/release",
                                ],
                            )
                            .unwrap();
                        let lines = std::str::from_utf8(&output).unwrap();
                        let found = lines
                            .lines()
                            .filter_map(|l| l.strip_prefix("refs/heads/release "))
                            .next();
                        let reference=found.map(|oid|json!({"name":"release","prefix":"refs/heads/","target":{"__typename":"Commit","oid":oid}}));
                        return Ok(
                            json!({"data":{"repository":{"nameWithOwner":REPO,"ref":reference}}})
                                .to_string()
                                .into_bytes(),
                        );
                    }
                    let (before, after) = match path {
                        "graphql" => {
                            let i = &body["variables"]["input"];
                            let r = &i["refUpdates"][0];
                            assert_eq!(i["repositoryId"], "fixture-node");
                            assert_eq!(i["refUpdates"].as_array().unwrap().len(), 1);
                            assert_eq!(i["clientMutationId"], r["afterOid"]);
                            assert_eq!(r["name"], "refs/heads/release");
                            assert_eq!(r["force"], false);
                            (
                                r["beforeOid"].as_str().unwrap(),
                                r["afterOid"].as_str().unwrap(),
                            )
                        }
                        "repos/roachmaster/homelab/git/refs" => {
                            assert_eq!(body["ref"], "refs/heads/release");
                            ("", body["sha"].as_str().unwrap())
                        }
                        _ => panic!("unexpected write endpoint {path}"),
                    };
                    self.effects
                        .lock()
                        .unwrap()
                        .writes
                        .push((before.into(), after.into()));
                    if !self.effects.lock().unwrap().injected {
                        let other = match self.race {
                            Race::ConcurrentCreate => Some(self.competing.as_str()),
                            Race::MatchingCreatorLostReply => Some(after),
                            _ => None,
                        };
                        if let Some(oid) = other {
                            git(&self.remote, &["update-ref", "refs/heads/release", oid]);
                            self.effects.lock().unwrap().injected = true;
                        }
                    }
                    if !before.is_empty() {
                        git(
                            &self.remote,
                            &["merge-base", "--is-ancestor", before, after],
                        );
                    }
                    let old = if before.is_empty() {
                        "0000000000000000000000000000000000000000"
                    } else {
                        before
                    };
                    GitClient::default()
                        .run_bytes(
                            &self.remote,
                            &["update-ref", "refs/heads/release", after, old],
                        )
                        .map_err(|_| {
                            PublicationError::new("remote ref moved before atomic update")
                        })?;
                    if self.race == Race::LostReply {
                        return Err(PublicationError::new("lost successful reply"));
                    }
                    if before.is_empty() {
                        json!({"ref":"refs/heads/release","object":{"type":"commit","sha":after}})
                    } else {
                        json!({"data":{"updateRefs":{"clientMutationId":after}}})
                    }
                }
                _ => panic!("unexpected GitHub command {argv:?}"),
            };
            return Ok(answer.to_string().into_bytes());
        }
        assert_eq!(&argv[..2], ["/usr/bin/git", "-C"]);
        assert_eq!(Path::new(&argv[2]), self.canonical);
        assert!(
            argv.iter().any(|a| a == "rev-parse" || a == "rev-list"),
            "unexpected Git command {argv:?}"
        );
        ProcessCommandExecutor::default().execute(argv, env, cwd, data, timeout)
    }
}

#[derive(Default)]
struct World {
    root: Option<PathBuf>,
    remote: Option<LocalRemote>,
    store: FakeStore,
    main: String,
    base: String,
    divergent: String,
    verification: Option<Uuid>,
    results: Vec<Result<bool, String>>,
}
impl Drop for World {
    fn drop(&mut self) {
        if let Some(p) = self.root.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}
impl World {
    fn setup(&mut self, initial: bool, race: Race, granted: bool) -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("forge-release-source-{}", Uuid::new_v4()));
        fs::create_dir(&root).map_err(|e| e.to_string())?;
        self.root = Some(root.clone());
        let (_, cfg) = config::build_worker_and_pub_config(&root);
        let canonical = cfg.worker.projects[0].1.clone();
        let remote = root.join("remote.git");
        git(&root, &["init", "--bare", remote.to_str().unwrap()]);
        git(&canonical, &["init", "-b", "main"]);
        git(&canonical, &["commit", "--allow-empty", "-m", "baseline"]);
        self.base = git(&canonical, &["rev-parse", "HEAD"]);
        git(&canonical, &["commit", "--allow-empty", "-m", "passing"]);
        self.main = git(&canonical, &["rev-parse", "HEAD"]);
        git(
            &canonical,
            &["push", remote.to_str().unwrap(), "HEAD:refs/heads/main"],
        );
        if !initial {
            git(
                &canonical,
                &[
                    "push",
                    remote.to_str().unwrap(),
                    &format!("{}:refs/heads/release", self.base),
                ],
            );
        }
        git(
            &canonical,
            &["commit", "--allow-empty", "-m", "competing advancement"],
        );
        let competing = git(&canonical, &["rev-parse", "HEAD"]);
        git(
            &canonical,
            &[
                "push",
                remote.to_str().unwrap(),
                "HEAD:refs/heads/fixture-source",
            ],
        );
        let tree = git(
            &canonical,
            &["rev-parse", &format!("{}^{{tree}}", self.main)],
        );
        let id = Uuid::new_v4();
        self.verification = Some(id);
        self.store.seed_observed_head("homelab",json!({"repository":REPO,"commit_sha":self.main,"tree_sha":tree,"verification_id":id,"due":true}));
        if granted {
            self.store.enable_release_source("homelab", REPO);
        }
        self.remote = Some(LocalRemote {
            canonical,
            remote,
            competing,
            race,
            effects: Default::default(),
        });
        Ok(())
    }
    fn diverge(&mut self) -> Result<(), String> {
        self.setup(true, Race::None, true)?;
        let r = self.remote.as_ref().unwrap();
        git(&r.canonical, &["checkout", "-B", "divergent", &self.base]);
        git(
            &r.canonical,
            &["commit", "--allow-empty", "-m", "independent release"],
        );
        self.divergent = git(&r.canonical, &["rev-parse", "HEAD"]);
        git(
            &r.canonical,
            &[
                "push",
                r.remote.to_str().unwrap(),
                "HEAD:refs/heads/release",
            ],
        );
        Ok(())
    }
    fn turn(&mut self) -> Result<(), String> {
        let root = self.root.as_deref().unwrap();
        let (_, mut cfg) = config::build_worker_and_pub_config(root);
        cfg.source_observation_enabled = true;
        cfg.source_observation_interval_seconds = 60;
        let r = self.remote.as_ref().unwrap();
        let dc=DeliveryConfig::parse(&json!({"owner":"owner","worker_id":"release-fixture",
            "database":{"host":"/var/run/postgresql","port":5432,"name":"forge_agent","user":"forge_coding_reconciler"},
            "projects":{"homelab":{"repository":REPO,"canonical_repo":r.canonical}},
            "state_root":root.join("state"),"spool_root":root.join("spool"),"results_root":root.join("results"),
            "github_config_dir":root.join("gh"),"jenkins_binary":"/usr/bin/jenkins","jenkins_binary_sha256":"a".repeat(64),
            "jenkins_config":root.join("verifier.json"),"verifier":root.join("verifier")
        })).map_err(|e|e.to_string())?;
        let checks = ForgeJenkinsPort::new(dc.clone(), Box::new(r.clone()), None);
        let port = TrustedDeliveryPort::new(dc, checks, Box::new(r.clone()), None);
        self.results
            .push(create_source_observer(&cfg, Box::new(self.store.clone()), port)?.run_once());
        Ok(())
    }
    fn head(&self, reference: &str) -> String {
        git(
            &self.remote.as_ref().unwrap().remote,
            &["rev-parse", reference],
        )
    }
    fn writes(&self) -> Vec<(String, String)> {
        self.remote
            .as_ref()
            .unwrap()
            .effects
            .lock()
            .unwrap()
            .writes
            .clone()
    }
}

#[test]
fn protected_release_ref_is_advanced_and_ambiguous_replies_are_reconciled() {
    let steps=Steps::<World>::new()
        .given("Forge can check whether promotion preserves the release branch history", |w,_|w.setup(false,Race::None,true))
        .when("the current release branch is an ancestor of the passing main candidate",|w,_|w.turn())
        .then("Forge records a passing conflict check and advances the release branch directly to the candidate",|w,_|{
            ensure(w.results==[Ok(true)] && w.head("refs/heads/release")==w.main && w.store.promoted_builds()==[w.main.clone()],
                format!("source advance or build order missing {:?}",w.results))?;
            ensure(w.writes()==[(w.base.clone(),w.main.clone())],"wrong expected release tip")
        })
        .then("the original main commits and their history are preserved",|w,_|{
            ensure(w.head("refs/heads/main")==w.main && w.head("refs/heads/release^")==w.base,"release does not preserve original parent")
        })
        .then("the passing main receipt supplies the test evidence without rerunning the test suites on the release branch",|w,_|{
            let c=w.store.release_candidate(w.verification.unwrap()).ok_or("missing candidate")?;
            ensure(c["commit"]==w.main && c["release"]==w.base && w.writes().len()==1,"incorrect verified delta; unexpected Git write")
        })
        .given("Forge can check promotion without rewriting release history", |w,_|w.diverge())
        .when("the candidate cannot be applied because the release branch diverged", |w,_|w.turn())
        .then("Forge records the conflict or divergence and keeps the release branch at its current state",|w,_|{
            let id=w.verification.unwrap();
            ensure(w.results[0].is_err() && w.store.release_candidate(id).is_some_and(|c| c["release"]==w.divergent)
                && w.store.release_source_results(id)==[(Some(forge_work::publication::delivery_stores::ReleaseRefOutcome::DifferentRef),Some(w.divergent.clone()))]
                && w.head("refs/heads/release")==w.divergent && w.writes().is_empty(), "divergence must preserve both main admission and the original release")
        })
        .then("the same release event enters bounded recovery without starting a K3s deployment", |w,_|{
            let id=w.verification.unwrap();
            w.turn()?;w.turn()?;w.turn()?;
            let history=w.store.release_source_results(id);
            ensure(history.len()==3 && w.results.iter().filter(|r|r.is_err()).count()==3 && w.store.promoted_builds().is_empty()
                && w.writes().is_empty() && w.head("refs/heads/release")==w.divergent,"unexpected retry, build order or source change")
        })
        .given("Forge can re-observe the release ref after losing the result of its initial update",|w,_|w.setup(true,Race::MatchingCreatorLostReply,true))
        .when("the repository reports that another promotion created the release ref",|w,_|{w.turn()?;w.turn()})
        .then("Forge adopts the matching verified promotion or re-evaluates ancestry against the observed tip", |w,_|{
            ensure(w.results==[Ok(true),Ok(true)] && w.head("refs/heads/release")==w.main && w.store.promoted_builds()==[w.main.clone()],"lost update did not converge to one build")
        })
        .then("Forge never overwrites a release ref whose current state is unknown",|w,_|{
            ensure(w.writes()==[(String::new(),w.main.clone())],"unexpected publication after lost reply")
        });
    verify_scenarios(
        SOURCE,
        &steps,
        &[
            "A conflict-free release advances along verified main history",
            "An ambiguous release creation is reconciled before retry",
            "An unexpected release branch conflict enters recovery",
        ],
    )
    .unwrap();
}

#[test]
fn a_concurrent_creator_and_an_unavailable_readback_cannot_schedule_an_unverified_build() {
    for (race, granted) in [
        (Race::ConcurrentCreate, true),
        (Race::UnknownReadback, true),
        (Race::None, false),
    ] {
        let mut w = World::default();
        w.setup(true, race, granted).unwrap();
        w.turn().unwrap();
        let r = w.remote.as_ref().unwrap();
        if race == Race::ConcurrentCreate {
            assert_eq!(w.head("refs/heads/release"), r.competing);
        }
        if race == Race::UnknownReadback {
            assert!(w.results[0].is_err());
        }
        assert_eq!(w.writes().len(), usize::from(granted));
        assert!(w.store.promoted_builds().is_empty());
        assert_eq!(w.head("refs/heads/main"), w.main);
    }
}

#[test]
fn a_lost_response_after_our_own_success_is_reconciled_without_republishing() {
    let mut w = World::default();
    w.setup(true, Race::LostReply, true).unwrap();
    w.turn().unwrap();
    w.turn().unwrap();
    assert_eq!(w.results, [Ok(true), Ok(true)]);
    assert_eq!(w.writes().len(), 1);
    assert_eq!(w.store.promoted_builds(), [w.main.clone()]);
}

#[test]
fn loss_of_the_repository_identity_before_submission_preserves_the_write_budget() {
    use forge_work::publication::delivery_stores::ReleaseRefOutcome;
    let mut w = World::default();
    w.setup(true, Race::MissingRepository, true).unwrap();
    for _ in 0..4 {
        w.turn().unwrap();
    }
    assert!(w.writes().is_empty());
    assert!(w.store.promoted_builds().is_empty());
    assert_eq!(
        w.store.release_source_results(w.verification.unwrap()),
        vec![(Some(ReleaseRefOutcome::PreflightUnavailable), None); 4]
    );
    w.remote.as_mut().unwrap().race = Race::None;
    w.turn().unwrap();
    assert_eq!(w.writes().len(), 1);
    assert_eq!(w.store.promoted_builds(), [w.main.clone()]);
}
