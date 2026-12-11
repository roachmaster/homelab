//! Forge Kubernetes (`k3s`) and `Helm` capability crate.
//!
//! All operations execute over narrow typed `IoClient` ports backed by bounded
//! CLI process execution (explicit `argv`, explicit timeouts, zero shells),
//! synchronous `Task` units with `DescribeCommand` metadata, effect-free
//! `PreparedGroup` bootstrap registration, and header-routed `Bridge` admission.

pub mod agent_bundle;
pub mod agent_smoke;
pub mod assembly;
pub mod bridge;
pub mod config;
pub mod describe;
pub mod error;
pub mod helm;
pub mod host_firewall;
pub mod jetstream;
pub mod k3s;
pub mod mac_node;
mod manager_draft;
pub mod pod_gc;
pub mod port;
mod postgres_host_migration;
pub mod recorded;
pub mod runtime_release;
pub mod tcp_forward;
pub mod validation;
pub mod verify;

pub use assembly::{
    register, HelmClientFactory, HelmClientRecipe, K3sClientFactory, K3sClientRecipe, K8sFactories,
    GROUP_ID, HELM_CLIENT_BINDING, K3S_CLIENT_BINDING,
};
pub use bridge::{
    build_bridge, BridgeBuildError, K8sAdmissionPolicy, K8sBridge, K8sBridgeContext,
    K8sBridgeState, K8sCallerContext, K8sKind, K8sPayload, K8sResponse, CONTRACT_VERSION,
    EPHEMERAL_SMOKE_PREFIX,
};
pub use config::{HelmConfig, K3sConfig, K8sConfig};
pub use describe::K8sCommandCatalog;
pub use error::K8sError;
pub use mac_node::{
    register_mac_node, MacKubeClientFactory, MacKubeClientRecipe, MacKubeRequest, MacKubeResponse,
    MacNodeConfig, MacNodeFactories, MacNodeServer, MacNodeServerFactory, MacNodeServerRecipe,
    MacRepoEgressConfig, MemoryMacKubeClient, TlsMacKubeClient, MAC_KUBE_CLIENT_BINDING,
    MAC_NODE_GROUP_ID, MAC_NODE_SERVER_BINDING,
};
pub use port::{
    CliHelmClient, CliK3sClient, HelmRequest, HelmResponse, HttpProbeRequest, HttpProbeResponse,
    K3sRequest, K3sResponse, KubectlOutput, MemoryHttpProbeClient, NoopSleeper,
    PostgresSchemaBudget, Sleeper, StdSleeper, TcpHttpProbeClient,
};
pub use recorded::{
    RecordedHelmClient, RecordedHttpProbeClient, RecordedK3sClient, RecordedLiveSmokeCluster,
};

pub mod mcp_release;

pub mod load_balancer;

pub mod base_image;
