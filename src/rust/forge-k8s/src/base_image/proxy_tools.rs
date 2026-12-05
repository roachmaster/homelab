//! Stage the two small trust roots into the shared OCI build context. Only
//! protected-main smoke receipts authorize the bytes copied into the base.
use crate::{
    error::K8sError,
    mcp_release::invalid,
    port::{K3sRequest, K3sResponse},
    runtime_release::approved_smoke_digest,
};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use sha2::{Digest, Sha256};
use std::path::Path;

const TOOLS: [&str; 2] = ["proxy-bootstrap", "workspace-control"];
const ROOT: &str = "/opt/homelab-forge/releases";

pub(super) fn prepare(
    fs: &dyn FsOps,
    cluster: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    context: &Path,
) -> Result<(), K8sError> {
    let host = cluster.execute(K3sRequest::Hostname)?;
    let main = cluster.execute(K3sRequest::RuntimeMainCommit)?;
    let output = main.stdout_str();
    let commit = output.trim();
    if host.exit_code != 0
        || host.stdout_str().trim() != "mission-control"
        || main.exit_code != 0
        || commit.len() != 40
        || !commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid(
            "proxy base requires the reviewed Mission Control main revision",
        ));
    }
    for role in TOOLS {
        let name = format!("forge-{role}");
        let digest = approved_smoke_digest(fs, commit, role, &name)?;
        let path = Path::new(ROOT)
            .join(format!("forge-runtime-{role}-{commit}"))
            .join("bin")
            .join(&name);
        let FsResponse::Bytes(bytes) = fs.execute(FsRequest::ReadRootOwnedFile {
            path,
            max_bytes: 128 * 1024 * 1024,
        })?
        else {
            return Err(invalid("expected a protected released executable"));
        };
        if !bytes.starts_with(b"\x7fELF") || format!("{:x}", Sha256::digest(&bytes)) != digest {
            return Err(invalid(
                "proxy base binary differs from its protected smoke receipt",
            ));
        }
        fs.write_bytes(context.join(name), bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_clients::fs::{FsService, MemoryFsClient};
    use serde_json::json;
    use std::cell::RefCell;

    struct Cluster(RefCell<Vec<K3sRequest>>);
    impl IoClient for Cluster {
        type Request = K3sRequest;
        type Response = K3sResponse;
        type Error = K8sError;
        fn execute(&self, req: K3sRequest) -> Result<K3sResponse, K8sError> {
            let text = match req {
                K3sRequest::RuntimeMainCommit => "a".repeat(40),
                K3sRequest::Hostname => "mission-control".into(),
                _ => panic!("unexpected cluster request {req:?}"),
            };
            self.0.borrow_mut().push(req);
            Ok(K3sResponse {
                exit_code: 0,
                stdout: text.into_bytes(),
                stderr: String::new(),
            })
        }
    }
    #[test]
    fn reviewed_main_and_two_independent_protected_receipts_admit_only_matching_bytes() {
        let commit = "a".repeat(40);
        let files = MemoryFsClient::new();
        let fs = FsService::from_io(files.clone());
        let cluster = Cluster(RefCell::default());
        let context = Path::new("/build/context");
        for (i, role) in TOOLS.into_iter().enumerate() {
            let name = format!("forge-{role}");
            let bytes = format!("\x7fELF{name}").into_bytes();
            let path = Path::new(ROOT).join(format!("forge-runtime-{role}-{commit}/bin/{name}"));
            files.seed_root_owned_file(&path, b"corrupt".to_vec());
            let receipt = Path::new(crate::runtime_release::SMOKE_RESULTS_ROOT)
                .join(format!("{commit}.{role}-smoke.json"));
            let signed = json!({"version":1,"source_ref":"refs/heads/main","source_commit":commit,"role":role,"artifact":{"path":format!("bin/{name}"),"sha256":format!("{:x}",Sha256::digest(&bytes))},"status":"passed","cleanup_confirmed":true});
            files.seed_file(&receipt, signed.to_string().into_bytes());
            assert!(prepare(&fs, &cluster, context).is_err());
            files.seed_root_owned_file(&receipt, signed.to_string().into_bytes());
            assert!(prepare(&fs, &cluster, context).is_err());
            assert!(!fs.exists(context.join(&name)).unwrap());
            files.seed_root_owned_file(path, bytes.clone());
            assert_eq!(prepare(&fs, &cluster, context).is_ok(), i == 1);
            assert_eq!(fs.read_bytes(context.join(name)).unwrap(), bytes);
        }
        assert!(cluster
            .0
            .borrow()
            .chunks_exact(2)
            .all(|p| matches!(p, [K3sRequest::Hostname, K3sRequest::RuntimeMainCommit])));
    }
}
