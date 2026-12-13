//! Runner-side consumer and K3s release publisher Job launcher.

use forge_clients::jetstream::{
    AcknowledgeClient, Credentials, JetStreamSession, PullClient, PullRequest,
};
use forge_clients::process::{EnvPolicy, ProcessOps, StdioPolicy, TimeoutPolicy};
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::GuardianError;
use forge_work::event_delivery::{
    DeliveryEvent, DeliveryKind, ReleaseBuildRequested, GUARDIAN_STREAM,
    RELEASE_BUILD_REQUESTED_SUBJECT,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const INSTALL_TIMEOUT: Duration = Duration::from_secs(60);
const RELEASE_PUBLISHER_CONSUMER: &str = "forge-release-publisher";

pub struct CliReleasePublisherJobLauncher {
    proc: Arc<dyn ProcessOps>,
    chart_dir: PathBuf,
    values_file: PathBuf,
    kubeconfig: Option<PathBuf>,
}

impl CliReleasePublisherJobLauncher {
    pub fn new(
        proc: Arc<dyn ProcessOps>,
        chart_dir: PathBuf,
        values_file: PathBuf,
        kubeconfig: Option<PathBuf>,
    ) -> Self {
        Self {
            proc,
            chart_dir,
            values_file,
            kubeconfig,
        }
    }

    fn helm(&self) -> forge_clients::process::ProcessCall<'_> {
        self.proc
            .call("/usr/local/bin/helm")
            .args(["--namespace", "cicd"])
            .env(EnvPolicy::Cleared {
                retain: vec!["PATH".into(), "HOME".into()],
                set: self
                    .kubeconfig
                    .iter()
                    .map(|path| ("KUBECONFIG".into(), path.display().to_string()))
                    .collect(),
            })
            .stdio(StdioPolicy::Capture {
                max_stdout: Some(256 * 1024),
                max_stderr: Some(256 * 1024),
                discard_stderr: false,
            })
            .timeout(TimeoutPolicy::Bounded(INSTALL_TIMEOUT))
    }
}

pub struct ReleasePublisherJobOrder {
    request: ReleaseBuildRequested,
    promotion_seq: u64,
}

impl IoClient for CliReleasePublisherJobLauncher {
    type Request = ReleasePublisherJobOrder;
    type Response = ();
    type Error = GuardianError;

    fn execute(&self, order: ReleasePublisherJobOrder) -> Result<(), GuardianError> {
        let commit = &order.request.candidate_oid;
        let release = format!("publisher-{commit}");
        let snapshot = format!("/mnt/data/homelab-build/{release}");
        let args = [
            "role=release-publisher".to_owned(),
            "image=localhost/forge-base:latest".to_owned(),
            format!("sourceCommit={commit}"),
            format!("sourcePath={snapshot}/source"),
            format!("outputPath={snapshot}/output"),
            format!("publisher.promotionSeq={}", order.promotion_seq),
        ];

        // Install the commit-bound Helm release only once. A broker replay after
        // Job TTL can still be confirmed from the durable Helm release record.
        let mut install = self
            .helm()
            .arg("install")
            .arg(&release)
            .arg(self.chart_dir.display().to_string())
            .arg("--values")
            .arg(self.values_file.display().to_string());
        for arg in &args {
            install = install.arg("--set-string").arg(arg);
        }
        if install
            .execute()
            .is_ok_and(|output| output.status.success())
        {
            return Ok(());
        }
        let status = self
            .helm()
            .args(["status", &release, "-o", "json"])
            .execute()
            .map_err(|_| GuardianError::Port)?;
        if !status.status.success() {
            return Err(GuardianError::Port);
        }
        let record: serde_json::Value =
            serde_json::from_slice(&status.stdout).map_err(|_| GuardianError::Port)?;
        let sequence = order.promotion_seq.to_string();
        if record["info"]["status"] == "deployed"
            && record["config"]["sourceCommit"] == *commit
            && record["config"]["role"] == "release-publisher"
            && record["config"]["publisher"]["promotionSeq"] == sequence
        {
            return Ok(());
        }
        Err(GuardianError::Port)
    }
}

fn consume(
    subject: &str,
    payload: &[u8],
    promotion_sequence: impl FnOnce(&ReleaseBuildRequested) -> Result<u64, GuardianError>,
    launcher: &dyn IoClient<
        Request = ReleasePublisherJobOrder,
        Response = (),
        Error = GuardianError,
    >,
) -> Result<(), GuardianError> {
    let event = DeliveryEvent::from_payload(payload).map_err(|_| GuardianError::InvalidEvent)?;
    if subject != RELEASE_BUILD_REQUESTED_SUBJECT || event.subject() != subject {
        return Err(GuardianError::InvalidEvent);
    }
    let DeliveryKind::ReleaseBuildRequested(request) = event.kind else {
        return Err(GuardianError::InvalidEvent);
    };
    let promotion_seq = promotion_sequence(&request)?;
    if !(1..=i64::MAX as u64).contains(&promotion_seq) {
        return Err(GuardianError::InvalidEvent);
    }
    launcher.execute(ReleasePublisherJobOrder {
        request,
        promotion_seq,
    })
}

pub struct ReleaseBuildSubscription {
    pub endpoint: String,
    pub credentials: Credentials,
    pub sequence_dir: PathBuf,
}

impl ReleaseBuildSubscription {
    pub fn run(self, launcher: CliReleasePublisherJobLauncher, stop: Arc<AtomicBool>) {
        let mut session = None;
        while !stop.load(Ordering::SeqCst) {
            if session.is_none() {
                match JetStreamSession::connect(
                    &self.endpoint,
                    Credentials {
                        username: self.credentials.username.clone(),
                        password: self.credentials.password.clone(),
                    },
                    "_INBOX.FORGE.RELEASE_PUBLISHER",
                ) {
                    Ok(connected) => session = Some(connected),
                    Err(error) => {
                        eprintln!("forge-runner: release build subscription: {error}");
                        thread::park_timeout(Duration::from_secs(2));
                        continue;
                    }
                }
            }
            let connected = session.as_ref().expect("connected release build session");
            let delivery = match PullClient(connected).execute(PullRequest {
                stream: GUARDIAN_STREAM,
                consumer: RELEASE_PUBLISHER_CONSUMER.into(),
                wait: Duration::from_millis(500),
            }) {
                Ok(Some(delivery)) => delivery,
                Ok(None) => continue,
                Err(error) => {
                    eprintln!("forge-runner: release build pull: {error}");
                    session = None;
                    thread::park_timeout(Duration::from_secs(2));
                    continue;
                }
            };
            let ack = AcknowledgeClient {
                session: connected,
                delivery: &delivery,
            };
            let result = consume(
                delivery.subject(),
                delivery.payload(),
                |request| {
                    // The reviewed sequence is provisioned alongside the commit-bound snapshot.
                    let file = self.sequence_dir.join(&request.candidate_oid);
                    let text = std::fs::read_to_string(file).map_err(|_| GuardianError::Port)?;
                    text.trim().parse().map_err(|_| GuardianError::Port)
                },
                &launcher,
            );
            match result {
                Ok(()) => {
                    let _ = ack.execute(());
                }
                Err(error) => {
                    eprintln!("forge-runner: release build request: {error:?}");
                    let _ = ack.retry_after(Duration::from_secs(5));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_clients::process::{boot::memory::MemoryProcessClient, ProcessService};
    use forge_work::event_delivery::DELIVERY_SCHEMA_VERSION;

    #[test]
    fn release_build_delivery_launches_one_publisher_job() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, Vec::new(), Vec::new());
        let launcher = CliReleasePublisherJobLauncher::new(
            Arc::new(ProcessService::from_io(mem.clone())),
            "/charts/forge-runtime-build".into(),
            "/policy/publisher.yaml".into(),
            None,
        );
        let oid = "a".repeat(40);
        let event = DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: "d9587c43-f402-4c49-9c27-cca23a060e70".parse().unwrap(),
            kind: DeliveryKind::ReleaseBuildRequested(ReleaseBuildRequested {
                candidate_oid: oid.clone(),
                candidate_tree_sha: "b".repeat(40),
                receipt_turn_id: "7015c83b-0573-4df1-835a-024a6071e3d1".parse().unwrap(),
            }),
        };
        let bytes = event.to_payload().unwrap();
        assert_eq!(
            consume("forge.releases.ready", &bytes, |_| Ok(148), &launcher),
            Err(GuardianError::InvalidEvent),
        );
        consume(
            &event.subject(),
            &bytes,
            |request| {
                assert_eq!(request.candidate_oid, oid);
                Ok(148)
            },
            &launcher,
        )
        .unwrap();

        let calls = mem.recorded_requests();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].argv[0], "/usr/local/bin/helm");
        for arg in [
            "install".into(),
            format!("publisher-{oid}"),
            "role=release-publisher".into(),
            format!("sourceCommit={oid}"),
            "publisher.promotionSeq=148".into(),
        ] {
            assert!(calls[0].argv.contains(&arg), "missing {arg}");
        }
    }
}
