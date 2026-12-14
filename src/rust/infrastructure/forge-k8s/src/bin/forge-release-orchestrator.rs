//! `FORGE_ORCHESTRATOR` consumer. It is the only process that patches
//! `apps/v1` Deployments, and it does that through the Kubernetes API with the
//! mounted service-account token rather than a shell.

#[cfg(unix)]
mod orchestrator_bin {
    use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
    use forge_clients::jetstream::{Credentials, JetStreamSession};
    use forge_core::io_client::IoClient;
    use forge_k8s::error::K8sError;
    use forge_k8s::runtime_release::orchestrator::{
        consume_orchestrator_batch, ensure_orchestrator_consumer_policy, parse_max_deliver,
        parse_readiness_bound, ConsumerBatchConfig, DeliveryDisposition, DeployRequest,
        DeployResponse, FsOwnedPointer, JetStreamDefectSink, ReleaseOrchestrator, RestartRecovery,
        ORCHESTRATOR_MAX_DELIVER_ENV, ORCHESTRATOR_READY_TIMEOUT_ENV, RESTART_ORDER,
    };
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
        let session = JetStreamSession::connect_with_core(
            &nats_url,
            Credentials { username, password },
            "_INBOX.orchestrator",
        )
        .map_err(|err| err.to_string())?;
        let configured_max_deliver =
            parse_max_deliver(std::env::var(ORCHESTRATOR_MAX_DELIVER_ENV).ok().as_deref());
        let policy = ensure_orchestrator_consumer_policy(&session, configured_max_deliver);
        if let Some(warning) = &policy.warning {
            eprintln!("forge-release-orchestrator: {warning}");
        }
        let batch_config = ConsumerBatchConfig {
            max_deliver: policy.effective_max_deliver,
            ..ConsumerBatchConfig::default()
        };
        let readiness_bound = parse_readiness_bound(
            std::env::var(ORCHESTRATOR_READY_TIMEOUT_ENV)
                .ok()
                .as_deref(),
        );
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
            kube_client()?,
            FsOwnedPointer::new(fs, owned_roots()?),
            JetStreamDefectSink::new(&session),
            readiness_bound,
        );
        const RECOVERY_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
        let recovery = RestartRecovery::new(&session, RECOVERY_REPLY_TIMEOUT);
        orchestrator
            .recover_on_boot(&recovery, std::thread::sleep)
            .map_err(|error| format!("boot recovery retries exhausted: {error}"))?;
        if !once {
            // Bind only after the recovery gate has passed. The readiness
            // probe uses TCP and makes no application request.
            let listener = std::net::TcpListener::bind(("0.0.0.0", 10082))
                .map_err(|error| format!("cannot bind recovery readiness probe: {error}"))?;
            std::thread::Builder::new()
                .name("restart-readiness".into())
                .spawn(move || {
                    for connection in listener.incoming() {
                        if connection.is_err() {
                            break;
                        }
                    }
                })
                .map_err(|error| format!("cannot start readiness probe: {error}"))?;
        }
        loop {
            let now_unix_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0);
            let report = consume_orchestrator_batch(
                &session,
                &mut orchestrator,
                &recovery,
                &batch_config,
                now_unix_secs,
            )
            .map_err(|err| err.to_string())?;
            for disposition in &report.dispositions {
                match disposition {
                    DeliveryDisposition::DeadLettered(record) => {
                        eprintln!(
                            "forge-release-orchestrator: dead-lettered subject={} seq={} delivery={}/{} sha256={} class={:?} reason={}",
                            record.subject,
                            record.stream_sequence,
                            record.delivery_count,
                            record.max_deliver,
                            record.payload_sha256,
                            record.failure_class,
                            record.failure_reason,
                        );
                    }
                    DeliveryDisposition::Retried {
                        subject,
                        stream_sequence,
                        delivery_count,
                        failure_reason,
                    } => {
                        eprintln!(
                            "forge-release-orchestrator: retrying subject={} seq={} delivery={}/{} reason={}",
                            subject,
                            stream_sequence,
                            delivery_count,
                            batch_config.max_deliver,
                            failure_reason,
                        );
                    }
                    DeliveryDisposition::Acked { .. }
                    | DeliveryDisposition::PendingCoupled { .. } => {}
                }
            }
            if report.pulled == 0 {
                if once {
                    return Ok(());
                }
                continue;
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
