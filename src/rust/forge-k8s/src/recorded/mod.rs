//! Recorded stateful in-memory doubles for `K3sRequest`, `HelmRequest`, and `HttpProbeRequest`.
//!
//! Backed by sanitized Mission Control fixtures (`k3s v1.37.2+k3s1`, `Helm v4.3.0`,
//! `forge-hello-service` manifests, and `/healthz` + `/readyz` + `/hello` payloads) so
//! `LiveK3sSmokeTask`, `HelmServiceHealthTask`, and `HelmContractCheckTask` execute their
//! full end-to-end lifecycle completely in memory in CI without cluster or network access.

mod cluster;
pub mod fixtures;
mod helm;
mod http;
mod k3s;
mod state;

pub use cluster::RecordedLiveSmokeCluster;
pub use helm::RecordedHelmClient;
pub use http::RecordedHttpProbeClient;
pub use k3s::RecordedK3sClient;
