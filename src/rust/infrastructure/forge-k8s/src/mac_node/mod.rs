//! Thin native macOS virtual-node capability (`mac-mini`) for Google Drive git-bundle egress.

pub mod assembly;
pub mod config;
pub mod egress;
pub mod kube_api;
pub mod port;
pub mod server;

pub use assembly::{
    register_mac_node, MacKubeClientFactory, MacKubeClientRecipe, MacNodeFactories,
    MacNodeServerFactory, MacNodeServerRecipe, MAC_KUBE_CLIENT_BINDING, MAC_NODE_GROUP_ID,
    MAC_NODE_SERVER_BINDING,
};
pub use config::{
    MacNodeCapacity, MacNodeConfig, MacRepoEgressConfig, ANNOTATION_EGRESS_REPOS,
    DEFAULT_KNOWN_HOSTS_PATH, DEFAULT_MAC_EGRESS_NAMESPACE, DEFAULT_MAC_NODE_NAME,
    DEFAULT_NODE_LEASE_NAMESPACE, DEFAULT_OUTBOX_DIR, DEFAULT_QUARANTINE_DIR, EGRESS_GOOGLE_DRIVE,
    ENV_EGRESS_REPOS, LABEL_FORGE_EGRESS, LABEL_FORGE_NODE, TAINT_DEDICATED_EFFECT,
    TAINT_DEDICATED_KEY, TAINT_DEDICATED_VALUE,
};
pub use egress::{
    format_mappings_txt, parse_mappings_txt, BundleMappingEntry, EgressBundleInput,
    EgressBundleOutput, EgressBundleTask, EgressFetchOutput, EgressFetchTask, EgressMappingsInput,
    EgressMappingsTask, EgressPublishInput, EgressPublishTask, EgressVerifyInput, EgressVerifyTask,
    MacEgressRoleInput, MacEgressRoleReport, MacEgressRoleTask, MAPPINGS_FILENAME, STAGING_DIRNAME,
};
pub use kube_api::TlsMacKubeClient;
pub use port::{
    format_unix_rfc3339, format_unix_rfc3339_micro, FixedMacClock, MacAssignedPod, MacClock,
    MacEventSpec, MacEventType, MacKubeRequest, MacKubeResponse, MacNodeLeaseSpec, MacNodeSpec,
    MacNodeTaint, MacPodOutcome, MacPodPhase, MacPodStatusPatch, MemoryMacKubeClient,
    SystemMacClock,
};
pub use server::{
    MacNodeServer, MacPodExecutionOutcome, MacReconcileReport, MacStartupReport,
    MacValidateConfigTask,
};
