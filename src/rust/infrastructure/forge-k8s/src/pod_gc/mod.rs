//! Pure-Rust Kubernetes terminal-pod reaper (`forge-pod-gc`) over a narrow typed `IoClient`.

pub mod api;
pub mod reaper;
#[cfg(test)]
mod tests;

pub use api::TlsPodGcKubeClient;
pub use reaper::{
    parse_namespace_pods_json, parse_rfc3339_unix_secs, validate_pod_name, MemoryPodGcKubeClient,
    ObservedPod, PodGcCandidate, PodGcConfig, PodGcInput, PodGcKubeRequest, PodGcKubeResponse,
    PodGcPhase, PodGcReport, PodGcTask, DEFAULT_API_SERVER_URL, DEFAULT_BEARER_TOKEN_PATH,
    DEFAULT_CA_CERT_PATH, DEFAULT_FAILED_MIN_AGE_SECS, DEFAULT_LIST_PAGE_LIMIT,
    DEFAULT_MAX_DELETES_PER_RUN, DEFAULT_REQUEST_TIMEOUT_SECS, DEFAULT_SUCCEEDED_MIN_AGE_SECS,
    DEFAULT_WORKSPACE_WRITER_MIN_AGE_SECS, LABEL_WORKSPACE_LEASE,
};
