use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::*;
use crate::publication_clients::{CommandExecutor, PublicationError, PublicationResult};
use crate::trusted_delivery::{DeliveryConfig, DeliveryResult, ForgeJenkinsPort};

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

fn port_with_head(head_sha: &str, commands: Arc<Mutex<Vec<Vec<String>>>>) -> TrustedDeliveryPort {
    let config = sample_config();
    let jenkins = ForgeJenkinsPort::new(config.clone(), Box::new(NoopExec), None);
    let exec = Box::new(MockMergeExec {
        head_sha: head_sha.to_string(),
        commands,
    });
    TrustedDeliveryPort::new(config, jenkins, exec, None)
}

fn merge_request(commit: &str, tree: &str, verification: Value) -> Value {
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

fn lease_ok() -> DeliveryResult<()> {
    Ok(())
}

#[test]
fn merge_rejects_unconfirmed_cleanup_with_zero_pushes() {
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let gate = "e".repeat(64);
    for cleanup in [None, Some(false)] {
        let commands = Arc::new(Mutex::new(Vec::new()));
        let mut port = port_with_head(&commit, Arc::clone(&commands));
        let mut verification = json!({
            "result": "SUCCESS",
            "candidate_commit": commit,
            "candidate_tree": tree,
            "gate_manifest_sha256": gate,
        });
        if let Some(flag) = cleanup {
            verification["cleanup_confirmed"] = json!(flag);
        }
        let err = port
            .merge(&merge_request(&commit, &tree, verification), &lease_ok)
            .expect_err("merge must reject verification lacking cleanup_confirmed: true");
        assert!(
            err.to_string()
                .contains("Merge lacks an exact-source successful verification"),
            "unexpected error: {err}"
        );
        assert!(
            commands
                .lock()
                .unwrap()
                .iter()
                .all(|argv| !argv.iter().any(|arg| arg == "push")),
            "no git push may run when cleanup_confirmed != true"
        );
    }
}

#[test]
fn merge_accepts_confirmed_cleanup() {
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let gate = "e".repeat(64);
    let commands = Arc::new(Mutex::new(Vec::new()));
    let mut port = port_with_head(&commit, Arc::clone(&commands));
    let verification = json!({
        "result": "SUCCESS",
        "candidate_commit": commit,
        "candidate_tree": tree,
        "gate_manifest_sha256": gate,
        "cleanup_confirmed": true,
    });
    let outcome = port
        .merge(&merge_request(&commit, &tree, verification), &lease_ok)
        .expect("merge accepts verified cleanup_confirmed: true");
    assert_eq!(outcome["status"], json!("merged"));
}
