//! Pure-Rust terminal-pod reaper policy, configuration, RFC3339 parser, and typed `IoClient` port.

use crate::error::K8sError;
use crate::validation::{validate_dns_label, validate_https_url, validate_no_parent_traversal};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const DEFAULT_API_SERVER_URL: &str = "https://kubernetes.default.svc";
pub const DEFAULT_CA_CERT_PATH: &str = "/run/forge-kube/ca.crt";
pub const DEFAULT_BEARER_TOKEN_PATH: &str = "/run/forge-kube/token";
pub const DEFAULT_FAILED_MIN_AGE_SECS: u64 = 1800;
pub const DEFAULT_SUCCEEDED_MIN_AGE_SECS: u64 = 3600;
pub const DEFAULT_WORKSPACE_WRITER_MIN_AGE_SECS: u64 = 7200;
pub const DEFAULT_MAX_DELETES_PER_RUN: usize = 200;
pub const DEFAULT_LIST_PAGE_LIMIT: usize = 50;
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 10;
pub const LABEL_WORKSPACE_LEASE: &str = "forge.thedevex.com/workspace-lease";

const MIN_RETENTION_SECS: u64 = 60;
const MAX_DELETES_UPPER_BOUND: usize = 1000;
const MAX_LIST_PAGE_LIMIT: usize = 500;
const MAX_TIMEOUT_SECS: u64 = 120;

fn default_namespaces() -> Vec<String> {
    [
        "cicd",
        "mission-control",
        "database",
        "mac-egress",
        "kube-system",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// Terminal and non-terminal Kubernetes pod lifecycle phases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PodGcPhase {
    Pending,
    Running,
    Succeeded,
    Failed,
    Unknown,
}

impl PodGcPhase {
    pub fn from_k8s_str(value: &str) -> Self {
        match value {
            "Pending" => Self::Pending,
            "Running" => Self::Running,
            "Succeeded" => Self::Succeeded,
            "Failed" => Self::Failed,
            _ => Self::Unknown,
        }
    }

    pub const fn as_k8s_str(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Succeeded => "Succeeded",
            Self::Failed => "Failed",
            Self::Unknown => "Unknown",
        }
    }
}

/// Configuration for one `forge-pod-gc` sweep across managed namespaces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PodGcConfig {
    pub api_server_url: String,
    pub ca_cert_path: PathBuf,
    pub bearer_token_path: PathBuf,
    pub namespaces: Vec<String>,
    pub failed_min_age_secs: u64,
    pub succeeded_min_age_secs: u64,
    pub workspace_writer_min_age_secs: u64,
    pub max_deletes_per_run: usize,
    pub list_page_limit: usize,
    pub request_timeout_secs: u64,
    pub dry_run: bool,
}

impl Default for PodGcConfig {
    fn default() -> Self {
        Self {
            api_server_url: DEFAULT_API_SERVER_URL.to_string(),
            ca_cert_path: PathBuf::from(DEFAULT_CA_CERT_PATH),
            bearer_token_path: PathBuf::from(DEFAULT_BEARER_TOKEN_PATH),
            namespaces: default_namespaces(),
            failed_min_age_secs: DEFAULT_FAILED_MIN_AGE_SECS,
            succeeded_min_age_secs: DEFAULT_SUCCEEDED_MIN_AGE_SECS,
            workspace_writer_min_age_secs: DEFAULT_WORKSPACE_WRITER_MIN_AGE_SECS,
            max_deletes_per_run: DEFAULT_MAX_DELETES_PER_RUN,
            list_page_limit: DEFAULT_LIST_PAGE_LIMIT,
            request_timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
            dry_run: false,
        }
    }
}

impl PodGcConfig {
    pub fn from_yaml_str(raw: &str) -> Result<Self, K8sError> {
        let cfg: Self = serde_yaml_ng::from_str(raw)
            .map_err(|e| K8sError::Config(format!("parse pod-gc YAML: {e}")))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn normalized_api_server_url(&self) -> &str {
        self.api_server_url.trim_end_matches('/')
    }

    pub fn validate(&self) -> Result<(), K8sError> {
        validate_https_url("api_server_url", self.normalized_api_server_url())?;
        validate_no_parent_traversal("ca_cert_path", &self.ca_cert_path)?;
        validate_no_parent_traversal("bearer_token_path", &self.bearer_token_path)?;
        if self.namespaces.is_empty() {
            return Err(K8sError::Validation(
                "pod-gc requires at least one managed namespace".into(),
            ));
        }
        let mut seen = BTreeSet::new();
        for ns in &self.namespaces {
            validate_dns_label("namespace", ns)?;
            if !seen.insert(ns.as_str()) {
                return Err(K8sError::Validation(format!(
                    "duplicate pod-gc namespace `{ns}`"
                )));
            }
        }
        if self.failed_min_age_secs < MIN_RETENTION_SECS {
            return Err(K8sError::Validation(format!(
                "failed_min_age_secs must be >= {MIN_RETENTION_SECS}"
            )));
        }
        if self.succeeded_min_age_secs < MIN_RETENTION_SECS {
            return Err(K8sError::Validation(format!(
                "succeeded_min_age_secs must be >= {MIN_RETENTION_SECS}"
            )));
        }
        let max_base = self.failed_min_age_secs.max(self.succeeded_min_age_secs);
        if self.workspace_writer_min_age_secs < max_base {
            return Err(K8sError::Validation(
                "workspace_writer_min_age_secs must be >= failed and succeeded min ages".into(),
            ));
        }
        if !(1..=MAX_DELETES_UPPER_BOUND).contains(&self.max_deletes_per_run) {
            return Err(K8sError::Validation(format!(
                "max_deletes_per_run must be in 1..={MAX_DELETES_UPPER_BOUND}"
            )));
        }
        if !(1..=MAX_LIST_PAGE_LIMIT).contains(&self.list_page_limit) {
            return Err(K8sError::Validation(format!(
                "list_page_limit must be in 1..={MAX_LIST_PAGE_LIMIT}"
            )));
        }
        if !(1..=MAX_TIMEOUT_SECS).contains(&self.request_timeout_secs) {
            return Err(K8sError::Validation(format!(
                "request_timeout_secs must be in 1..={MAX_TIMEOUT_SECS}"
            )));
        }
        Ok(())
    }
}

/// Validate a Kubernetes pod name (RFC-1123 subdomain, `1..=253` bytes, no `..`).
pub fn validate_pod_name(name: &str) -> Result<(), K8sError> {
    if name.is_empty() || name.len() > 253 {
        return Err(K8sError::Validation(
            "pod name must be between 1 and 253 characters".into(),
        ));
    }
    let bytes = name.as_bytes();
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let last = bytes[bytes.len() - 1];
    let last_ok = last.is_ascii_lowercase() || last.is_ascii_digit();
    if !first_ok || !last_ok || name.contains("..") {
        return Err(K8sError::Validation(format!(
            "pod name `{name}` must be a valid RFC-1123 subdomain"
        )));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
    {
        return Err(K8sError::Validation(format!(
            "pod name `{name}` contains invalid characters"
        )));
    }
    Ok(())
}

/// Normalized pod observation extracted from a Kubernetes `v1/PodList`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedPod {
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub phase: PodGcPhase,
    pub reference_unix_secs: Option<u64>,
    pub is_terminating: bool,
    pub has_workspace_lease: bool,
}

/// Candidate terminal pod selected by `PodGcTask`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodGcCandidate {
    pub namespace: String,
    pub name: String,
    pub uid: String,
    pub phase: PodGcPhase,
    pub age_secs: u64,
    pub deleted: bool,
}

/// Input to a synchronous `PodGcTask` sweep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PodGcInput {
    pub now_unix_secs: u64,
}

/// Structured summary returned by one `PodGcTask` sweep.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodGcReport {
    pub dry_run: bool,
    pub now_unix_secs: u64,
    pub scanned_pods: usize,
    pub active_skipped: usize,
    pub young_skipped: usize,
    pub writer_lease_protected: usize,
    pub cap_deferred: usize,
    pub already_absent: usize,
    pub candidates: Vec<PodGcCandidate>,
}

/// Narrow Kubernetes REST requests issued by `PodGcTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PodGcKubeRequest {
    ListNamespacePods {
        namespace: String,
    },
    DeletePod {
        namespace: String,
        name: String,
        uid: String,
    },
}

/// Responses returned by the `PodGcTask` Kubernetes `IoClient`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PodGcKubeResponse {
    NamespacePods(Vec<ObservedPod>),
    PodDeleted { already_absent: bool },
}

/// Pure synchronous terminal-pod reaper `Task`.
pub struct PodGcTask<C> {
    config: PodGcConfig,
    client: C,
}

impl<C> PodGcTask<C> {
    pub fn new(config: PodGcConfig, client: C) -> Result<Self, K8sError> {
        config.validate()?;
        Ok(Self { config, client })
    }

    pub fn config(&self) -> &PodGcConfig {
        &self.config
    }
}

impl<C> Task for PodGcTask<C>
where
    C: IoClient<Request = PodGcKubeRequest, Response = PodGcKubeResponse, Error = K8sError>,
{
    type Input = PodGcInput;
    type Output = PodGcReport;
    type Error = K8sError;

    fn run(&self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        self.config.validate()?;
        let mut scanned_pods = 0usize;
        let mut active_skipped = 0usize;
        let mut young_skipped = 0usize;
        let mut writer_lease_protected = 0usize;
        let mut eligible: Vec<(ObservedPod, u64)> = Vec::new();

        for ns in &self.config.namespaces {
            let resp = self.client.execute(PodGcKubeRequest::ListNamespacePods {
                namespace: ns.clone(),
            })?;
            let PodGcKubeResponse::NamespacePods(mut pods) = resp else {
                return Err(K8sError::Parse(
                    "unexpected response for ListNamespacePods".into(),
                ));
            };
            pods.sort_by(|a, b| a.name.cmp(&b.name));
            for pod in pods {
                if &pod.namespace != ns {
                    continue;
                }
                scanned_pods += 1;
                if pod.is_terminating {
                    active_skipped += 1;
                    continue;
                }
                let base_min_age = match pod.phase {
                    PodGcPhase::Failed => self.config.failed_min_age_secs,
                    PodGcPhase::Succeeded => self.config.succeeded_min_age_secs,
                    PodGcPhase::Pending | PodGcPhase::Running | PodGcPhase::Unknown => {
                        active_skipped += 1;
                        continue;
                    }
                };
                let Some(ref_ts) = pod.reference_unix_secs else {
                    active_skipped += 1;
                    continue;
                };
                let age_secs = input.now_unix_secs.saturating_sub(ref_ts);
                if age_secs < base_min_age {
                    young_skipped += 1;
                    continue;
                }
                if pod.has_workspace_lease && age_secs < self.config.workspace_writer_min_age_secs {
                    writer_lease_protected += 1;
                    continue;
                }
                eligible.push((pod, age_secs));
            }
        }

        // Reap oldest terminal pods first so capped sweeps always make forward progress.
        eligible.sort_by(|(pa, age_a), (pb, age_b)| {
            age_b
                .cmp(age_a)
                .then_with(|| pa.namespace.cmp(&pb.namespace))
                .then_with(|| pa.name.cmp(&pb.name))
        });

        let cap_deferred = eligible
            .len()
            .saturating_sub(self.config.max_deletes_per_run);
        eligible.truncate(self.config.max_deletes_per_run);

        let mut already_absent = 0usize;
        let mut candidates = Vec::with_capacity(eligible.len());
        for (pod, age_secs) in eligible {
            validate_pod_name(&pod.name)?;
            let deleted = if self.config.dry_run {
                false
            } else {
                let resp = self.client.execute(PodGcKubeRequest::DeletePod {
                    namespace: pod.namespace.clone(),
                    name: pod.name.clone(),
                    uid: pod.uid.clone(),
                })?;
                match resp {
                    PodGcKubeResponse::PodDeleted {
                        already_absent: absent,
                    } => {
                        if absent {
                            already_absent += 1;
                        }
                        !absent
                    }
                    _ => {
                        return Err(K8sError::Parse("unexpected response for DeletePod".into()));
                    }
                }
            };
            candidates.push(PodGcCandidate {
                namespace: pod.namespace,
                name: pod.name,
                uid: pod.uid,
                phase: pod.phase,
                age_secs,
                deleted,
            });
        }

        Ok(PodGcReport {
            dry_run: self.config.dry_run,
            now_unix_secs: input.now_unix_secs,
            scanned_pods,
            active_skipped,
            young_skipped,
            writer_lease_protected,
            cap_deferred,
            already_absent,
            candidates,
        })
    }
}

/// Deterministic in-memory `IoClient` double for offline `PodGcTask` tests.
#[derive(Clone, Debug, Default)]
pub struct MemoryPodGcKubeClient {
    pods_by_ns: Arc<Mutex<BTreeMap<String, Vec<ObservedPod>>>>,
    delete_outcomes: Arc<Mutex<VecDeque<Result<bool, K8sError>>>>,
    recorded: Arc<Mutex<Vec<PodGcKubeRequest>>>,
}

impl MemoryPodGcKubeClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed_namespace(&self, namespace: impl Into<String>, pods: Vec<ObservedPod>) {
        self.pods_by_ns
            .lock()
            .expect("lock pods_by_ns")
            .insert(namespace.into(), pods);
    }

    pub fn push_delete_outcome(&self, result: Result<bool, K8sError>) {
        self.delete_outcomes
            .lock()
            .expect("lock delete_outcomes")
            .push_back(result);
    }

    pub fn recorded_requests(&self) -> Vec<PodGcKubeRequest> {
        self.recorded.lock().expect("lock recorded").clone()
    }
}

impl IoClient for MemoryPodGcKubeClient {
    type Request = PodGcKubeRequest;
    type Response = PodGcKubeResponse;
    type Error = K8sError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.recorded
            .lock()
            .expect("lock recorded")
            .push(request.clone());
        match request {
            PodGcKubeRequest::ListNamespacePods { namespace } => {
                let pods = self
                    .pods_by_ns
                    .lock()
                    .expect("lock pods_by_ns")
                    .get(&namespace)
                    .cloned()
                    .unwrap_or_default();
                Ok(PodGcKubeResponse::NamespacePods(pods))
            }
            PodGcKubeRequest::DeletePod { .. } => {
                let next = self
                    .delete_outcomes
                    .lock()
                    .expect("lock delete_outcomes")
                    .pop_front()
                    .unwrap_or(Ok(false));
                next.map(|already_absent| PodGcKubeResponse::PodDeleted { already_absent })
            }
        }
    }
}

/// Parse a Kubernetes `v1/PodList` JSON string for a single namespace.
pub fn parse_namespace_pods_json(
    raw: &str,
    expected_namespace: &str,
) -> Result<Vec<ObservedPod>, K8sError> {
    let body: Value =
        serde_json::from_str(raw).map_err(|e| K8sError::Parse(format!("parse PodList: {e}")))?;
    parse_namespace_pods_value(&body, expected_namespace)
}

pub(crate) fn extract_list_continue_token(body: &Value) -> Option<String> {
    body["metadata"]["continue"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn parse_namespace_pods_value(
    body: &Value,
    expected_namespace: &str,
) -> Result<Vec<ObservedPod>, K8sError> {
    let items = body["items"]
        .as_array()
        .ok_or_else(|| K8sError::Parse("PodList JSON missing `items` array".into()))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let namespace = item["metadata"]["namespace"].as_str().unwrap_or("");
        let name = item["metadata"]["name"].as_str().unwrap_or("");
        if namespace != expected_namespace || name.is_empty() {
            continue;
        }
        let uid = item["metadata"]["uid"].as_str().unwrap_or("").to_string();
        let is_terminating = item["metadata"]["deletionTimestamp"].as_str().is_some();
        let has_workspace_lease = item["metadata"]["labels"][LABEL_WORKSPACE_LEASE]
            .as_str()
            .is_some_and(|v| !v.is_empty());
        let phase = PodGcPhase::from_k8s_str(item["status"]["phase"].as_str().unwrap_or(""));
        let reference_unix_secs = extract_pod_reference_unix_secs(item);
        out.push(ObservedPod {
            namespace: namespace.to_string(),
            name: name.to_string(),
            uid,
            phase,
            reference_unix_secs,
            is_terminating,
            has_workspace_lease,
        });
    }
    Ok(out)
}

fn extract_pod_reference_unix_secs(item: &Value) -> Option<u64> {
    let mut latest_finished: Option<u64> = None;
    for field in ["containerStatuses", "initContainerStatuses"] {
        if let Some(statuses) = item["status"][field].as_array() {
            for st in statuses {
                if let Some(ts) = st["state"]["terminated"]["finishedAt"].as_str() {
                    if let Ok(sec) = parse_rfc3339_unix_secs(ts) {
                        latest_finished = Some(latest_finished.map_or(sec, |cur| cur.max(sec)));
                    }
                }
            }
        }
    }
    if latest_finished.is_some() {
        return latest_finished;
    }
    if let Some(start_ts) = item["status"]["startTime"].as_str() {
        if let Ok(sec) = parse_rfc3339_unix_secs(start_ts) {
            return Some(sec);
        }
    }
    item["metadata"]["creationTimestamp"]
        .as_str()
        .and_then(|ts| parse_rfc3339_unix_secs(ts).ok())
}

/// Parse an RFC3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)`) into Unix epoch seconds.
pub fn parse_rfc3339_unix_secs(raw: &str) -> Result<u64, K8sError> {
    let err = || K8sError::Parse(format!("invalid RFC3339 timestamp `{raw}`"));
    if raw.len() < 20 || !raw.is_ascii() {
        return Err(err());
    }
    let b = raw.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b't') {
        return Err(err());
    }
    if b[13] != b':' || b[16] != b':' {
        return Err(err());
    }
    let year: i64 = raw[0..4].parse().map_err(|_| err())?;
    let month: u32 = raw[5..7].parse().map_err(|_| err())?;
    let day: u32 = raw[8..10].parse().map_err(|_| err())?;
    let hour: u32 = raw[11..13].parse().map_err(|_| err())?;
    let min: u32 = raw[14..16].parse().map_err(|_| err())?;
    let sec: u32 = raw[17..19].parse().map_err(|_| err())?;

    if year < 1970 || !(1..=12).contains(&month) || hour > 23 || min > 59 || sec > 60 {
        return Err(err());
    }
    let max_day = days_in_month(year, month);
    if !(1..=max_day).contains(&day) {
        return Err(err());
    }

    let mut tail = &raw[19..];
    if let Some(after_dot) = tail.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return Err(err());
        }
        tail = &after_dot[digits..];
    }

    let offset_secs: i64 = if tail == "Z" || tail == "z" {
        0
    } else if tail.len() == 6
        && matches!(tail.as_bytes()[0], b'+' | b'-')
        && tail.as_bytes()[3] == b':'
    {
        let sign = if tail.as_bytes()[0] == b'+' {
            1i64
        } else {
            -1i64
        };
        let oh: i64 = tail[1..3].parse().map_err(|_| err())?;
        let om: i64 = tail[4..6].parse().map_err(|_| err())?;
        if oh > 23 || om > 59 {
            return Err(err());
        }
        sign * (oh * 3600 + om * 60)
    } else {
        return Err(err());
    };

    let days = days_from_civil(year, month, day);
    let clamped_sec = sec.min(59) as i64;
    let utc_secs =
        days * 86_400 + (hour as i64) * 3600 + (min as i64) * 60 + clamped_sec - offset_secs;
    if utc_secs < 0 {
        return Err(err());
    }
    Ok(utc_secs as u64)
}

const fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

const fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's civil-to-days algorithm anchored at 1970-01-01 (`0`).
const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + (day as i64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
