use forge_clients::fs::{FsService, MemoryFsClient};
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::mcp_release::{publish_verifiers, Verifiers};
use forge_k8s::port::{K3sRequest, K3sResponse, KubectlOutput};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;

type Step = (K3sRequest, Result<K3sResponse, K8sError>);

struct Cluster(Mutex<VecDeque<Step>>);

impl Cluster {
    fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self(Mutex::new(steps.into_iter().collect()))
    }
    fn drained(self) {
        assert!(
            self.0.into_inner().unwrap().is_empty(),
            "expected cluster commands were skipped"
        );
    }
}

impl IoClient for Cluster {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, actual: K3sRequest) -> Result<K3sResponse, K8sError> {
        let (expected, response) = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected cluster command");
        assert_eq!(actual, expected);
        response
    }
}

fn store() -> Value {
    json!({"version":1,"tokens":[{
        "id":"0123456789ab","name":"Fixture verifier","sha256":"a".repeat(64),
        "salt":"b".repeat(32),"scopes":["read"],
        "previous":{"sha256":"c".repeat(64),"expires_at":"2099-01-01T00:00:00Z"}
    }]})
}

fn input() -> Verifiers {
    Verifiers {
        namespace: "forge-mcp".into(),
        name: "forge-mcp-verifiers".into(),
        file: "/verifiers.json".into(),
    }
}

fn fixture(bytes: &[u8]) -> FsService {
    let fs = MemoryFsClient::new();
    fs.seed_file("/verifiers.json", bytes);
    FsService::from_io(fs)
}

fn lookup() -> K3sRequest {
    K3sRequest::KubectlGet {
        resource: "secret/forge-mcp-verifiers".into(),
        namespace: Some("forge-mcp".into()),
        all_namespaces: false,
        selector: None,
        output: Some(KubectlOutput::Json),
    }
}

fn apply(file: &str) -> K3sRequest {
    K3sRequest::KubectlApplyManifest {
        manifest_yaml: json!({
            "apiVersion":"v1","kind":"Secret",
            "metadata":{"namespace":"forge-mcp","name":"forge-mcp-verifiers",
                        "labels":{"forge.thedevex.com/managed":"mcp-verifier"}},
            "type":"Opaque","stringData":{"tokens.json": file}
        })
        .to_string(),
    }
}

fn response(exit_code: i32, stdout: &str, stderr: &str) -> Result<K3sResponse, K8sError> {
    Ok(K3sResponse {
        exit_code,
        stdout: stdout.as_bytes().into(),
        stderr: stderr.into(),
    })
}

#[test]
fn verifier_create_and_rotation_apply_only_the_owned_secret() {
    let file = store().to_string();
    for existing in [
        response(1, "", "Error from server (NotFound)"),
        response(
            0,
            r#"{"metadata":{"labels":{"forge.thedevex.com/managed":"mcp-verifier"}}}"#,
            "",
        ),
    ] {
        let cluster = Cluster::new([
            (lookup(), existing),
            (apply(&file), response(0, "applied", "")),
        ]);
        publish_verifiers(&fixture(file.as_bytes()), &cluster, input()).unwrap();
        cluster.drained();
    }
}

#[test]
fn verifier_preflight_refuses_foreign_and_unconfirmed_secret_ownership() {
    let file = store().to_string();
    for (observation, expected) in [
        (
            response(0, "{}", ""),
            K8sError::Admission("existing verifier Secret is owned by another controller".into()),
        ),
        (
            response(0, "malformed", ""),
            K8sError::Admission("existing verifier Secret is owned by another controller".into()),
        ),
        (
            response(1, "", "(Forbidden) credential detail"),
            K8sError::Io("verifier Secret lookup failed".into()),
        ),
        (
            Err(K8sError::Io("transport private detail".into())),
            K8sError::Io("verifier Secret lookup failed".into()),
        ),
    ] {
        let cluster = Cluster::new([(lookup(), observation)]);
        assert_eq!(
            publish_verifiers(&fixture(file.as_bytes()), &cluster, input()),
            Err(expected)
        );
        cluster.drained();
    }
}

#[test]
fn verifier_rejects_invalid_store_before_any_cluster_command() {
    let mut broad_scope = store();
    broad_scope["tokens"][0]["scopes"] = json!(["read", "delete"]);
    let mut duplicate = store();
    let record = duplicate["tokens"][0].clone();
    duplicate["tokens"].as_array_mut().unwrap().push(record);
    let mut plaintext = store();
    plaintext["tokens"][0]["token"] = json!("fixture-plaintext");
    let mut bad_previous = store();
    bad_previous["tokens"][0]["previous"]["salt"] = json!("bad");
    let mut bad_id = store();
    bad_id["tokens"][0]["id"] = json!("0123456789AB");
    for invalid in [
        broad_scope,
        duplicate,
        plaintext,
        bad_previous,
        bad_id,
        json!({"version":2, "tokens":[]}),
    ] {
        let cluster = Cluster::new([]);
        let result = publish_verifiers(&fixture(invalid.to_string().as_bytes()), &cluster, input());
        assert_eq!(
            result,
            Err(K8sError::Validation(
                "expected a Forge token verifier file".into()
            ))
        );
        cluster.drained();
    }
    let cluster = Cluster::new([]);
    let mut wrong_target = input();
    wrong_target.name = "other-secret".into();
    assert_eq!(
        publish_verifiers(
            &fixture(store().to_string().as_bytes()),
            &cluster,
            wrong_target
        ),
        Err(K8sError::Validation(
            "expected the dedicated forge-mcp-verifiers Secret".into()
        ))
    );
    cluster.drained();
}

#[test]
fn verifier_apply_failure_discards_sensitive_command_details() {
    let file = store().to_string();
    for failure in [
        response(1, "", "private input accidentally returned"),
        Err(K8sError::Process("private transport message".into())),
    ] {
        let cluster = Cluster::new([
            (lookup(), response(1, "", "(NotFound)")),
            (apply(&file), failure),
        ]);
        assert_eq!(
            publish_verifiers(&fixture(file.as_bytes()), &cluster, input()),
            Err(K8sError::Io("verifier Secret apply failed".into()))
        );
        cluster.drained();
    }
}
