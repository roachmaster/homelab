//! `FORGE_ORCHESTRATOR` consumer. It is the only process that patches
//! `apps/v1` Deployments, and it does that through the Kubernetes API with the
//! mounted service-account token rather than a shell.

#[cfg(unix)]
mod orchestrator_bin {
    use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
    use forge_clients::jetstream::{
        AcknowledgeClient, Credentials, JetStreamSession, PublishRequest, PullClient, PullRequest,
        ORCHESTRATOR_STREAM,
    };
    use forge_core::io_client::IoClient;
    use forge_k8s::error::K8sError;
    use forge_k8s::runtime_release::orchestrator::{
        parse_readiness_bound, parse_restart_payload, DefectRecord, DeployRequest, DeployResponse,
        FsOwnedPointer, ReleaseOrchestrator, ORCHESTRATOR_CONSUMER, ORCHESTRATOR_READY_TIMEOUT_ENV,
        RESTART_ORDER,
    };
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    struct KubeDeploy {
        client: ureq::Agent,
        token: String,
        base: String,
    }

    impl KubeDeploy {
        fn deployment_url(&self, namespace: &str, name: &str) -> String {
            format!(
                "{}/apis/apps/v1/namespaces/{namespace}/deployments/{name}",
                self.base
            )
        }

        fn patch_deployment(
            &self,
            namespace: &str,
            name: &str,
            body: &serde_json::Value,
        ) -> Result<(), K8sError> {
            let bytes = serde_json::to_vec(body).map_err(|err| K8sError::Parse(err.to_string()))?;
            let response = self
                .client
                .patch(self.deployment_url(namespace, name))
                .header("Authorization", &format!("Bearer {}", self.token))
                .header("Accept", "application/json")
                .header("Content-Type", "application/strategic-merge-patch+json")
                .send(bytes)
                .map_err(|err| K8sError::HttpProbe(format!("deployment restart failed: {err}")))?;
            if response.status().as_u16() == 200 {
                Ok(())
            } else {
                Err(K8sError::HttpProbe(format!(
                    "deployment restart returned {}",
                    response.status()
                )))
            }
        }

        fn get_deployment(
            &self,
            namespace: &str,
            name: &str,
        ) -> Result<serde_json::Value, K8sError> {
            let mut response = self
                .client
                .get(self.deployment_url(namespace, name))
                .header("Authorization", &format!("Bearer {}", self.token))
                .header("Accept", "application/json")
                .call()
                .map_err(|err| K8sError::HttpProbe(format!("deployment watch failed: {err}")))?;
            if response.status().as_u16() != 200 {
                return Err(K8sError::HttpProbe(format!(
                    "deployment watch returned {}",
                    response.status()
                )));
            }
            let bytes = response
                .body_mut()
                .with_config()
                .limit(1024 * 1024)
                .read_to_vec()
                .map_err(|err| K8sError::HttpProbe(err.to_string()))?;
            serde_json::from_slice(&bytes).map_err(|err| K8sError::Parse(err.to_string()))
        }
    }

    impl IoClient for KubeDeploy {
        type Request = DeployRequest;
        type Response = DeployResponse;
        type Error = K8sError;

        fn execute(&self, request: DeployRequest) -> Result<DeployResponse, K8sError> {
            match request {
                DeployRequest::Restart {
                    namespace,
                    deployment,
                } => {
                    let stamp = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|err| K8sError::Io(err.to_string()))?
                        .as_millis();
                    let body = serde_json::json!({
                        "spec": {
                            "template": {
                                "metadata": {
                                    "annotations": {
                                        "kubectl.kubernetes.io/restartedAt": stamp.to_string()
                                    }
                                }
                            }
                        }
                    });
                    self.patch_deployment(&namespace, &deployment, &body)?;
                    Ok(DeployResponse::Restarted)
                }
                DeployRequest::WatchReadiness {
                    namespace,
                    deployment,
                    bound,
                } => {
                    let deadline = Instant::now() + bound;
                    loop {
                        let document = self.get_deployment(&namespace, &deployment)?;
                        let startup_log = readiness_log(&document);
                        if deployment_ready(&document) {
                            return Ok(DeployResponse::Readiness {
                                ready: true,
                                startup_log,
                            });
                        }
                        if Instant::now() >= deadline {
                            return Ok(DeployResponse::Readiness {
                                ready: false,
                                startup_log,
                            });
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
    }

    fn deployment_ready(document: &serde_json::Value) -> bool {
        let replicas = document["spec"]["replicas"].as_u64().unwrap_or(0);
        let ready = document["status"]["readyReplicas"].as_u64().unwrap_or(0);
        let unavailable = document["status"]["unavailableReplicas"]
            .as_u64()
            .unwrap_or(0);
        let generation = document["metadata"]["generation"].as_u64().unwrap_or(0);
        let observed = document["status"]["observedGeneration"]
            .as_u64()
            .unwrap_or(0);
        replicas > 0 && ready == replicas && unavailable == 0 && observed >= generation
    }

    fn readiness_log(document: &serde_json::Value) -> String {
        document["status"]["conditions"]
            .as_array()
            .and_then(|conditions| {
                conditions.iter().find_map(|condition| {
                    (condition["type"] == "Available" || condition["type"] == "Progressing").then(
                        || {
                            format!(
                                "{}: {}",
                                condition["reason"].as_str().unwrap_or("Unknown"),
                                condition["message"].as_str().unwrap_or("")
                            )
                        },
                    )
                })
            })
            .unwrap_or_else(|| "deployment has not reported a readiness condition".into())
    }

    struct JetDefects<'a> {
        session: &'a JetStreamSession,
    }

    impl IoClient for JetDefects<'_> {
        type Request = DefectRecord;
        type Response = ();
        type Error = K8sError;

        fn execute(&self, request: DefectRecord) -> Result<(), K8sError> {
            let message_id = format!("{:x}", Sha256::digest(&request.payload));
            self.session
                .execute(PublishRequest {
                    stream: request.stream,
                    subject: request.subject,
                    message_id,
                    payload: request.payload,
                })
                .map(|_| ())
                .map_err(|err| K8sError::NotReady(err.to_string()))
        }
    }

    fn env_required(name: &str) -> Result<String, String> {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("{name} is required"))
    }

    fn owned_roots() -> Result<BTreeMap<String, PathBuf>, String> {
        RESTART_ORDER
            .iter()
            .map(|role| {
                let key = format!("FORGE_OWNED_ROOT_{}", role.replace('-', "_").to_uppercase());
                Ok(((*role).to_string(), PathBuf::from(env_required(&key)?)))
            })
            .collect()
    }

    fn kube_client() -> Result<KubeDeploy, String> {
        let token = std::fs::read_to_string("/var/run/secrets/kubernetes.io/serviceaccount/token")
            .map(|value| value.trim().to_string())
            .map_err(|err| format!("service account token: {err}"))?;
        let pem = std::fs::read("/var/run/secrets/kubernetes.io/serviceaccount/ca.crt")
            .map_err(|err| format!("service account ca: {err}"))?;
        let cert = ureq::tls::Certificate::from_pem(&pem)
            .map_err(|err| format!("service account ca is not PEM: {err}"))?;
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::Specific(Arc::new(vec![cert])))
            .build();
        let client: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .max_redirects(0)
            .http_status_as_error(false)
            .tls_config(tls)
            .build()
            .into();
        let host = env_required("KUBERNETES_SERVICE_HOST")?;
        let port = std::env::var("KUBERNETES_SERVICE_PORT").unwrap_or_else(|_| "443".into());
        Ok(KubeDeploy {
            client,
            token,
            base: format!("https://{host}:{port}"),
        })
    }

    pub fn run() -> Result<(), String> {
        let once = std::env::args().skip(1).any(|arg| arg == "--once");
        if std::env::args().skip(1).any(|arg| arg != "--once") {
            return Err("usage: forge-release-orchestrator [--once]".into());
        }
        let nats_url = env_required("FORGE_ORCHESTRATOR_NATS_URL")?;
        let creds_dir = env_required("FORGE_ORCHESTRATOR_NATS_CREDS_DIR")?;
        let username = std::fs::read_to_string(PathBuf::from(&creds_dir).join("username"))
            .map(|value| value.trim().to_string())
            .map_err(|err| format!("nats username: {err}"))?;
        let password = std::fs::read_to_string(PathBuf::from(&creds_dir).join("password"))
            .map(|value| value.trim().to_string())
            .map_err(|err| format!("nats password: {err}"))?;
        let session = JetStreamSession::connect(
            &nats_url,
            Credentials { username, password },
            "_INBOX.orchestrator",
        )
        .map_err(|err| err.to_string())?;
        let readiness_bound = parse_readiness_bound(
            std::env::var(ORCHESTRATOR_READY_TIMEOUT_ENV)
                .ok()
                .as_deref(),
        );
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
            kube_client()?,
            FsOwnedPointer::new(fs, owned_roots()?),
            JetDefects { session: &session },
            readiness_bound,
        );
        loop {
            let mut deliveries = Vec::new();
            let mut wait = Duration::from_secs(1);
            while deliveries.len() < RESTART_ORDER.len() {
                let pull = PullClient(&session);
                let delivery = pull
                    .execute(PullRequest {
                        stream: ORCHESTRATOR_STREAM,
                        consumer: ORCHESTRATOR_CONSUMER.into(),
                        wait,
                    })
                    .map_err(|err| err.to_string())?;
                let Some(delivery) = delivery else {
                    break;
                };
                if !delivery
                    .subject()
                    .starts_with("forge.orchestrator.restart.")
                {
                    return Err(format!(
                        "unexpected orchestrator subject {}",
                        delivery.subject()
                    ));
                }
                deliveries.push(delivery);
                wait = Duration::from_millis(50);
            }
            if deliveries.is_empty() {
                if once {
                    return Ok(());
                }
                continue;
            }
            let mut requests = Vec::with_capacity(deliveries.len());
            for delivery in &deliveries {
                requests.push(
                    parse_restart_payload(delivery.payload()).map_err(|err| err.to_string())?,
                );
            }
            orchestrator
                .drive(requests)
                .map_err(|err| err.to_string())?;
            for delivery in &deliveries {
                let request =
                    parse_restart_payload(delivery.payload()).map_err(|err| err.to_string())?;
                if orchestrator.is_pending(&request.service_role) {
                    continue;
                }
                AcknowledgeClient {
                    session: &session,
                    delivery,
                }
                .execute(())
                .map_err(|err| err.to_string())?;
            }
            if once {
                return Ok(());
            }
        }
    }
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match orchestrator_bin::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("forge-release-orchestrator: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("forge-release-orchestrator requires Unix owned-slice symlinks");
    std::process::ExitCode::FAILURE
}
