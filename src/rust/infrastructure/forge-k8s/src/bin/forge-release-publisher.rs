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
                let endpoint =
                    dispatch_endpoint(&dispatch_origin, "FORGE_RELEASE_DISPATCH_ORIGIN")?;
                let token = normalize_token(
                    &variable("FORGE_RELEASE_PUBLISH_TOKEN")?,
                    "FORGE_RELEASE_PUBLISH_TOKEN",
                )?;
                let dispatch = Dispatch {
                    client: ureq::Agent::config_builder()
                        .timeout_global(Some(Duration::from_secs(30)))
                        .max_redirects(0)
                        .build()
                        .into(),
                    endpoint,
                    token,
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

    #[cfg(test)]
    mod tests {
        use super::{dispatch_endpoint, normalize_token};

        #[test]
        fn dispatch_endpoint_accepts_http_and_https_origins() {
            assert_eq!(
                dispatch_endpoint(
                    "http://192.168.4.162:18083",
                    "FORGE_RELEASE_DISPATCH_ORIGIN"
                )
                .unwrap(),
                "http://192.168.4.162:18083/forge/v1/dispatch"
            );
            assert_eq!(
                dispatch_endpoint(
                    "  http://192.168.4.162:18083/\n",
                    "FORGE_RELEASE_DISPATCH_ORIGIN"
                )
                .unwrap(),
                "http://192.168.4.162:18083/forge/v1/dispatch"
            );
            assert_eq!(
                dispatch_endpoint("https://runner.example", "FORGE_RELEASE_DISPATCH_ORIGIN")
                    .unwrap(),
                "https://runner.example/forge/v1/dispatch"
            );
            assert_eq!(
                dispatch_endpoint(
                    "https://runner.example:8443/",
                    "FORGE_RELEASE_DISPATCH_ORIGIN"
                )
                .unwrap(),
                "https://runner.example:8443/forge/v1/dispatch"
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
                    dispatch_endpoint(bad, "FORGE_RELEASE_DISPATCH_ORIGIN").is_err(),
                    "expected `{bad}` to be rejected"
                );
            }
        }

        #[test]
        fn normalize_token_trims_trailing_newlines_and_rejects_empty() {
            assert_eq!(
                normalize_token("abc123\n", "FORGE_RELEASE_PUBLISH_TOKEN").unwrap(),
                "abc123"
            );
            assert_eq!(
                normalize_token("  abc123\r\n", "FORGE_RELEASE_PUBLISH_TOKEN").unwrap(),
                "abc123"
            );
            for bad in ["", "\n", "\r\n", "   \t\n"] {
                assert!(
                    normalize_token(bad, "FORGE_RELEASE_PUBLISH_TOKEN").is_err(),
                    "expected `{bad:?}` to be rejected"
                );
            }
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
