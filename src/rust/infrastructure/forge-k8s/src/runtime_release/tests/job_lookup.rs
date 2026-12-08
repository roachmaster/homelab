//! Verify how the release task selects current and historical build Jobs.

use super::{completed_build, Input, RuntimeRole};
use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse};
use forge_core::io_client::IoClient;
use std::cell::RefCell;
use std::path::PathBuf;

struct Lookup {
    error: &'static str,
    resources: RefCell<Vec<String>>,
}

impl IoClient for Lookup {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
        let K3sRequest::KubectlGet { resource, .. } = request else {
            panic!("expected a read of the build Job");
        };
        self.resources.borrow_mut().push(resource);
        Ok(K3sResponse {
            exit_code: 1,
            stdout: Vec::new(),
            stderr: self.error.into(),
        })
    }
}

#[test]
fn legacy_proxy_job_is_only_consulted_when_the_revision_job_is_missing() {
    let input = Input {
        role: RuntimeRole::PgProxy,
        artifact: PathBuf::from("/release/forge-pg-proxy"),
        commit: "a".repeat(40),
        sha256: "b".repeat(64),
    };
    let revision_job = format!("job/forge-proxy-main-build-{}", input.commit);
    for (error, expected) in [
        (
            "Error from server (NotFound): jobs.batch not found",
            vec![revision_job.as_str(), "job/forge-proxy-main-build"],
        ),
        (
            "Error from server (Forbidden): jobs.batch is forbidden",
            vec![revision_job.as_str()],
        ),
    ] {
        let client = Lookup {
            error,
            resources: RefCell::default(),
        };
        assert!(matches!(
            completed_build(&client, &input),
            Err(K8sError::NotReady(_))
        ));
        assert_eq!(client.resources.into_inner(), expected);
    }
}

#[test]
fn peer_job_uses_its_own_checkout_registry_and_target_at_the_verifiers_paths() {
    use serde_json::{json, Value};
    struct Observed(Value);
    impl IoClient for Observed {
        type Request = K3sRequest;
        type Response = K3sResponse;
        type Error = K8sError;
        fn execute(&self, req: K3sRequest) -> Result<K3sResponse, K8sError> {
            assert!(matches!(req, K3sRequest::KubectlGet { .. }));
            Ok(K3sResponse {
                exit_code: 0,
                stdout: serde_json::to_vec(&self.0).unwrap(),
                stderr: String::new(),
            })
        }
    }
    let input = Input {
        role: RuntimeRole::Ci,
        artifact: "/mnt/data/homelab-build/isolated/output/target/release/forge-ci-service".into(),
        commit: "a".repeat(40),
        sha256: "b".repeat(64),
    };
    let mut job = json!({
        "metadata":{"uid":"isolated-build","annotations":{"forge.thedevex.com/source-commit":input.commit}},
        "status":{"conditions":[{"type":"Complete","status":"True"}]},
        "spec":{"template":{"spec":{"volumes":[{"name":"source","hostPath":{"path":"/mnt/data/homelab-build/isolated/source","type":"Directory"}},{"name":"output","hostPath":{"path":"/mnt/data/homelab-build/isolated/output","type":"Directory"}}],"containers":[{
            "workingDir":super::PEER_SOURCE,"image":format!("localhost/forge-base@sha256:{}","a".repeat(64)),
            "command":["/usr/local/cargo/bin/cargo"],"args":["build","--manifest-path","src/rust/ci/Cargo.toml","--locked","--offline","--release","-p","forge-ci","--bin","forge-ci-service"],
            "volumeMounts":[{"name":"source","mountPath":super::PEER_SOURCE,"readOnly":true},{"name":"output","mountPath":super::PEER_SCRATCH},{"name":"output","mountPath":super::PEER_CARGO,"subPath":"cargo"}],
            "env":[{"name":"CARGO_HOME","value":super::PEER_CARGO},{"name":"CARGO_TARGET_DIR","value":super::PEER_TARGET},{"name":"CARGO_BUILD_JOBS","value":"4"},{"name":"RUSTUP_HOME","value":"/usr/local/rustup"}]
        }]}}}
    });
    assert!(
        completed_build(&Observed(job.clone()), &input)
            .unwrap()
            .canonical_paths
    );
    for (pointer, substitute) in [
        (
            "/spec/template/spec/volumes/0/hostPath/path",
            json!("/mnt/data/homelab-build/other/source"),
        ),
        (
            "/spec/template/spec/containers/0/volumeMounts/2/subPath",
            json!("foreign"),
        ),
        (
            "/spec/template/spec/containers/0/volumeMounts/0/readOnly",
            json!(false),
        ),
        (
            "/spec/template/spec/containers/0/env/1/value",
            json!("/scratch/another-target"),
        ),
        (
            "/spec/template/spec/containers/0/workingDir",
            json!("/source"),
        ),
    ] {
        let field = job.pointer_mut(pointer).unwrap();
        let original = std::mem::replace(field, substitute);
        assert!(
            completed_build(&Observed(job.clone()), &input).is_err(),
            "{pointer}"
        );
        *job.pointer_mut(pointer).unwrap() = original;
    }
    for extra in ["initContainers", "ephemeralContainers"] {
        let mut changed = job.clone();
        changed["spec"]["template"]["spec"][extra] = json!([{"name":"other","image":"foreign"}]);
        assert!(
            completed_build(&Observed(changed), &input).is_err(),
            "{extra}"
        );
    }
    let mut sidecar = job.clone();
    sidecar["spec"]["template"]["spec"]["containers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"other"}));
    assert!(completed_build(&Observed(sidecar), &input).is_err());
    for (prefix, output) in [
        ("/mnt/data/forge-homelab/ci-work/active", "output"),
        ("/mnt/data/homelab-build/isolated", "other"),
        ("/mnt/data/homelab-build/../isolated", "output"),
    ] {
        let mut changed = job.clone();
        let mut misplaced = input.clone();
        misplaced.artifact = format!("{prefix}/{output}/target/release/forge-ci-service").into();
        changed["spec"]["template"]["spec"]["volumes"][0]["hostPath"]["path"] =
            json!(format!("{prefix}/source"));
        changed["spec"]["template"]["spec"]["volumes"][1]["hostPath"]["path"] =
            json!(format!("{prefix}/{output}"));
        assert!(completed_build(&Observed(changed), &misplaced).is_err());
    }
}
