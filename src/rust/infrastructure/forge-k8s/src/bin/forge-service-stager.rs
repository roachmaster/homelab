//! Sidecar binary (`forge-service-stager`) consuming durable `FORGE_RELEASES`
//! events, staging verified role slices onto `/owned`, rotating `/owned/previous`
//! and `/owned/latest`, and emitting `release.service.restart_request@1`.

#[cfg(unix)]
mod stager_bin {
    use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
    use forge_clients::jetstream::{Credentials, JetStreamSession};
    use forge_core::io_client::IoClient;
    use forge_k8s::error::K8sError;
    use forge_k8s::runtime_release::distribution::stager::{
        consume_one_release_delivery, ArtifactFetchChunk, ArtifactFetchRequest,
        GlobalPvcArtifactSource, OwnedPvcStager, PrimeOutcome, RemoteArtifactFetchSource,
        RestartRequestReceipt, ServiceRestartRequest, ServiceStagerConfig, StageOutcome,
        ARTIFACT_FETCH_DESTINATION, MAX_FETCH_CHUNK_BYTES, ORCHESTRATOR_OWNED_GID,
        RESTART_REQUEST_DESTINATION,
    };
    use std::path::PathBuf;
    use std::time::Duration;

    struct HttpRestartEmitter {
        client: ureq::Agent,
        endpoint: String,
        token: String,
    }

    impl IoClient for HttpRestartEmitter {
        type Request = ServiceRestartRequest;
        type Response = RestartRequestReceipt;
        type Error = K8sError;

        fn execute(
            &self,
            request: ServiceRestartRequest,
        ) -> Result<RestartRequestReceipt, K8sError> {
            let req_id = request.request_id();
            let bytes = serde_json::to_vec(&request).map_err(|e| K8sError::Parse(e.to_string()))?;
            let mut response = self
                .client
                .post(&self.endpoint)
                .header("Authorization", format!("Bearer {}", self.token))
                .header("Content-Type", "application/json")
                .header("Forge-Destination", RESTART_REQUEST_DESTINATION)
                .header("Forge-Envelope-Version", "1")
                .header("Forge-Contract-Version", "1")
                .header("Forge-Request-Id", &req_id)
                .send(bytes)
                .map_err(|e| {
                    K8sError::HttpProbe(format!("restart request dispatch failed: {e}"))
                })?;
            if response.status().as_u16() != 202 {
                return Err(K8sError::HttpProbe(
                    "restart request did not receive durable 202 acceptance".into(),
                ));
            }
            let body = response
                .body_mut()
                .with_config()
                .limit(4096)
                .read_to_vec()
                .map_err(|e| K8sError::HttpProbe(format!("invalid restart receipt: {e}")))?;
            serde_json::from_slice(&body).map_err(|e| K8sError::Parse(e.to_string()))
        }
    }

    struct HttpArtifactFetcher {
        client: ureq::Agent,
        endpoint: String,
        token: String,
    }

    impl IoClient for HttpArtifactFetcher {
        type Request = ArtifactFetchRequest;
        type Response = ArtifactFetchChunk;
        type Error = K8sError;

        fn execute(&self, request: ArtifactFetchRequest) -> Result<ArtifactFetchChunk, K8sError> {
            let req_id = format!(
                "fetch-{}-{}-{}",
                request.role, request.version, request.offset
            );
            let bytes = serde_json::to_vec(&request).map_err(|e| K8sError::Parse(e.to_string()))?;
            let mut response = self
                .client
                .post(&self.endpoint)
                .header("Authorization", format!("Bearer {}", self.token))
                .header("Content-Type", "application/json")
                .header("Forge-Destination", ARTIFACT_FETCH_DESTINATION)
                .header("Forge-Envelope-Version", "1")
                .header("Forge-Contract-Version", "1")
                .header("Forge-Request-Id", &req_id)
                .send(bytes)
                .map_err(|e| K8sError::HttpProbe(format!("artifact fetch dispatch failed: {e}")))?;
            if response.status().as_u16() != 200 {
                return Err(K8sError::HttpProbe(format!(
                    "artifact fetch rejected with status {}",
                    response.status().as_u16()
                )));
            }
            let body = response
                .body_mut()
                .with_config()
                .limit(2 * 1024 * 1024)
                .read_to_vec()
                .map_err(|e| K8sError::HttpProbe(format!("invalid artifact fetch body: {e}")))?;
            serde_json::from_slice(&body).map_err(|e| K8sError::Parse(e.to_string()))
        }
    }

    fn dispatch_endpoint(origin_raw: &str, name: &str) -> Result<String, String> {
        let origin = origin_raw.trim().trim_end_matches('/');
        let rest = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .ok_or_else(|| format!("{name} must be a clean http:// or https:// origin"))?;
        if rest.is_empty()
            || origin.contains('?')
            || origin.contains('#')
            || origin.chars().any(char::is_whitespace)
        {
            return Err(format!("{name} must be a clean http:// or https:// origin"));
        }
        Ok(format!("{origin}/forge/v1/dispatch"))
    }

    fn normalize_token(raw: &str, name: &str) -> Result<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(format!("{name} is required"));
        }
        Ok(trimmed.to_owned())
    }

    fn env_required(name: &str) -> Result<String, String> {
        let raw = std::env::var(name).map_err(|_| format!("{name} is required"))?;
        normalize_token(&raw, name)
    }

    fn read_secret_file(dir: &str, name: &str) -> Result<String, String> {
        let raw = std::fs::read_to_string(PathBuf::from(dir).join(name))
            .map_err(|e| format!("unable to read {dir}/{name}: {e}"))?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(format!("{dir}/{name} is empty"));
        }
        Ok(trimmed.to_owned())
    }

    fn parse_id_str(raw: &str, name: &str) -> Result<Option<u32>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        trimmed
            .parse::<u32>()
            .map(Some)
            .map_err(|_| format!("{name} must be an unsigned integer"))
    }

    fn parse_optional_id(name: &str) -> Result<Option<u32>, String> {
        match std::env::var(name) {
            Ok(raw) => parse_id_str(&raw, name),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(err) => Err(format!("invalid {name}: {err}")),
        }
    }

    fn run_prime_first_boot() -> Result<(), String> {
        let role = env_required("FORGE_ROLE")?;
        let namespace = env_required("FORGE_NAMESPACE")?;
        let deployment = env_required("FORGE_DEPLOYMENT")?;
        let owned_root = PathBuf::from(
            std::env::var("FORGE_STAGER_OWNED_ROOT").unwrap_or_else(|_| "/owned".into()),
        );
        let global_root = PathBuf::from(
            std::env::var("FORGE_STAGER_GLOBAL_ROOT").unwrap_or_else(|_| "/global-release".into()),
        );
        let target_uid = parse_optional_id("FORGE_STAGER_OWNED_UID")?;
        let target_gid =
            parse_optional_id("FORGE_STAGER_OWNED_GID")?.unwrap_or(ORCHESTRATOR_OWNED_GID);
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let source = GlobalPvcArtifactSource::new(fs.clone(), global_root);
        let stager = OwnedPvcStager::new(
            fs,
            ServiceStagerConfig {
                role,
                namespace,
                deployment,
                owned_root,
            },
        )
        .with_owned_dir_gid(target_gid);
        match stager
            .prime_first_boot(&source, target_uid)
            .map_err(|e| format!("failed to prime owned release tree: {e}"))?
        {
            PrimeOutcome::Primed { version } => {
                println!("Primed owned release {version}");
            }
            PrimeOutcome::AlreadyPrimed { version } => {
                println!("Owned release {version} already primed");
            }
        }
        Ok(())
    }

    pub fn run() -> Result<(), String> {
        let once = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
            [] => false,
            [flag] if flag == "--once" => true,
            [flag] if flag == "--prime-first-boot" => return run_prime_first_boot(),
            _ => return Err("usage: forge-service-stager [--once | --prime-first-boot]".into()),
        };

        let role = env_required("FORGE_ROLE")?;
        let namespace = env_required("FORGE_NAMESPACE")?;
        let deployment = env_required("FORGE_DEPLOYMENT")?;
        let owned_root = PathBuf::from(
            std::env::var("FORGE_STAGER_OWNED_ROOT").unwrap_or_else(|_| "/owned".into()),
        );
        let nats_url = env_required("FORGE_STAGER_NATS_URL")?;
        let nats_dir = std::env::var("FORGE_STAGER_NATS_CREDS_DIR")
            .unwrap_or_else(|_| "/run/forge-stager-nats".into());
        let nats_user = read_secret_file(&nats_dir, "username")?;
        let nats_pass = read_secret_file(&nats_dir, "password")?;

        let dispatch_origin = env_required("FORGE_STAGER_DISPATCH_ORIGIN")?;
        let endpoint = dispatch_endpoint(&dispatch_origin, "FORGE_STAGER_DISPATCH_ORIGIN")?;
        let dispatch_token = env_required("FORGE_STAGER_DISPATCH_TOKEN")?;
        let source_mode =
            std::env::var("FORGE_STAGER_SOURCE_MODE").unwrap_or_else(|_| "local-pvc".into());

        let http_agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .max_redirects(0)
            .build()
            .into();
        let emitter = HttpRestartEmitter {
            client: http_agent.clone(),
            endpoint: endpoint.clone(),
            token: dispatch_token,
        };
        let session = JetStreamSession::connect(
            &nats_url,
            Credentials {
                username: nats_user,
                password: nats_pass,
            },
            &format!("_INBOX.stager.{role}"),
        )
        .map_err(|e| e.to_string())?;
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let stager = OwnedPvcStager::new(
            fs.clone(),
            ServiceStagerConfig {
                role: role.clone(),
                namespace,
                deployment,
                owned_root,
            },
        );
        stager
            .recover_pending_rotation()
            .map_err(|e| format!("failed to recover pending owned rotation: {e}"))?;

        match source_mode.as_str() {
            "local-pvc" => {
                let global_root = PathBuf::from(
                    std::env::var("FORGE_STAGER_GLOBAL_ROOT")
                        .unwrap_or_else(|_| "/global-release".into()),
                );
                let source = GlobalPvcArtifactSource::new(fs, global_root);
                drive_loop(&session, &stager, &source, &emitter, once)
            }
            "remote-fetch" => {
                let fetch_token = env_required("FORGE_STAGER_FETCH_TOKEN")?;
                let fetcher = HttpArtifactFetcher {
                    client: http_agent,
                    endpoint,
                    token: fetch_token,
                };
                let source = RemoteArtifactFetchSource::new(fetcher, role, MAX_FETCH_CHUNK_BYTES);
                drive_loop(&session, &stager, &source, &emitter, once)
            }
            other => Err(format!("unsupported FORGE_STAGER_SOURCE_MODE `{other}`")),
        }
    }

    fn drive_loop<S, E>(
        session: &JetStreamSession,
        stager: &OwnedPvcStager<FsService>,
        source: &S,
        emitter: &E,
        once: bool,
    ) -> Result<(), String>
    where
        S: forge_k8s::runtime_release::distribution::stager::ReleaseArtifactSource,
        E: IoClient<
            Request = ServiceRestartRequest,
            Response = RestartRequestReceipt,
            Error = K8sError,
        >,
    {
        loop {
            match consume_one_release_delivery(
                session,
                stager,
                source,
                emitter,
                Duration::from_secs(5),
            ) {
                Ok(Some(StageOutcome::StagedAndRestartRequested { target_version, .. })) => {
                    println!("Staged {target_version} and emitted restart request");
                }
                Ok(Some(StageOutcome::AlreadyActive { version, .. })) => {
                    println!("Release {version} already active");
                }
                Ok(Some(StageOutcome::Superseded {
                    skipped_version, ..
                })) => {
                    println!("Skipped superseded release {skipped_version}");
                }
                Ok(Some(StageOutcome::NotTargeted { version })) => {
                    println!("Release {version} does not target this role");
                }
                Ok(None) => {}
                Err(err) => {
                    eprintln!("forge-service-stager error: {err}");
                    if once {
                        return Err(err.to_string());
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
            if once {
                return Ok(());
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{dispatch_endpoint, normalize_token, parse_id_str, read_secret_file};
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};

        #[test]
        fn dispatch_endpoint_accepts_http_and_https_origins() {
            assert_eq!(
                dispatch_endpoint("http://192.168.4.162:18083", "FORGE_STAGER_DISPATCH_ORIGIN")
                    .unwrap(),
                "http://192.168.4.162:18083/forge/v1/dispatch"
            );
            assert_eq!(
                dispatch_endpoint(
                    " http://192.168.4.162:18083/\n",
                    "FORGE_STAGER_DISPATCH_ORIGIN"
                )
                .unwrap(),
                "http://192.168.4.162:18083/forge/v1/dispatch"
            );
            assert_eq!(
                dispatch_endpoint("https://runner.example", "FORGE_STAGER_DISPATCH_ORIGIN")
                    .unwrap(),
                "https://runner.example/forge/v1/dispatch"
            );
        }

        #[test]
        fn dispatch_endpoint_rejects_empty_and_malformed_origins() {
            for bad in [
                "",
                "   ",
                "http://",
                "https://",
                "ftp://192.168.4.162:18083",
                "192.168.4.162:18083",
                "http://192.168.4.162:18083?a=1",
                "https://runner.example#frag",
                "http://192.168.4.162:18083 /extra",
            ] {
                assert!(
                    dispatch_endpoint(bad, "FORGE_STAGER_DISPATCH_ORIGIN").is_err(),
                    "expected `{bad}` to be rejected"
                );
            }
        }

        #[test]
        fn normalize_token_trims_trailing_newlines_and_rejects_empty() {
            assert_eq!(
                normalize_token("stager-secret\n", "FORGE_STAGER_DISPATCH_TOKEN").unwrap(),
                "stager-secret"
            );
            assert_eq!(
                normalize_token("  stager-secret\r\n", "FORGE_STAGER_DISPATCH_TOKEN").unwrap(),
                "stager-secret"
            );
            for bad in ["", "\n", "\r\n", " \t\n"] {
                assert!(
                    normalize_token(bad, "FORGE_STAGER_DISPATCH_TOKEN").is_err(),
                    "expected `{bad:?}` to be rejected"
                );
            }
        }

        #[test]
        fn read_secret_file_trims_trailing_newlines_and_rejects_empty() {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "forge-stager-secret-test-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("token"), "secret-value\n").unwrap();
            fs::write(dir.join("token_crlf"), "  secret-crlf\r\n").unwrap();
            fs::write(dir.join("empty"), " \n\t ").unwrap();

            let dir_str = dir.to_str().unwrap();
            assert_eq!(read_secret_file(dir_str, "token").unwrap(), "secret-value");
            assert_eq!(
                read_secret_file(dir_str, "token_crlf").unwrap(),
                "secret-crlf"
            );
            assert!(read_secret_file(dir_str, "empty").is_err());

            let _ = fs::remove_dir_all(&dir);
        }

        #[test]
        fn parse_id_str_parses_numeric_ids_and_rejects_invalid_values() {
            assert_eq!(parse_id_str("", "FORGE_STAGER_OWNED_UID").unwrap(), None);
            assert_eq!(
                parse_id_str("  \n", "FORGE_STAGER_OWNED_UID").unwrap(),
                None
            );
            assert_eq!(
                parse_id_str("996", "FORGE_STAGER_OWNED_UID").unwrap(),
                Some(996)
            );
            assert_eq!(
                parse_id_str(" 10082\n", "FORGE_STAGER_OWNED_GID").unwrap(),
                Some(10082)
            );
            for bad in ["-1", "root", "996x"] {
                assert!(parse_id_str(bad, "FORGE_STAGER_OWNED_UID").is_err());
            }
        }
    }
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match stager_bin::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("forge-service-stager requires Unix symlink and rename semantics");
    std::process::ExitCode::FAILURE
}
