//! Compile and publish one admitted release from the Kubernetes build Job.

#[cfg(unix)]
mod publisher {
    use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
    use forge_clients::process::{ProcessService, SystemProcessClient};
    use forge_k8s::error::K8sError;
    use forge_k8s::runtime_release::distribution::{
        builder::{BuildPolicy, ReleaseBuilder},
        pvc::{PvcBundle, ReleaseAnnouncement, ReleaseBundlePublished},
        GlobalReleasePublisher,
    };
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    struct Dispatch {
        client: ureq::Agent,
        endpoint: String,
        token: String,
    }

    impl ReleaseAnnouncement for Dispatch {
        fn announce(
            &self,
            event: &ReleaseBundlePublished,
            manifest: &[u8],
        ) -> Result<(), K8sError> {
            let manifest_json =
                std::str::from_utf8(manifest).map_err(|e| K8sError::Parse(e.to_string()))?;
            let bytes = serde_json::to_vec(
                &serde_json::json!({ "event": event, "manifest_json": manifest_json }),
            )
            .map_err(|e| K8sError::Parse(e.to_string()))?;
            let mut response = self
                .client
                .post(&self.endpoint)
                .header("Authorization", format!("Bearer {}", self.token))
                .header("Content-Type", "application/json")
                .header("Forge-Destination", "release.bundle.publish")
                .header("Forge-Envelope-Version", "1")
                .header("Forge-Contract-Version", "1")
                .header("Forge-Request-Id", &event.event_id)
                .send(bytes)
                .map_err(|e| K8sError::HttpProbe(format!("release announcement failed: {e}")))?;
            if response.status().as_u16() != 202 {
                return Err(K8sError::HttpProbe(
                    "release announcement did not receive durable acceptance".into(),
                ));
            }
            let receipt = response
                .body_mut()
                .with_config()
                .limit(4096)
                .read_to_vec()
                .map_err(|e| K8sError::HttpProbe(format!("invalid release acceptance: {e}")))?;
            let receipt: serde_json::Value =
                serde_json::from_slice(&receipt).map_err(|e| K8sError::Parse(e.to_string()))?;
            if receipt["request_id"].as_str() != Some(event.event_id.as_str())
                || receipt["event_id"].as_str().is_none_or(str::is_empty)
            {
                return Err(K8sError::HttpProbe(
                    "release acceptance did not identify the submitted event".into(),
                ));
            }
            Ok(())
        }
    }

    fn variable(name: &str) -> Result<String, String> {
        std::env::var(name).map_err(|_| format!("{name} is required"))
    }

    pub fn run() -> Result<(), String> {
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let target = PathBuf::from(variable("CARGO_TARGET_DIR")?);
        if !target.is_absolute() {
            return Err("CARGO_TARGET_DIR must be absolute".into());
        }
        let inventory = target.join("pvc-release-inventory.json");
        let commit = variable("FORGE_RELEASE_COMMIT")?;
        let seq = variable("FORGE_RELEASE_PROMOTION_SEQ")?
            .parse()
            .map_err(|_| "invalid promotion sequence")?;
        match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
            [mode] if mode == "build" => {
                let policy: BuildPolicy = serde_yaml_ng::from_slice(
                    &fs.read_bytes("/etc/forge-release/build.yaml".into())
                        .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                let process = ProcessService::from_io(SystemProcessClient::default());
                let bundle = ReleaseBuilder {
                    fs: &fs,
                    process: &process,
                    source: Path::new("/source"),
                    target: &target,
                }
                .build(&policy, commit, seq)
                .map_err(|e| e.to_string())?;
                fs.write_bytes(
                    inventory,
                    serde_json::to_vec(&bundle).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())
            }
            [mode] if mode == "publish" => {
                let bundle: PvcBundle =
                    serde_json::from_slice(&fs.read_bytes(inventory).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?;
                if bundle.abi.commit != commit
                    || bundle.abi.promotion_seq != seq
                    || bundle.files.values().any(|path| !path.starts_with(&target))
                {
                    return Err("build inventory differs from admitted release job".into());
                }
                let dispatch_origin = variable("FORGE_RELEASE_DISPATCH_ORIGIN")?;
                if !dispatch_origin.starts_with("https://") {
                    return Err("FORGE_RELEASE_DISPATCH_ORIGIN must use HTTPS".into());
                }
                let dispatch = Dispatch {
                    client: ureq::Agent::config_builder()
                        .timeout_global(Some(Duration::from_secs(30)))
                        .max_redirects(0)
                        .build()
                        .into(),
                    endpoint: format!(
                        "{}/forge/v1/dispatch",
                        dispatch_origin.trim_end_matches('/')
                    ),
                    token: variable("FORGE_RELEASE_PUBLISH_TOKEN")?,
                };
                let event = GlobalReleasePublisher::new(fs, "/global-release".into(), 1)
                    .publish_pvc_bundle(Path::new("/global-release-web"), &bundle, &dispatch)
                    .map_err(|e| e.to_string())?;
                println!("Published {}", event.identity.version);
                Ok(())
            }
            _ => Err("usage: forge-release-publisher build|publish".into()),
        }
    }
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    match publisher::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("The release publisher requires Unix symlink and rename semantics");
    std::process::ExitCode::FAILURE
}
