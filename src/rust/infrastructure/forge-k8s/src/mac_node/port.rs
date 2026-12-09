//! Capability-owned `IoClient` port, clock trait, and deterministic in-memory double
//! for the Forge Mac Node Kubernetes control-plane boundary.

use super::config::{
    MacNodeCapacity, TAINT_DEDICATED_EFFECT, TAINT_DEDICATED_KEY, TAINT_DEDICATED_VALUE,
};
use crate::error::K8sError;
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Taint advertised on the `mac-mini` Kubernetes `Node`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacNodeTaint {
    pub key: String,
    pub value: String,
    pub effect: String,
}

impl MacNodeTaint {
    pub fn dedicated_mac_egress() -> Self {
        Self {
            key: TAINT_DEDICATED_KEY.to_string(),
            value: TAINT_DEDICATED_VALUE.to_string(),
            effect: TAINT_DEDICATED_EFFECT.to_string(),
        }
    }
}

/// Typed `Node` registration and status claim payload (`B1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacNodeSpec {
    pub node_name: String,
    pub labels: BTreeMap<String, String>,
    pub taint: MacNodeTaint,
    pub capacity: MacNodeCapacity,
    pub os: String,
    pub arch: String,
    pub kubelet_version: String,
    pub timestamp_rfc3339: String,
}

/// Typed `coordination.k8s.io/v1` `Lease` renewal payload (`B2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacNodeLeaseSpec {
    pub lease_name: String,
    pub lease_namespace: String,
    pub holder_identity: String,
    pub lease_duration_secs: i32,
    pub renew_time_micro_rfc3339: String,
}

/// Observed Kubernetes `Pod` lifecycle phase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacPodPhase {
    Pending,
    Running,
    Succeeded,
    Failed,
    Unknown(String),
}

impl MacPodPhase {
    pub fn as_k8s_str(&self) -> &str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Succeeded => "Succeeded",
            Self::Failed => "Failed",
            Self::Unknown(other) => other.as_str(),
        }
    }

    pub fn from_k8s_str(raw: &str) -> Self {
        match raw {
            "" | "Pending" => Self::Pending,
            "Running" => Self::Running,
            "Succeeded" => Self::Succeeded,
            "Failed" => Self::Failed,
            other => Self::Unknown(other.to_string()),
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed)
    }
}

/// Typed representation of a pod listed from `mac-egress` (`B3`, `B4`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacAssignedPod {
    pub name: String,
    pub namespace: String,
    pub uid: String,
    pub resource_version: String,
    pub node_name: String,
    pub container_name: String,
    pub phase: MacPodPhase,
    pub deletion_timestamp: Option<String>,
    pub tolerates_mac_egress: bool,
    /// Explicit subset of repo names requested by the pod; empty means all configured repos.
    pub requested_repos: Vec<String>,
}

/// Terminal or running transition details patched onto `/status` (`B5`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacPodOutcome {
    Running {
        started_at_rfc3339: String,
    },
    Succeeded {
        started_at_rfc3339: String,
        finished_at_rfc3339: String,
        message: String,
    },
    Failed {
        started_at_rfc3339: Option<String>,
        finished_at_rfc3339: String,
        reason: String,
        message: String,
    },
}

/// Honest pod status update payload (`B5`, `B8`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacPodStatusPatch {
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub container_name: String,
    pub outcome: MacPodOutcome,
}

impl MacPodStatusPatch {
    pub fn phase(&self) -> MacPodPhase {
        match &self.outcome {
            MacPodOutcome::Running { .. } => MacPodPhase::Running,
            MacPodOutcome::Succeeded { .. } => MacPodPhase::Succeeded,
            MacPodOutcome::Failed { .. } => MacPodPhase::Failed,
        }
    }

    pub fn reason(&self) -> &str {
        match &self.outcome {
            MacPodOutcome::Running { .. } => "Started",
            MacPodOutcome::Succeeded { .. } => "Completed",
            MacPodOutcome::Failed { reason, .. } => reason.as_str(),
        }
    }

    pub fn message(&self) -> &str {
        match &self.outcome {
            MacPodOutcome::Running { .. } => "Executing Mac Google Drive egress tasks",
            MacPodOutcome::Succeeded { message, .. } | MacPodOutcome::Failed { message, .. } => {
                message.as_str()
            }
        }
    }
}

/// Event severity for Kubernetes `core/v1` `Event` objects (`B5`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacEventType {
    Normal,
    Warning,
}

impl MacEventType {
    pub fn as_k8s_str(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Warning => "Warning",
        }
    }
}

/// Typed `core/v1` `Event` emitted for start, completion, failure, or restart recovery (`B5`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacEventSpec {
    pub namespace: String,
    pub pod_name: String,
    pub pod_uid: String,
    pub node_name: String,
    pub event_type: MacEventType,
    pub reason: String,
    pub message: String,
    pub timestamp_rfc3339: String,
}

/// Narrow typed request contract for the Mac Node Kubernetes `IoClient` port (`S1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacKubeRequest {
    EnsureNode(MacNodeSpec),
    RenewLease(MacNodeLeaseSpec),
    ListAssignedPods {
        namespace: String,
        node_name: String,
    },
    PatchPodStatus(MacPodStatusPatch),
    EmitEvent(MacEventSpec),
}

/// Narrow typed response contract for the Mac Node Kubernetes `IoClient` port (`S1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacKubeResponse {
    NodeEnsured { resource_version: String },
    LeaseRenewed { resource_version: String },
    AssignedPods(Vec<MacAssignedPod>),
    PodStatusPatched { resource_version: String },
    EventEmitted { event_name: String },
}

/// Clock abstraction supplying UTC RFC-3339 timestamps without external crate dependencies.
pub trait MacClock: Send + Sync {
    fn now_unix_secs(&self) -> u64;

    fn now_rfc3339(&self) -> String {
        format_unix_rfc3339(self.now_unix_secs())
    }

    fn now_micro_rfc3339(&self) -> String {
        format_unix_rfc3339_micro(self.now_unix_secs())
    }
}

/// Production UTC wall clock backed by `std::time::SystemTime`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemMacClock;

impl MacClock for SystemMacClock {
    fn now_unix_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

/// Deterministic clock double for offline unit, component, and BDD tests.
#[derive(Clone, Debug)]
pub struct FixedMacClock {
    unix_secs: Arc<Mutex<u64>>,
}

impl FixedMacClock {
    pub fn new(initial_unix_secs: u64) -> Self {
        Self {
            unix_secs: Arc::new(Mutex::new(initial_unix_secs)),
        }
    }

    pub fn advance_secs(&self, delta: u64) {
        let mut g = self.unix_secs.lock().unwrap_or_else(|p| p.into_inner());
        *g = g.saturating_add(delta);
    }
}

impl MacClock for FixedMacClock {
    fn now_unix_secs(&self) -> u64 {
        *self.unix_secs.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Format Unix epoch seconds into `YYYY-MM-DDTHH:MM:SSZ` (Howard Hinnant civil-from-days).
pub fn format_unix_rfc3339(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = civil_utc_parts(unix_secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Format Unix epoch seconds into `YYYY-MM-DDTHH:MM:SS.000000Z` (`coordination/v1` `MicroTime`).
pub fn format_unix_rfc3339_micro(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = civil_utc_parts(unix_secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.000000Z")
}

fn civil_utc_parts(unix_secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (unix_secs / 86_400) as i64;
    let rem = (unix_secs % 86_400) as u32;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    (y, m, d, hour, minute, second)
}

#[derive(Clone, Debug)]
struct IdentityScope {
    node_name: String,
    egress_namespace: String,
    lease_namespace: String,
}

#[derive(Default, Debug)]
struct MemoryKubeState {
    scope: Option<IdentityScope>,
    nodes: BTreeMap<String, MacNodeSpec>,
    node_ready: BTreeMap<String, bool>,
    leases: BTreeMap<(String, String), MacNodeLeaseSpec>,
    pods: BTreeMap<(String, String), MacAssignedPod>,
    status_patches: Vec<MacPodStatusPatch>,
    events: Vec<MacEventSpec>,
    recorded: Vec<MacKubeRequest>,
    next_rv: u64,
}

/// Deterministic in-memory `MacKubeRequest` `IoClient` double enforcing `B1`–`B5` and `B9`.
#[derive(Clone, Default, Debug)]
pub struct MemoryMacKubeClient {
    state: Arc<Mutex<MemoryKubeState>>,
}

impl MemoryMacKubeClient {
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a double enforcing `B9` node and namespace credential scoping.
    pub fn scoped(
        node_name: impl Into<String>,
        egress_namespace: impl Into<String>,
        lease_namespace: impl Into<String>,
    ) -> Self {
        let st = MemoryKubeState {
            scope: Some(IdentityScope {
                node_name: node_name.into(),
                egress_namespace: egress_namespace.into(),
                lease_namespace: lease_namespace.into(),
            }),
            ..MemoryKubeState::default()
        };
        Self {
            state: Arc::new(Mutex::new(st)),
        }
    }

    pub fn seed_pod(&self, pod: MacAssignedPod) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.pods
            .insert((pod.namespace.clone(), pod.name.clone()), pod);
    }

    /// Simulate lease expiration (`B2`) when the Mac process stops or sleeps.
    pub fn expire_lease(&self, lease_namespace: &str, node_name: &str) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.leases
            .remove(&(lease_namespace.to_string(), node_name.to_string()));
        if let Some(ready) = st.node_ready.get_mut(node_name) {
            *ready = false;
        }
    }

    pub fn is_node_ready(&self, node_name: &str) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .node_ready
            .get(node_name)
            .copied()
            .unwrap_or(false)
    }

    pub fn node(&self, node_name: &str) -> Option<MacNodeSpec> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .nodes
            .get(node_name)
            .cloned()
    }

    pub fn lease(&self, lease_namespace: &str, lease_name: &str) -> Option<MacNodeLeaseSpec> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .leases
            .get(&(lease_namespace.to_string(), lease_name.to_string()))
            .cloned()
    }

    pub fn pod(&self, namespace: &str, name: &str) -> Option<MacAssignedPod> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pods
            .get(&(namespace.to_string(), name.to_string()))
            .cloned()
    }

    pub fn status_patches(&self) -> Vec<MacPodStatusPatch> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .status_patches
            .clone()
    }

    pub fn events(&self) -> Vec<MacEventSpec> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .events
            .clone()
    }

    pub fn recorded_requests(&self) -> Vec<MacKubeRequest> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded
            .clone()
    }
}

impl IoClient for MemoryMacKubeClient {
    type Request = MacKubeRequest;
    type Response = MacKubeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(scope) = &st.scope {
            check_scope(scope, &st.pods, &request)?;
        }
        st.recorded.push(request.clone());
        st.next_rv += 1;
        let rv = st.next_rv.to_string();

        match request {
            MacKubeRequest::EnsureNode(spec) => {
                st.node_ready.insert(spec.node_name.clone(), true);
                st.nodes.insert(spec.node_name.clone(), spec);
                Ok(MacKubeResponse::NodeEnsured {
                    resource_version: rv,
                })
            }
            MacKubeRequest::RenewLease(spec) => {
                st.node_ready.insert(spec.holder_identity.clone(), true);
                st.leases.insert(
                    (spec.lease_namespace.clone(), spec.lease_name.clone()),
                    spec,
                );
                Ok(MacKubeResponse::LeaseRenewed {
                    resource_version: rv,
                })
            }
            MacKubeRequest::ListAssignedPods {
                namespace,
                node_name,
            } => {
                let list = st
                    .pods
                    .values()
                    .filter(|p| p.namespace == namespace && p.node_name == node_name)
                    .cloned()
                    .collect();
                Ok(MacKubeResponse::AssignedPods(list))
            }
            MacKubeRequest::PatchPodStatus(patch) => {
                let key = (patch.namespace.clone(), patch.name.clone());
                let pod = st.pods.get_mut(&key).ok_or_else(|| {
                    K8sError::NotReady(format!("pod {}/{} not found", key.0, key.1))
                })?;
                if !patch.uid.is_empty() && pod.uid != patch.uid {
                    return Err(K8sError::Validation(format!(
                        "pod {}/{} uid mismatch (expected {}, got {})",
                        key.0, key.1, pod.uid, patch.uid
                    )));
                }
                pod.phase = patch.phase();
                pod.resource_version = rv.clone();
                st.status_patches.push(patch);
                Ok(MacKubeResponse::PodStatusPatched {
                    resource_version: rv,
                })
            }
            MacKubeRequest::EmitEvent(event) => {
                let event_name = format!("{}.mac-node-{rv}", event.pod_name);
                st.events.push(event);
                Ok(MacKubeResponse::EventEmitted { event_name })
            }
        }
    }
}

fn check_scope(
    scope: &IdentityScope,
    pods: &BTreeMap<(String, String), MacAssignedPod>,
    request: &MacKubeRequest,
) -> Result<(), K8sError> {
    match request {
        MacKubeRequest::EnsureNode(spec) if spec.node_name != scope.node_name => {
            Err(K8sError::Admission(format!(
                "scoped credential `{}` cannot mutate node `{}`",
                scope.node_name, spec.node_name
            )))
        }
        MacKubeRequest::RenewLease(spec)
            if spec.lease_namespace != scope.lease_namespace
                || spec.lease_name != scope.node_name
                || spec.holder_identity != scope.node_name =>
        {
            Err(K8sError::Admission(format!(
                "scoped credential `{}` cannot renew lease `{}/{}`",
                scope.node_name, spec.lease_namespace, spec.lease_name
            )))
        }
        MacKubeRequest::ListAssignedPods {
            namespace,
            node_name,
        } if namespace != &scope.egress_namespace || node_name != &scope.node_name => {
            Err(K8sError::Admission(format!(
                "scoped credential `{}` cannot watch `{namespace}` for node `{node_name}`",
                scope.node_name
            )))
        }
        MacKubeRequest::PatchPodStatus(patch) => {
            if patch.namespace != scope.egress_namespace {
                return Err(K8sError::Admission(format!(
                    "scoped credential `{}` cannot patch pod in namespace `{}`",
                    scope.node_name, patch.namespace
                )));
            }
            if let Some(existing) = pods.get(&(patch.namespace.clone(), patch.name.clone())) {
                if existing.node_name != scope.node_name {
                    return Err(K8sError::Admission(format!(
                        "scoped credential `{}` cannot patch pod `{}` assigned to `{}`",
                        scope.node_name, patch.name, existing.node_name
                    )));
                }
            }
            Ok(())
        }
        MacKubeRequest::EmitEvent(ev)
            if ev.namespace != scope.egress_namespace || ev.node_name != scope.node_name =>
        {
            Err(K8sError::Admission(format!(
                "scoped credential `{}` cannot emit event in `{}` for `{}`",
                scope.node_name, ev.namespace, ev.node_name
            )))
        }
        _ => Ok(()),
    }
}
