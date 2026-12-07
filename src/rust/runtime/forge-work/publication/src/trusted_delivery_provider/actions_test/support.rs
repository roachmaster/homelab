use super::*;

struct NoopExec;

impl CommandExecutor for NoopExec {
    fn execute(
        &mut self,
        _argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        Ok(Vec::new())
    }
}

struct MockMergeExec {
    head_sha: String,
    commands: Arc<Mutex<Vec<Vec<String>>>>,
}

impl CommandExecutor for MockMergeExec {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        self.commands.lock().unwrap().push(argv.to_vec());
        if argv.iter().any(|arg| arg == "api") {
            return Ok(serde_json::to_vec(&json!({
                "ref": "refs/heads/main",
                "object": {"type": "commit", "sha": self.head_sha},
            }))
            .unwrap());
        }
        if argv.iter().any(|arg| arg == "rev-parse") {
            return Ok(self.head_sha.as_bytes().to_vec());
        }
        Err(PublicationError::new("unexpected_external_command"))
    }
}

fn sample_config() -> DeliveryConfig {
    let raw = json!({
        "owner": "owner-1",
        "worker_id": "worker-1",
        "database": {
            "host": "/var/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_reconciler"
        },
        "projects": {
            "homelab": {
                "repository": "lrocha/homelab",
                "canonical_repo": "/tmp/homelab"
            }
        },
        "state_root": "/tmp/state",
        "spool_root": "/tmp/spool",
        "results_root": "/tmp/results",
        "github_config_dir": "/tmp/gh",
        "jenkins_binary": "/usr/bin/jenkins",
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": "/tmp/jenkins.json",
        "verifier": "/tmp/verify.py"
    });
    DeliveryConfig::parse(&raw).expect("sample delivery config parses")
}

pub(super) fn port_with_head(
    head_sha: &str,
    commands: Arc<Mutex<Vec<Vec<String>>>>,
) -> TrustedDeliveryPort {
    let config = sample_config();
    let jenkins = ForgeJenkinsPort::new(config.clone(), Box::new(NoopExec), None);
    let exec = Box::new(MockMergeExec {
        head_sha: head_sha.to_string(),
        commands,
    });
    TrustedDeliveryPort::new(config, jenkins, exec, None)
}

pub(super) fn merge_request(commit: &str, tree: &str, verification: Value) -> Value {
    json!({
        "project_alias": "homelab",
        "workflow_id": "11111111-1111-4111-8111-111111111111",
        "candidate_commit": commit,
        "candidate_tree": tree,
        "integration_base": commit,
        "gate_manifest_sha256": "e".repeat(64),
        "verification": verification,
    })
}

pub(super) fn lease_ok() -> DeliveryResult<()> {
    Ok(())
}

pub(super) const BASE: &str = "1111111111111111111111111111111111111111";
pub(super) const CANDIDATE: &str = "2222222222222222222222222222222222222222";
pub(super) const TREE: &str = "3333333333333333333333333333333333333333";
pub(super) const ADVANCED: &str = "4444444444444444444444444444444444444444";
pub(super) const ACTION: &str = "20000000-0000-4000-8000-000000000001";
pub(super) const PREPARE: &str = "20000000-0000-4000-8000-000000000002";
pub(super) const CANCEL: &str = "20000000-0000-4000-8000-000000000003";
pub(super) const CORRELATION: &str = "20000000-0000-4000-8000-000000000004";
pub(super) const REMOTE: &str = "https://github.com/lrocha/homelab.git";

#[derive(Debug)]
pub(super) struct CommandStep {
    pub(super) argv: Vec<String>,
    pub(super) input: Option<Vec<u8>>,
    pub(super) timeout: f64,
    pub(super) response: PublicationResult<Vec<u8>>,
}

#[derive(Clone, Default)]
pub(super) struct Commands(Arc<Mutex<std::collections::VecDeque<CommandStep>>>);

impl CommandExecutor for Commands {
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        let step = self.0.lock().unwrap().pop_front();
        let Some(step) = step else {
            panic!("unexpected command {argv:?}");
        };
        assert_eq!(argv, step.argv);
        assert_eq!(data, step.input.as_deref());
        assert_eq!(timeout_seconds, step.timeout);
        assert!(cwd.is_none());
        assert!(env
            .iter()
            .any(|(key, value)| key == "PATH" && value == "/usr/bin:/bin"));
        step.response
    }
}

pub(super) struct DeliveryFixture {
    pub(super) root: PathBuf,
    pub(super) port: TrustedDeliveryPort,
    pub(super) commands: Commands,
}

impl DeliveryFixture {
    pub(super) fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let root =
            std::env::temp_dir().join(format!("forge-delivery-fixture-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let mut config = sample_config();
        config.state_root = root.join("state");
        config.spool_root = root.join("spool");
        config.results_root = root.join("results");
        config.github_config_dir = root.join("gh");
        config.projects.get_mut("homelab").unwrap().canonical_repo = root.join("repo");
        config.jenkins_binary = root.join("jenkins-binary");
        config.jenkins_config = root.join("jenkins.json");
        let binary = b"pinned Jenkins command fixture, never executed";
        std::fs::write(&config.jenkins_binary, binary).unwrap();
        std::fs::set_permissions(
            &config.jenkins_binary,
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        config.jenkins_binary_sha256 = sha256_hex(binary);
        let commands = Commands::default();
        let jenkins = ForgeJenkinsPort::new(config.clone(), Box::new(commands.clone()), None);
        let port = TrustedDeliveryPort::new(config, jenkins, Box::new(commands.clone()), None);
        Self {
            root,
            port,
            commands,
        }
    }

    pub(super) fn enqueue(&self, step: CommandStep) {
        self.commands.0.lock().unwrap().push_back(step);
    }

    pub(super) fn assert_finished(&self) {
        let queue = self.commands.0.lock().unwrap();
        assert!(queue.is_empty(), "unexecuted fixture commands: {queue:?}");
    }

    pub(super) fn git(
        &self,
        repo: Option<&Path>,
        args: &[&str],
        input: Option<&[u8]>,
        response: PublicationResult<Vec<u8>>,
    ) {
        let mut argv = vec!["/usr/bin/git".into()];
        if let Some(repo) = repo {
            argv.extend(["-C".into(), repo.display().to_string()]);
        }
        argv.extend(args.iter().map(|arg| (*arg).into()));
        self.enqueue(CommandStep {
            argv,
            input: input.map(<[u8]>::to_vec),
            response,
            timeout: 45.0,
        });
    }

    pub(super) fn canonical(&self) -> &Path {
        &self.port.config.projects["homelab"].canonical_repo
    }

    pub(super) fn update_main(&self) {
        self.api(
            "GET",
            "",
            None,
            json!({"full_name":"lrocha/homelab","node_id":"repo-node"}),
        );
        self.api("POST","graphql",Some(json!({"query":"mutation ForgeUpdateMain($input:UpdateRefsInput!){updateRefs(input:$input){clientMutationId}}","variables":{"input":{
            "clientMutationId":CANDIDATE,"repositoryId":"repo-node","refUpdates":[{
                "name":"refs/heads/main","beforeOid":BASE,"afterOid":CANDIDATE,"force":false
            }]
        }}})),json!({"data":{"updateRefs":{"clientMutationId":CANDIDATE}}}));
    }

    pub(super) fn api(&self, method: &str, path: &str, input: Option<Value>, response: Value) {
        let mut argv = vec![
            "/usr/bin/gh".into(),
            "api".into(),
            "--method".into(),
            method.into(),
            match path {
                "" => "repos/lrocha/homelab".into(),
                "graphql" => "graphql".into(),
                suffix => format!("repos/lrocha/homelab/{suffix}"),
            },
        ];
        if input.is_some() {
            argv.extend(["--input".into(), "-".into()]);
        }
        self.enqueue(CommandStep {
            argv,
            input: input.as_ref().map(canonical_bytes),
            response: Ok(serde_json::to_vec(&response).unwrap()),
            timeout: 30.0,
        });
    }

    pub(super) fn main_ref(&self, head: &str) {
        self.api(
            "GET",
            "git/ref/heads/main",
            None,
            json!({
                "ref": "refs/heads/main", "object": {"type":"commit", "sha":head},
            }),
        );
    }

    pub(super) fn main(&self, head: &str) {
        self.main_ref(head);
        self.git(
            Some(self.canonical()),
            &["rev-parse", "--verify", &format!("{head}^{{commit}}")],
            None,
            Ok(head.as_bytes().to_vec()),
        );
    }

    pub(super) fn fetch_main(&self, commit: &str) {
        self.git(
            Some(self.canonical()),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--",
                REMOTE,
                commit,
            ],
            None,
            Ok(vec![]),
        );
    }

    pub(super) fn branch_heads(&self, repo: &Path, output: &str) {
        self.git(
            Some(repo),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "ls-remote",
                "--heads",
                "--",
                REMOTE,
            ],
            None,
            Ok(output.as_bytes().to_vec()),
        );
    }

    pub(super) fn jenkins(
        &self,
        action: &str,
        args: &[&str],
        response: PublicationResult<Vec<u8>>,
    ) {
        let mut argv = vec![
            self.port.config.jenkins_binary.display().to_string(),
            "--jenkins-config".into(),
            self.port.config.jenkins_config.display().to_string(),
            format!("jenkins.{action}"),
        ];
        argv.extend(args.iter().map(|arg| (*arg).into()));
        self.enqueue(CommandStep {
            argv,
            input: None,
            response,
            timeout: 20.0,
        });
    }

    pub(super) fn observation(&self, queue: Vec<Value>, builds: Vec<Value>) {
        self.jenkins(
            "queue-list",
            &[],
            Ok(serde_json::to_vec(&json!({"items":queue})).unwrap()),
        );
        self.jenkins(
            "recent-builds",
            &[&self.port.config.jenkins_job, "50"],
            Ok(serde_json::to_vec(&json!({"builds":builds})).unwrap()),
        );
    }

    pub(super) fn action_path(&self, name: &str) -> PathBuf {
        self.port
            .config
            .state_root
            .join("actions")
            .join(ACTION)
            .join(name)
    }

    pub(super) fn preparation_fetch(&self, remote_main: &str) -> PathBuf {
        let repo = self.action_path("quarantine");
        self.git(
            None,
            &["init", "--bare", &repo.display().to_string()],
            None,
            Ok(vec![]),
        );
        self.main(remote_main);
        self.git(
            Some(&repo),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                REMOTE,
                remote_main,
                CANDIDATE,
                BASE,
            ],
            None,
            Ok(vec![]),
        );
        repo
    }

    pub(super) fn preparation_ancestry(&self, repo: &Path, remote_main: &str) {
        self.git(
            Some(repo),
            &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
            None,
            Ok(TREE.as_bytes().to_vec()),
        );
        for descendant in [CANDIDATE, remote_main] {
            self.git(
                Some(repo),
                &["merge-base", "--all", BASE, descendant],
                None,
                Ok(BASE.as_bytes().to_vec()),
            );
        }
    }
}

impl Drop for DeliveryFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(super) fn valid_merge() -> Value {
    let verification = json!({
        "result": "SUCCESS", "candidate_commit": CANDIDATE, "candidate_tree": TREE,
        "gate_manifest_sha256": "e".repeat(64), "cleanup_confirmed": true,
    });
    let mut request = merge_request(CANDIDATE, TREE, verification);
    request["integration_base"] = json!(BASE);
    request["prepare_action_id"] = json!(PREPARE);
    request
}

pub(super) fn preparation_request() -> Value {
    json!({
        "action_id": ACTION, "workflow_id": PREPARE, "project_alias": "homelab",
        "source_task_id": CORRELATION, "source_assignment_id": CANCEL,
        "source_sha256": "e".repeat(64),
        "candidate_commit": CANDIDATE, "candidate_tree": TREE, "base_revision": BASE,
    })
}

pub(super) fn verify_request() -> Value {
    json!({
        "action_id": ACTION, "workflow_id": PREPARE, "project_alias": "homelab",
        "candidate_commit": CANDIDATE, "candidate_tree": TREE, "integration_base": BASE,
        "gate_manifest_sha256": "e".repeat(64), "correlation_id": CORRELATION,
        "prepare_action_id": PREPARE,
    })
}

pub(super) fn cancel_request() -> Value {
    json!({
        "action_id": CANCEL, "workflow_id": PREPARE, "project_alias": "homelab",
        "target_kind": "verify", "target_action_id": ACTION, "target_request": verify_request(),
    })
}
