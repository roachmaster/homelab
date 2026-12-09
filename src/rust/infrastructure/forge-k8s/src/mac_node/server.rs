//! Thin Mac Node reconciler and lifecycle (`B1`–`B5`, `B8`, `B9`).

use super::config::{
    MacNodeConfig, EGRESS_GOOGLE_DRIVE, LABEL_FORGE_EGRESS, LABEL_FORGE_NODE,
};
use super::egress::{
    BundleMappingEntry, MacEgressRoleInput, MacEgressRoleTask, STAGING_DIRNAME,
};
use super::port::{
    MacAssignedPod, MacClock, MacEventSpec, MacEventType, MacKubeRequest, MacKubeResponse,
    MacNodeLeaseSpec, MacNodeSpec, MacNodeTaint, MacPodOutcome, MacPodPhase, MacPodStatusPatch,
    SystemMacClock,
};
use crate::error::K8sError;
use crate::port::Sleeper;
use forge_clients::fs::{FsOps, FsRequest};
use forge_clients::process::ProcessOps;
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const KUBELET_VERSION: &str = "v1.31.0-forge-mac-stage1";

/// Startup registration and crash-recovery report (`B1`, `B2`, `B8`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacStartupReport {
    pub node_name: String,
    pub node_resource_version: String,
    pub lease_resource_version: String,
    pub interrupted_pods_failed: Vec<String>,
}

/// Outcome recorded for one assigned pod processed during `reconcile_once`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacPodExecutionOutcome {
    pub pod_name: String,
    pub final_phase: MacPodPhase,
    pub reason: String,
    pub updated_repos: Vec<BundleMappingEntry>,
}

/// Structured report emitted by one heartbeat + pod reconciliation turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacReconcileReport {
    pub node_name: String,
    pub lease_resource_version: String,
    pub processed_pods: Vec<MacPodExecutionOutcome>,
}

fn is_transient_kube_error(err: &K8sError) -> bool {
    matches!(err, K8sError::HttpProbe(_) | K8sError::NotReady(_))
}

/// Thin native macOS virtual-node server driving `MacKubeRequest`, `ProcessOps`, and rooted `FsOps`.
pub struct MacNodeServer<K> {
    config: MacNodeConfig,
    kube: K,
    proc: Arc<dyn ProcessOps>,
    outbox_fs: Arc<dyn FsOps>,
    host_fs: Arc<dyn FsOps>,
    clock: Arc<dyn MacClock>,
    heartbeat_interval: Duration,
}

impl<K: Clone> Clone for MacNodeServer<K> {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            kube: self.kube.clone(),
            proc: Arc::clone(&self.proc),
            outbox_fs: Arc::clone(&self.outbox_fs),
            host_fs: Arc::clone(&self.host_fs),
            clock: Arc::clone(&self.clock),
            heartbeat_interval: self.heartbeat_interval,
        }
    }
}

impl<K> MacNodeServer<K> {
    pub fn new(
        config: MacNodeConfig,
        kube: K,
        proc: Arc<dyn ProcessOps>,
        outbox_fs: Arc<dyn FsOps>,
        host_fs: Arc<dyn FsOps>,
    ) -> Self {
        Self::with_clock(
            config,
            kube,
            proc,
            outbox_fs,
            host_fs,
            Arc::new(SystemMacClock),
        )
    }

    pub fn with_clock(
        config: MacNodeConfig,
        kube: K,
        proc: Arc<dyn ProcessOps>,
        outbox_fs: Arc<dyn FsOps>,
        host_fs: Arc<dyn FsOps>,
        clock: Arc<dyn MacClock>,
    ) -> Self {
        let heartbeat_interval = Duration::from_secs(config.heartbeat_interval_secs.max(1));
        Self {
            config,
            kube,
            proc,
            outbox_fs,
            host_fs,
            clock,
            heartbeat_interval,
        }
    }

    /// Override the NodeLease renewal cadence (e.g., sub-second intervals for deterministic tests).
    pub fn with_heartbeat_interval(mut self, interval: Duration) -> Self {
        self.heartbeat_interval = interval.max(Duration::from_millis(1));
        self
    }

    pub fn config(&self) -> &MacNodeConfig {
        &self.config
    }
}

impl<K> MacNodeServer<K>
where
    K: IoClient<Request = MacKubeRequest, Response = MacKubeResponse, Error = K8sError> + Sync,
{
    /// Register/claim Node `mac-mini` (`B1`), renew `NodeLease` (`B2`), purge orphaned
    /// `.staging/` files (`B7`), and fail any interrupted `Running` pods honestly (`B8`).
    pub fn startup(&self) -> Result<MacStartupReport, K8sError> {
        self.config.validate()?;
        let _ = self
            .outbox_fs
            .execute(FsRequest::RemoveDirAll(PathBuf::from(STAGING_DIRNAME)));
        self.outbox_fs
            .execute(FsRequest::CreateDirAll(PathBuf::from(".")))?;

        let now = self.clock.now_rfc3339();
        let labels = BTreeMap::from([
            (LABEL_FORGE_NODE.to_string(), self.config.node_name.clone()),
            (
                LABEL_FORGE_EGRESS.to_string(),
                EGRESS_GOOGLE_DRIVE.to_string(),
            ),
        ]);
        let MacKubeResponse::NodeEnsured {
            resource_version: node_rv,
        } = self.kube.execute(MacKubeRequest::EnsureNode(MacNodeSpec {
            node_name: self.config.node_name.clone(),
            labels,
            taint: MacNodeTaint::dedicated_mac_egress(),
            capacity: self.config.capacity.clone(),
            os: "darwin".to_string(),
            arch: self.config.arch.clone(),
            kubelet_version: KUBELET_VERSION.to_string(),
            timestamp_rfc3339: now.clone(),
        }))?
        else {
            return Err(K8sError::Parse("unexpected EnsureNode response".into()));
        };

        let lease_rv = self.renew_lease()?;

        let pods = self.list_assigned_pods()?;
        let mut interrupted_pods_failed = Vec::new();
        for pod in pods {
            if pod.deletion_timestamp.is_some() || pod.phase != MacPodPhase::Running {
                continue;
            }
            let message = format!(
                "node `{}` restarted while pod `{}` was in flight; partial staging purged and outbox left untouched",
                self.config.node_name, pod.name
            );
            self.fail_pod(&pod, None, "NodeRestarted", &message)?;
            interrupted_pods_failed.push(pod.name);
        }

        Ok(MacStartupReport {
            node_name: self.config.node_name.clone(),
            node_resource_version: node_rv,
            lease_resource_version: lease_rv,
            interrupted_pods_failed,
        })
    }

    /// Execute one heartbeat + pod watch/execution turn (`B2`–`B8`).
    pub fn reconcile_once(&self) -> Result<MacReconcileReport, K8sError> {
        let lease_rv = self.renew_lease()?;
        let pods = self.list_assigned_pods()?;
        let mut processed_pods = Vec::new();

        for pod in pods {
            if pod.node_name != self.config.node_name
                || pod.namespace != self.config.egress_namespace
                || pod.deletion_timestamp.is_some()
                || pod.phase.is_terminal()
            {
                continue;
            }
            if pod.phase != MacPodPhase::Pending {
                continue;
            }
            let outcome = self.run_with_background_heartbeat(|| self.execute_pending_pod(&pod))?;
            let _ = self.renew_lease()?;
            processed_pods.push(outcome);
        }

        Ok(MacReconcileReport {
            node_name: self.config.node_name.clone(),
            lease_resource_version: lease_rv,
            processed_pods,
        })
    }

    fn run_with_background_heartbeat<T: Send>(&self, work: impl FnOnce() -> T) -> T {
        let stop = (Mutex::new(false), Condvar::new());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (lock, cvar) = &stop;
                let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*done {
                    let (guard, _) = cvar
                        .wait_timeout_while(done, self.heartbeat_interval, |finished| !*finished)
                        .unwrap_or_else(|e| e.into_inner());
                    done = guard;
                    if *done {
                        break;
                    }
                    drop(done);
                    let _ = self.renew_lease();
                    done = lock.lock().unwrap_or_else(|e| e.into_inner());
                }
            });
            let result = work();
            let (lock, cvar) = &stop;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cvar.notify_all();
            result
        })
    }

    /// Run `startup()` followed by bounded or continuous `reconcile_once()` turns with zero retries.
    pub fn serve_bounded(
        &self,
        max_turns: Option<usize>,
        sleeper: &dyn Sleeper,
    ) -> Result<(MacStartupReport, Vec<MacReconcileReport>), K8sError> {
        self.serve_resilient(max_turns, 0, sleeper)
    }

    /// Run `startup()` and `reconcile_once()` with bounded in-process backoff on transient
    /// K3s transport errors (`HttpProbe` / `NotReady`), while failing closed immediately on
    /// configuration, validation, or admission errors.
    pub fn serve_resilient(
        &self,
        max_turns: Option<usize>,
        max_probe_retries: u32,
        sleeper: &dyn Sleeper,
    ) -> Result<(MacStartupReport, Vec<MacReconcileReport>), K8sError> {
        let mut startup_failures = 0u32;
        let startup = loop {
            match self.startup() {
                Ok(rep) => break rep,
                Err(err) if is_transient_kube_error(&err) && startup_failures < max_probe_retries => {
                    startup_failures += 1;
                    sleeper.sleep(self.heartbeat_interval);
                }
                Err(err) => return Err(err),
            }
        };

        let mut turns = Vec::new();
        let mut count = 0usize;
        let mut consecutive_failures = 0u32;
        let mut needs_recovery = false;
        loop {
            if needs_recovery {
                match self.startup() {
                    Ok(_) => {
                        needs_recovery = false;
                    }
                    Err(err)
                        if is_transient_kube_error(&err)
                            && consecutive_failures < max_probe_retries =>
                    {
                        consecutive_failures += 1;
                        sleeper.sleep(self.heartbeat_interval);
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }
            match self.reconcile_once() {
                Ok(report) => {
                    consecutive_failures = 0;
                    turns.push(report);
                    count += 1;
                    if max_turns.is_some_and(|limit| count >= limit) {
                        break;
                    }
                    sleeper.sleep(self.heartbeat_interval);
                }
                Err(err)
                    if is_transient_kube_error(&err)
                        && consecutive_failures < max_probe_retries =>
                {
                    needs_recovery = true;
                    consecutive_failures += 1;
                    sleeper.sleep(self.heartbeat_interval);
                }
                Err(err) => return Err(err),
            }
        }
        Ok((startup, turns))
    }

    fn renew_lease(&self) -> Result<String, K8sError> {
        let MacKubeResponse::LeaseRenewed { resource_version } =
            self.kube.execute(MacKubeRequest::RenewLease(MacNodeLeaseSpec {
                lease_name: self.config.node_name.clone(),
                lease_namespace: self.config.lease_namespace.clone(),
                holder_identity: self.config.node_name.clone(),
                lease_duration_secs: self.config.lease_duration_secs,
                renew_time_micro_rfc3339: self.clock.now_micro_rfc3339(),
            }))?
        else {
            return Err(K8sError::Parse("unexpected RenewLease response".into()));
        };
        Ok(resource_version)
    }

    fn list_assigned_pods(&self) -> Result<Vec<MacAssignedPod>, K8sError> {
        let MacKubeResponse::AssignedPods(pods) =
            self.kube.execute(MacKubeRequest::ListAssignedPods {
                namespace: self.config.egress_namespace.clone(),
                node_name: self.config.node_name.clone(),
            })?
        else {
            return Err(K8sError::Parse("unexpected ListAssignedPods response".into()));
        };
        Ok(pods)
    }

    fn execute_pending_pod(
        &self,
        pod: &MacAssignedPod,
    ) -> Result<MacPodExecutionOutcome, K8sError> {
        if !pod.tolerates_mac_egress {
            let msg = format!(
                "pod `{}` does not tolerate taint `dedicated=mac-egress:NoSchedule`",
                pod.name
            );
            self.fail_pod(pod, None, "UntoleratedTaint", &msg)?;
            return Ok(MacPodExecutionOutcome {
                pod_name: pod.name.clone(),
                final_phase: MacPodPhase::Failed,
                reason: "UntoleratedTaint".to_string(),
                updated_repos: Vec::new(),
            });
        }

        for requested in &pod.requested_repos {
            if self.config.repo(requested).is_none() {
                let msg = format!(
                    "pod `{}` requested unconfigured egress repository `{requested}`",
                    pod.name
                );
                self.fail_pod(pod, None, "InvalidEgressSpec", &msg)?;
                return Ok(MacPodExecutionOutcome {
                    pod_name: pod.name.clone(),
                    final_phase: MacPodPhase::Failed,
                    reason: "InvalidEgressSpec".to_string(),
                    updated_repos: Vec::new(),
                });
            }
        }

        let started_at = self.clock.now_rfc3339();
        self.kube
            .execute(MacKubeRequest::PatchPodStatus(MacPodStatusPatch {
                namespace: pod.namespace.clone(),
                name: pod.name.clone(),
                uid: pod.uid.clone(),
                container_name: pod.container_name.clone(),
                outcome: MacPodOutcome::Running {
                    started_at_rfc3339: started_at.clone(),
                },
            }))?;
        self.kube
            .execute(MacKubeRequest::EmitEvent(MacEventSpec {
                namespace: pod.namespace.clone(),
                pod_name: pod.name.clone(),
                pod_uid: pod.uid.clone(),
                node_name: self.config.node_name.clone(),
                event_type: MacEventType::Normal,
                reason: "Started".to_string(),
                message: format!(
                    "Started Google Drive git-bundle egress on `{}`",
                    self.config.node_name
                ),
                timestamp_rfc3339: started_at.clone(),
            }))?;

        let role = MacEgressRoleTask::new(
            self.config.clone(),
            Arc::clone(&self.proc),
            Arc::clone(&self.outbox_fs),
            Arc::clone(&self.host_fs),
        );
        let token = if pod.uid.is_empty() {
            pod.name.clone()
        } else {
            pod.uid.clone()
        };

        match role.run_detailed(MacEgressRoleInput {
            requested_repos: pod.requested_repos.clone(),
            generated_at_rfc3339: self.clock.now_rfc3339(),
            staging_token: token,
        }) {
            Ok(report) => {
                let finished_at = self.clock.now_rfc3339();
                let summary: Vec<String> = report
                    .updated_repos
                    .iter()
                    .map(|e| format!("{}={} ({} bytes)", e.repo, e.bundle, e.bytes))
                    .collect();
                let msg = format!(
                    "Published verified bundles and mappings.txt: {}",
                    summary.join(", ")
                );
                self.kube
                    .execute(MacKubeRequest::PatchPodStatus(MacPodStatusPatch {
                        namespace: pod.namespace.clone(),
                        name: pod.name.clone(),
                        uid: pod.uid.clone(),
                        container_name: pod.container_name.clone(),
                        outcome: MacPodOutcome::Succeeded {
                            started_at_rfc3339: started_at,
                            finished_at_rfc3339: finished_at.clone(),
                            message: msg.clone(),
                        },
                    }))?;
                self.kube
                    .execute(MacKubeRequest::EmitEvent(MacEventSpec {
                        namespace: pod.namespace.clone(),
                        pod_name: pod.name.clone(),
                        pod_uid: pod.uid.clone(),
                        node_name: self.config.node_name.clone(),
                        event_type: MacEventType::Normal,
                        reason: "Completed".to_string(),
                        message: msg,
                        timestamp_rfc3339: finished_at,
                    }))?;
                Ok(MacPodExecutionOutcome {
                    pod_name: pod.name.clone(),
                    final_phase: MacPodPhase::Succeeded,
                    reason: "Completed".to_string(),
                    updated_repos: report.updated_repos,
                })
            }
            Err((reason, err)) => {
                let msg = err.to_string();
                self.fail_pod(pod, Some(started_at), reason, &msg)?;
                Ok(MacPodExecutionOutcome {
                    pod_name: pod.name.clone(),
                    final_phase: MacPodPhase::Failed,
                    reason: reason.to_string(),
                    updated_repos: Vec::new(),
                })
            }
        }
    }

    fn fail_pod(
        &self,
        pod: &MacAssignedPod,
        started_at: Option<String>,
        reason: &str,
        message: &str,
    ) -> Result<(), K8sError> {
        let finished_at = self.clock.now_rfc3339();
        self.kube
            .execute(MacKubeRequest::PatchPodStatus(MacPodStatusPatch {
                namespace: pod.namespace.clone(),
                name: pod.name.clone(),
                uid: pod.uid.clone(),
                container_name: pod.container_name.clone(),
                outcome: MacPodOutcome::Failed {
                    started_at_rfc3339: started_at,
                    finished_at_rfc3339: finished_at.clone(),
                    reason: reason.to_string(),
                    message: message.to_string(),
                },
            }))?;
        self.kube
            .execute(MacKubeRequest::EmitEvent(MacEventSpec {
                namespace: pod.namespace.clone(),
                pod_name: pod.name.clone(),
                pod_uid: pod.uid.clone(),
                node_name: self.config.node_name.clone(),
                event_type: MacEventType::Warning,
                reason: reason.to_string(),
                message: message.to_string(),
                timestamp_rfc3339: finished_at,
            }))?;
        Ok(())
    }
}

/// Read-only `Task` validating a `MacNodeConfig` YAML file through an injected `FsOps` port.
pub struct MacValidateConfigTask {
    fs: Arc<dyn FsOps>,
}

impl MacValidateConfigTask {
    pub fn new(fs: Arc<dyn FsOps>) -> Self {
        Self { fs }
    }
}

impl Task for MacValidateConfigTask {
    type Input = PathBuf;
    type Output = MacNodeConfig;
    type Error = K8sError;

    fn run(&self, path: Self::Input) -> Result<Self::Output, Self::Error> {
        let bytes = self.fs.read_bytes(path)?;
        let raw = String::from_utf8(bytes)
            .map_err(|e| K8sError::Config(format!("mac-node config UTF-8 error: {e}")))?;
        MacNodeConfig::from_yaml_str(&raw)
    }
}
