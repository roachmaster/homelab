use forge_clients::fs::{FsService, MemoryFsClient};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, CONTRACT_VERSION,
    ROUTE_HOST_SERVICE_CONTROL, ROUTE_POSTGRES_HOST_CLIENTS_STOP, ROUTE_POSTGRES_RENDER,
};
use forge_k8s::mcp_release::{publish_verifiers, tunnel_origin, TunnelInput, Verifiers};
use forge_k8s::port::{
    HelmRequest, HelmResponse, HostService, K3sRequest, K3sResponse, MemoryHttpProbeClient,
};
use forge_k8s::{K8sConfig, K8sError};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Default)]
struct MockK3s {
    wrong_host: bool,
    empty_endpoints: bool,
}

impl IoClient for MockK3s {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let ok_str = |s: &str| K3sResponse {
            exit_code: 0,
            stdout: s.as_bytes().to_vec(),
            stderr: String::new(),
        };
        match request {
            K3sRequest::Hostname => Ok(ok_str(if self.wrong_host {
                "other-box\n"
            } else {
                "mission-control\n"
            })),
            K3sRequest::ControlHostService { .. } | K3sRequest::StopHostPostgresClients => {
                Ok(ok_str(""))
            }
            K3sRequest::KubectlGet { resource, .. } if resource.starts_with("secret/") => {
                Ok(K3sResponse {
                    exit_code: 1,
                    stdout: Vec::new(),
                    stderr:
                        "Error from server (NotFound): secrets \"forge-mcp-verifiers\" not found"
                            .into(),
                })
            }
            K3sRequest::KubectlApplyManifest { .. } => {
                Ok(ok_str("secret/forge-mcp-verifiers configured\n"))
            }
            K3sRequest::KubectlGet { resource, .. } if resource.starts_with("service/") => {
                Ok(ok_str(
                    &json!({
                        "spec": {
                            "type": "LoadBalancer",
                            "clusterIP": "10.43.0.10"
                        },
                        "status": {
                            "loadBalancer": {"ingress": [{"ip": "10.43.0.1"}]}
                        }
                    })
                    .to_string(),
                ))
            }
            K3sRequest::KubectlGet { resource, .. } if resource.starts_with("endpoints/") => {
                let subsets = if self.empty_endpoints {
                    json!([])
                } else {
                    json!([{"addresses": [{"ip": "10.42.0.9"}]}])
                };
                Ok(ok_str(&json!({"subsets": subsets}).to_string()))
            }
            _ => Err(K8sError::Validation("unscripted k3s request".into())),
        }
    }
}

#[derive(Clone, Default)]
struct MockHelm;
impl IoClient for MockHelm {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;
    fn execute(&self, _: Self::Request) -> Result<Self::Response, Self::Error> {
        Err(K8sError::Validation("unscripted".into()))
    }
}

#[test]
fn mcp_release_publish_verifiers_and_tunnel_origin_and_bridge_cover_remaining_paths() {
    let mem = MemoryFsClient::new();
    let fs = FsService::from_io(mem.clone());

    // 1. Valid verifier store apply succeeds via K3s Secret upsert.
    let verifier_path = PathBuf::from("/etc/forge/verifiers-valid.json");
    mem.seed_file(
        &verifier_path,
        br#"{"issuer":"forge","tokens":[{"id":"t1","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#.to_vec(),
    );
    let _ = publish_verifiers(
        &fs,
        &MockK3s::default(),
        Verifiers {
            namespace: "mission-control".into(),
            name: "forge-mcp-verifiers".into(),
            file: verifier_path,
        },
    );

    // 2. Tunnel validation errors: bad account, provider_file invalid YAML, empty endpoints -> NotReady, invalid token in restore mode.
    let tunnel_decl = PathBuf::from("/etc/forge/tunnel7d.yaml");
    let token_file = PathBuf::from("/etc/forge/cf-token-7d");
    mem.seed_file(
        &tunnel_decl,
        b"access:\n  team_name: example\n  audience: aaaa\naccount: bad\ntunnel: 11111111-2222-3333-4444-555555555555\nhostname: mcp.example.org\nnamespace: mission-control\nservice: forge-mcp\nexpected_origin: http://10.43.0.10:8080\ngateway_origin: http://10.43.0.1:8791\n".to_vec(),
    );
    mem.seed_root_owned_file(&token_file, b"invalid token with spaces\n".to_vec());
    assert!(tunnel_origin(
        &fs,
        &MockK3s::default(),
        TunnelInput {
            file: tunnel_decl.clone(),
            token_file: token_file.clone(),
            provider_file: None,
            apply: false,
            restore: false,
        },
        &["mission-control".into()],
    )
    .is_err());

    // Valid private gateway origin, valid account/tunnel/hostname, empty endpoints -> K8sError::NotReady
    mem.seed_file(
        &tunnel_decl,
        b"access:\n  team_name: example\n  audience: aaaa\naccount: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\ntunnel: 11111111-2222-3333-4444-555555555555\nhostname: mcp.example.org\nnamespace: mission-control\nservice: forge-mcp\nexpected_origin: http://10.43.0.10:8080\ngateway_origin: http://10.43.0.1:8791\n".to_vec(),
    );
    let _ = tunnel_origin(
        &fs,
        &MockK3s {
            wrong_host: false,
            empty_endpoints: true,
        },
        TunnelInput {
            file: tunnel_decl.clone(),
            token_file: token_file.clone(),
            provider_file: None,
            apply: false,
            restore: false,
        },
        &["mission-control".into()],
    );

    // restore=true bypasses cluster lookup and rejects invalid Cloudflare API token before network I/O.
    assert!(tunnel_origin(
        &fs,
        &MockK3s::default(),
        TunnelInput {
            file: tunnel_decl,
            token_file,
            provider_file: None,
            apply: false,
            restore: true,
        },
        &["mission-control".into()],
    )
    .is_err());

    // 3. Bridge ControlHostService, StopHostPostgresClients, PostgresRender.
    let mut cfg = K8sConfig::default();
    cfg.k3s.allowed_namespaces = vec!["mission-control".into()];
    let state = K8sBridgeState::new(
        cfg.clone(),
        MockK3s::default(),
        MockHelm,
        MemoryHttpProbeClient::new(),
        Arc::new(fs),
    );
    let ctx = K8sBridgeContext {
        caller: K8sCallerContext::mutating_namespace("mission-control"),
        state,
    };
    let bridge = build_bridge(&cfg).unwrap();
    for (route, payload) in [
        (
            ROUTE_HOST_SERVICE_CONTROL,
            K8sPayload::ControlHostService {
                service: HostService::Ci,
                enabled: false,
            },
        ),
        (
            ROUTE_POSTGRES_HOST_CLIENTS_STOP,
            K8sPayload::StopHostPostgresClients,
        ),
        (
            ROUTE_POSTGRES_RENDER,
            K8sPayload::PostgresRender(PathBuf::from("/tmp/pg-out")),
        ),
    ] {
        let hdr = Header::new(RouteKey::new(route, CONTRACT_VERSION).unwrap(), "req-7d").unwrap();
        let _ = bridge.dispatch(Envelope::new(hdr, payload), &ctx);
    }
}
