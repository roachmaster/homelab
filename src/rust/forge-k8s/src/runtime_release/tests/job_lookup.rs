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
