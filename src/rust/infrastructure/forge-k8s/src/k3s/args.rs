//! Pure argv and ProcessRequest builders for `k3s` and `kubectl` operations (no shell wrapper).

use crate::config::K3sConfig;
use crate::error::K8sError;
use crate::helm::postgres::POSTGRES_NAMESPACE;
use crate::k3s::postgres_sql::validate_database;
use crate::port::{K3sRequest, PostgresSchemaBudget, WorkloadLogTarget};
use crate::validation::{
    validate_dns_label, validate_https_url, validate_k3s_version, validate_label_selector,
    validate_no_parent_traversal, validate_safe_token,
};
use forge_clients::process::{
    EnvPolicy, ProcessRequest, StdinPolicy, StdioPolicy, TeardownPolicy, TimeoutPolicy,
};
use std::path::Path;
use std::time::Duration;

pub(crate) fn bounded_process(
    config: &K3sConfig,
    argv: Vec<String>,
    stdin: StdinPolicy,
) -> ProcessRequest {
    ProcessRequest {
        argv,
        cwd: None,
        env: EnvPolicy::Inherit,
        stdin,
        stdio: StdioPolicy::Capture {
            max_stdout: Some(config.max_capture_bytes),
            max_stderr: Some(config.max_capture_bytes),
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(config.command_timeout_secs)),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

pub(super) fn kubectl_base_argv(config: &K3sConfig) -> Result<Vec<String>, K8sError> {
    kubectl_argv(config, config.request_timeout_secs)
}

fn kubectl_argv(config: &K3sConfig, request_timeout_secs: u64) -> Result<Vec<String>, K8sError> {
    let mut argv = vec!["kubectl".to_string()];
    if let Some(kubeconfig) = &config.kubeconfig_path {
        validate_no_parent_traversal("kubeconfig_path", kubeconfig)?;
        argv.push("--kubeconfig".to_string());
        argv.push(kubeconfig.to_string_lossy().into_owned());
    }
    if let Some(ctx) = &config.context_name {
        validate_safe_token("context_name", ctx)?;
        argv.push("--context".to_string());
        argv.push(ctx.clone());
    }
    argv.push(format!("--request-timeout={request_timeout_secs}s"));
    Ok(argv)
}

fn image_process(
    config: &K3sConfig,
    argv: Vec<String>,
    stdin: StdinPolicy,
    stage: Option<&std::path::Path>,
) -> ProcessRequest {
    let mut request = bounded_process(config, argv, stdin);
    request.timeout = TimeoutPolicy::Bounded(Duration::from_secs(600));
    request.teardown = TeardownPolicy::ProcessGroup {
        grace: Duration::from_secs(2),
        kill_wait: Duration::from_secs(2),
    };
    let mut overrides = std::collections::BTreeMap::new();
    if let Some(stage) = stage {
        overrides.insert("TMPDIR".into(), stage.to_string_lossy().into_owned());
    }
    request.env = EnvPolicy::Cleared {
        retain: [
            "PATH",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
            "https_proxy",
            "http_proxy",
            "no_proxy",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        set: overrides,
    };
    request
}

fn isolated_buildah(stage: &std::path::Path) -> Result<Vec<String>, K8sError> {
    crate::base_image::archive_path(&stage.join("base.oci.tar"))?;
    Ok(vec![
        "buildah".into(),
        format!("--root={}", stage.join("storage").display()),
        format!("--runroot={}", stage.join("run").display()),
        "--storage-driver=vfs".into(),
    ])
}

/// Build an explicit-argv, bounded [`ProcessRequest`] for any [`K3sRequest`].
///
/// Guarantees zero `sh -c` / `bash -c` invocations; pipelines become explicit
/// `StdinPolicy::Bytes` inputs to individual target binaries.
pub fn build_k3s_process_request(
    config: &K3sConfig,
    req: &K3sRequest,
) -> Result<ProcessRequest, K8sError> {
    match req {
        K3sRequest::BuildBaseImage {
            from,
            image,
            workdir,
            stage,
        } => {
            let containerfile = crate::base_image::containerfile(from, image, workdir)?;
            let mut argv = isolated_buildah(stage)?;
            argv.extend([
                "bud".into(),
                "--isolation=chroot".into(),
                "--format=oci".into(),
                "--timestamp=0".into(),
                "--file=-".into(),
                "--tag".into(),
                image.clone(),
                stage.join("context").to_string_lossy().into_owned(),
            ]);
            Ok(image_process(
                config,
                argv,
                StdinPolicy::Bytes(containerfile.into_bytes()),
                Some(stage),
            ))
        }
        K3sRequest::ExportBaseImage { image, stage } => {
            validate_safe_token("image", image)?;
            let mut argv = isolated_buildah(stage)?;
            argv.extend([
                "push".into(),
                format!("--digestfile={}", stage.join("digest").display()),
                image.clone(),
                format!(
                    "oci-archive:{}:{image}",
                    stage.join("base.oci.tar").display()
                ),
            ]);
            Ok(image_process(config, argv, StdinPolicy::Null, Some(stage)))
        }
        K3sRequest::ReadOciEntry { archive, entry } => {
            crate::base_image::archive_path(archive)?;
            if entry != "index.json"
                && !entry
                    .strip_prefix("blobs/sha256/")
                    .is_some_and(|hash| crate::base_image::sha256_digest(&format!("sha256:{hash}")))
            {
                return Err(K8sError::Validation("invalid OCI entry path".into()));
            }
            Ok(image_process(
                config,
                vec![
                    "tar".into(),
                    "--extract".into(),
                    "--to-stdout".into(),
                    "--file".into(),
                    archive.to_string_lossy().into_owned(),
                    "--".into(),
                    entry.clone(),
                ],
                StdinPolicy::Null,
                None,
            ))
        }
        K3sRequest::PublishOciArchive { from, to } => {
            crate::base_image::archive_path(from)?;
            crate::base_image::archive_path(to)?;
            Ok(image_process(
                config,
                vec![
                    "ln".into(),
                    "--no-target-directory".into(),
                    "--".into(),
                    from.to_string_lossy().into_owned(),
                    to.to_string_lossy().into_owned(),
                ],
                StdinPolicy::Null,
                None,
            ))
        }
        K3sRequest::ImportOciArchive { archive } => {
            crate::base_image::archive_path(archive)?;
            let argv = vec![
                "k3s".into(),
                "ctr".into(),
                "--namespace".into(),
                "k8s.io".into(),
                "images".into(),
                "import".into(),
                "--digests".into(),
                archive.to_string_lossy().into_owned(),
            ];
            Ok(image_process(config, argv, StdinPolicy::Null, None))
        }
        K3sRequest::ListLocalOciImages => Ok(image_process(
            config,
            ["k3s", "ctr", "--namespace", "k8s.io", "images", "list"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            StdinPolicy::Null,
            None,
        )),
        K3sRequest::PinLocalOciImage { source, reference } => {
            validate_safe_token("source image", source)?;
            validate_safe_token("image reference", reference)?;
            Ok(image_process(
                config,
                [
                    "k3s",
                    "ctr",
                    "--namespace",
                    "k8s.io",
                    "images",
                    "tag",
                    source,
                    reference,
                ]
                .into_iter()
                .map(str::to_owned)
                .collect(),
                StdinPolicy::Null,
                None,
            ))
        }
        K3sRequest::WorkspaceAdmissionSmoke { pod } => {
            validate_dns_label("supervisor pod", pod)?;
            if !pod.starts_with("forge-workspace-supervisor-") {
                return Err(K8sError::Validation(
                    "expected a workspace supervisor Pod".into(),
                ));
            }
            let mut argv = kubectl_base_argv(config)?;
            argv.extend(
                [
                    "exec",
                    pod.as_str(),
                    "--namespace",
                    "cicd",
                    "--container",
                    "supervisor",
                    "--",
                    "/run/forge-tools/forge-workspace-control",
                    "--check-writer-admission",
                ]
                .into_iter()
                .map(str::to_owned),
            );
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::AgentSmokeExec { agent, probe } => {
            let mut argv = kubectl_base_argv(config)?;
            argv.extend([
                "exec".into(),
                format!("deployment/forge-{}-proxy-smoke", agent.name()),
                "--namespace".into(),
                crate::agent_smoke::NAMESPACE.into(),
                "--container".into(),
                "smoke".into(),
                "--".into(),
                "/usr/bin/timeout".into(),
                "--kill-after=2s".into(),
                "20s".into(),
            ]);
            argv.extend(probe.argv(*agent));
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::WorkloadLogs {
            namespace,
            release,
            container,
            target,
            tail_lines,
        } => {
            validate_dns_label("namespace", namespace)?;
            validate_dns_label("release", release)?;
            validate_dns_label("container", container)?;
            let mut argv = kubectl_base_argv(config)?;
            let kind = match target {
                WorkloadLogTarget::Deployment => "deployment",
                WorkloadLogTarget::Job => "job",
                WorkloadLogTarget::Pod => "pod",
            };
            argv.extend([
                "logs".into(),
                format!("{kind}/{release}"),
                "--namespace".into(),
                namespace.clone(),
                "--container".into(),
                container.clone(),
                format!("--tail={tail_lines}"),
            ]);
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::HostPostgresDump { .. } | K3sRequest::HostPostgresQuery { .. } => {
            let mut argv = ["/usr/bin/sudo", "-n", "-u", "postgres", "--"]
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let stdin = match req {
                K3sRequest::HostPostgresDump { globals: true } => {
                    argv.extend(
                        [
                            "/usr/lib/postgresql/16/bin/pg_dumpall",
                            "--globals-only",
                            "--quote-all-identifiers",
                            "--host=/var/run/postgresql",
                            "--port=5432",
                            "--no-password",
                        ]
                        .map(str::to_owned),
                    );
                    StdinPolicy::Null
                }
                K3sRequest::HostPostgresDump { globals: false } => {
                    argv.extend(
                        [
                            "/usr/lib/postgresql/16/bin/pg_dump",
                            "--format=custom",
                            "--host=/var/run/postgresql",
                            "--port=5432",
                            "--no-password",
                            "--dbname=forge_agent",
                        ]
                        .map(str::to_owned),
                    );
                    StdinPolicy::Null
                }
                K3sRequest::HostPostgresQuery { database, sql } => {
                    validate_database(database)?;
                    argv.extend(
                        [
                            "/usr/lib/postgresql/16/bin/psql",
                            "--no-psqlrc",
                            "--no-password",
                            "--host=/var/run/postgresql",
                            "--port=5432",
                            "-At",
                            "-v",
                            "ON_ERROR_STOP=1",
                        ]
                        .map(str::to_owned),
                    );
                    argv.push(format!("--dbname={database}"));
                    argv.push("--file=-".into());
                    StdinPolicy::Bytes(sql.clone())
                }
                _ => unreachable!(),
            };
            let mut dump_config = config.clone();
            dump_config.max_capture_bytes = 128 * 1024 * 1024;
            let mut request = bounded_process(&dump_config, argv, stdin);
            request.env = EnvPolicy::Cleared {
                retain: vec![],
                set: Default::default(),
            };
            Ok(request)
        }
        K3sRequest::RestoreHostPostgresArchive(archive) => {
            if config.kubeconfig_path.is_none() {
                return Err(K8sError::Config(
                    "PostgreSQL restore requires an explicit kubeconfig".into(),
                ));
            }
            let mut argv = kubectl_argv(config, 180)?;
            argv.extend(
                [
                    "exec",
                    "--namespace",
                    POSTGRES_NAMESPACE,
                    "postgres16-0",
                    "--container=postgres",
                    "--stdin",
                    "--",
                    "pg_restore",
                    "--no-password",
                    "--host=/var/run/postgresql",
                    "--port=5432",
                    "--username=postgres",
                    "--dbname=postgres",
                    "--create",
                    "--exit-on-error",
                ]
                .map(str::to_owned),
            );
            let mut request = bounded_process(config, argv, StdinPolicy::Bytes(archive.clone()));
            request.timeout = TimeoutPolicy::Bounded(Duration::from_secs(180));
            request.env = EnvPolicy::Cleared {
                retain: vec!["PATH".into(), "HOME".into()],
                set: [("KUBECTL_REMOTE_COMMAND_WEBSOCKETS".into(), "false".into())].into(),
            };
            Ok(request)
        }
        K3sRequest::FenceHostPostgresSource => {
            let mut request = bounded_process(
                config,
                [
                    "/usr/bin/systemctl",
                    "--no-ask-password",
                    "mask",
                    "--now",
                    "postgresql@16-main.service",
                ]
                .map(str::to_owned)
                .to_vec(),
                StdinPolicy::Null,
            );
            request.timeout = TimeoutPolicy::Bounded(Duration::from_secs(120));
            request.env = EnvPolicy::Cleared {
                retain: vec![],
                set: Default::default(),
            };
            Ok(request)
        }
        K3sRequest::TcpForwardUnit(action) => {
            let mut request = bounded_process(config, action.argv()?, StdinPolicy::Null);
            request.env = EnvPolicy::Cleared {
                retain: vec![],
                set: Default::default(),
            };
            Ok(request)
        }
        K3sRequest::DeletePostgresManagerDraft {
            uid,
            resource_version,
            volume_claim_uid,
        } => {
            let valid_uid = |uid: &str| {
                uid.len() == 36 && uid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            };
            if config.kubeconfig_path.is_none()
                || !valid_uid(uid)
                || volume_claim_uid.as_deref().is_some_and(|id| !valid_uid(id))
                || resource_version.is_empty()
                || !resource_version.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(K8sError::Validation(
                    "invalid manager draft deletion preconditions".into(),
                ));
            }
            let mut argv = kubectl_base_argv(config)?;
            let path = volume_claim_uid.as_ref().map_or_else(
                || "/api/v1/namespaces/database/persistentvolumeclaims/postgres-manager".into(),
                |id| format!("/api/v1/persistentvolumes/pvc-{id}"),
            );
            argv.extend(["delete", "--raw", &path, "-f", "-"].map(str::to_owned));
            let options = serde_json::json!({
                "apiVersion": "v1", "kind": "DeleteOptions",
                "preconditions": { "uid": uid, "resourceVersion": resource_version }
            });
            Ok(bounded_process(
                config,
                argv,
                StdinPolicy::Bytes(options.to_string().into_bytes()),
            ))
        }
        K3sRequest::ReadJetStreamAdmin => {
            if config.kubeconfig_path.is_none() {
                return Err(K8sError::Config(
                    "JetStream configuration requires an explicit kubeconfig".into(),
                ));
            }
            let mut argv = kubectl_base_argv(config)?;
            argv.extend([
                "get", "secret/forge-jetstream-admin", "--namespace", crate::jetstream::NAMESPACE,
                "--output",
                r#"go-template={{printf "{\"username\":%q,\"password\":%q}" (.data.username | base64decode) (.data.password | base64decode)}}"#,
            ].map(str::to_owned));
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::ReadPostgresManagerCredentials => {
            if config.kubeconfig_path.is_none() {
                return Err(K8sError::Config(
                    "PostgreSQL manager credentials require an explicit kubeconfig".into(),
                ));
            }
            let mut argv = kubectl_base_argv(config)?;
            argv.extend([
                "get", "secret/postgres-manager", "--namespace", POSTGRES_NAMESPACE, "--output",
                r#"go-template={{printf "{\"databasePassword\":%q,\"certificate\":%q}" (.data.databasePassword | base64decode) (.data.tlsCertificate | base64decode)}}"#,
            ].map(str::to_owned));
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::RuntimeReleaseMain
        | K3sRequest::RuntimeReleaseHead
        | K3sRequest::RuntimeReleaseAncestor { .. }
        | K3sRequest::RuntimeReleaseAdvance { .. } => {
            crate::runtime_release::promotion::git_request(config, req)
        }
        K3sRequest::RuntimeMainCommit | K3sRequest::InstallRuntimeBinary { .. } => {
            let argv = match req {
                K3sRequest::RuntimeMainCommit => [
                    "/usr/bin/sudo",
                    "-n",
                    "-u",
                    "lrocha",
                    "--",
                    "/usr/bin/git",
                    "rev-parse",
                    "--verify",
                    "refs/remotes/origin/main",
                ]
                .map(str::to_owned)
                .to_vec(),
                K3sRequest::InstallRuntimeBinary {
                    artifact,
                    destination,
                } => {
                    validate_no_parent_traversal("runtime source", artifact)?;
                    validate_no_parent_traversal("runtime destination", destination)?;
                    let allowed_binary = [
                        crate::runtime_release::RuntimeRole::PgProxy,
                        crate::runtime_release::RuntimeRole::Ci,
                        crate::runtime_release::RuntimeRole::EventRelay,
                        crate::runtime_release::RuntimeRole::ProxyBootstrap,
                        crate::runtime_release::RuntimeRole::WorkspaceControl,
                    ]
                    .iter()
                    .any(|role| {
                        artifact.file_name().and_then(|name| name.to_str()) == Some(role.binary())
                            && destination.ends_with(Path::new("bin").join(role.binary()))
                    });
                    if !artifact.is_absolute()
                        || !destination.starts_with("/opt/homelab-forge/releases")
                        || !allowed_binary
                    {
                        return Err(K8sError::Validation(
                            "invalid runtime binary staging path".into(),
                        ));
                    }
                    let mut argv = [
                        "/usr/bin/install",
                        "-D",
                        "-m",
                        "0755",
                        "-o",
                        "root",
                        "-g",
                        "root",
                        "--",
                    ]
                    .map(str::to_owned)
                    .to_vec();
                    argv.push(artifact.to_string_lossy().into_owned());
                    argv.push(destination.to_string_lossy().into_owned());
                    argv
                }
                _ => unreachable!(),
            };
            let mut request = bounded_process(config, argv, StdinPolicy::Null);
            request.env = EnvPolicy::Cleared {
                retain: vec![],
                set: Default::default(),
            };
            Ok(request)
        }
        K3sRequest::ControlHostService { service, enabled } => {
            let argv = [
                "/usr/bin/systemctl",
                "--no-ask-password",
                if *enabled { "enable" } else { "disable" },
                "--now",
                "--",
                service.unit(),
            ]
            .map(str::to_owned)
            .to_vec();
            let mut request = bounded_process(config, argv, StdinPolicy::Null);
            request.timeout = TimeoutPolicy::Bounded(Duration::from_secs(90));
            Ok(request)
        }
        K3sRequest::StopHostPostgresClients => {
            let argv = [
                "/usr/bin/systemctl",
                "--no-ask-password",
                "stop",
                "--",
                "forge-agent-runner.service",
                "forge-coding-worker.service",
                "forge-codex-author-worker.service",
                "forge-gemini-worker.service",
                "forge-grok-worker.service",
                "forge-publication-worker.service",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            let mut request = bounded_process(config, argv, StdinPolicy::Null);
            request.timeout = TimeoutPolicy::Bounded(Duration::from_secs(120));
            request.env = EnvPolicy::Cleared {
                retain: Default::default(),
                set: Default::default(),
            };
            Ok(request)
        }
        K3sRequest::Hostname => Ok(bounded_process(
            config,
            vec!["hostname".to_string()],
            StdinPolicy::Null,
        )),
        K3sRequest::K3sVersion => Ok(bounded_process(
            config,
            vec!["k3s".to_string(), "--version".to_string()],
            StdinPolicy::Null,
        )),
        K3sRequest::SystemctlEnableAndStart { service } => {
            validate_safe_token("service", service)?;
            Ok(bounded_process(
                config,
                vec![
                    "sudo".to_string(),
                    "-n".to_string(),
                    "systemctl".to_string(),
                    "enable".to_string(),
                    "--now".to_string(),
                    "--no-block".to_string(),
                    service.clone(),
                ],
                StdinPolicy::Null,
            ))
        }
        K3sRequest::SystemctlStatus { service } => {
            validate_safe_token("service", service)?;
            Ok(bounded_process(
                config,
                vec![
                    "systemctl".to_string(),
                    "status".to_string(),
                    service.clone(),
                    "--no-pager".to_string(),
                ],
                StdinPolicy::Null,
            ))
        }
        K3sRequest::JournalTail { service, lines } => {
            validate_safe_token("service", service)?;
            let clamped = (*lines).clamp(1, 500);
            Ok(bounded_process(
                config,
                vec![
                    "sudo".to_string(),
                    "-n".to_string(),
                    "journalctl".to_string(),
                    "-u".to_string(),
                    service.clone(),
                    "--no-pager".to_string(),
                    "-n".to_string(),
                    clamped.to_string(),
                ],
                StdinPolicy::Null,
            ))
        }
        K3sRequest::KubectlVersion => {
            let mut argv = kubectl_base_argv(config)?;
            argv.extend(["version".to_string(), "-o".to_string(), "json".to_string()]);
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::KubectlCurrentContext => {
            let mut argv = kubectl_base_argv(config)?;
            argv.extend(["config".to_string(), "current-context".to_string()]);
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::KubectlGet {
            resource,
            namespace,
            all_namespaces,
            selector,
            output,
        } => {
            validate_safe_token("resource", resource)?;
            let mut argv = kubectl_base_argv(config)?;
            argv.push("get".to_string());
            argv.push(resource.clone());
            if *all_namespaces {
                argv.push("-A".to_string());
            } else if let Some(ns) = namespace {
                validate_dns_label("namespace", ns)?;
                argv.push("--namespace".to_string());
                argv.push(ns.clone());
            }
            if let Some(sel) = selector {
                validate_label_selector(sel)?;
                argv.push("--selector".to_string());
                argv.push(sel.clone());
            }
            if let Some(out) = output {
                argv.push("-o".to_string());
                argv.push(out.as_flag_value().to_string());
            }
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::KubectlCreateNamespace {
            namespace,
            dry_run_client,
        } => {
            validate_dns_label("namespace", namespace)?;
            let mut argv = kubectl_base_argv(config)?;
            argv.extend([
                "create".to_string(),
                "namespace".to_string(),
                namespace.clone(),
            ]);
            if *dry_run_client {
                argv.extend([
                    "--dry-run=client".to_string(),
                    "-o".to_string(),
                    "yaml".to_string(),
                ]);
            }
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::CreateRuntimeSmokeNamespace { namespace }
        | K3sRequest::DeleteRuntimeSmokeNamespace { namespace, .. } => {
            super::runtime_smoke::namespace_request(config, req, namespace)
        }
        K3sRequest::KubectlApplyManifest { manifest_yaml } => {
            if manifest_yaml.trim().is_empty() {
                return Err(K8sError::Validation(
                    "manifest_yaml must not be empty".into(),
                ));
            }
            let mut argv = kubectl_base_argv(config)?;
            argv.extend(["apply".to_string(), "-f".to_string(), "-".to_string()]);
            Ok(bounded_process(
                config,
                argv,
                StdinPolicy::Bytes(manifest_yaml.as_bytes().to_vec()),
            ))
        }
        K3sRequest::KubectlDeleteNamespace {
            namespace,
            wait,
            timeout_secs,
        } => {
            validate_dns_label("namespace", namespace)?;
            let mut argv = kubectl_base_argv(config)?;
            argv.extend([
                "delete".to_string(),
                "namespace".to_string(),
                namespace.clone(),
                "--ignore-not-found".to_string(),
                format!("--wait={wait}"),
                format!("--timeout={}s", (*timeout_secs).clamp(5, 600)),
            ]);
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::KubectlWait {
            namespace,
            target,
            condition,
            timeout_secs,
        } => {
            validate_dns_label("namespace", namespace)?;
            validate_safe_token("wait_target", target)?;
            validate_safe_token("wait_condition", condition)?;
            let timeout = (*timeout_secs).clamp(5, 600);
            let mut argv = kubectl_argv(config, timeout + 5)?;
            argv.extend([
                "wait".to_string(),
                "--namespace".to_string(),
                namespace.clone(),
                format!("--for={condition}"),
                target.clone(),
                format!("--timeout={}s", timeout),
            ]);
            let mut process = bounded_process(config, argv, StdinPolicy::Null);
            process.timeout = TimeoutPolicy::Bounded(Duration::from_secs(timeout + 10));
            Ok(process)
        }
        K3sRequest::PostgresSql { database, sql }
        | K3sRequest::PostgresSchema { database, sql, .. } => {
            validate_database(database)?;
            let phase_timeout = match req {
                K3sRequest::PostgresSchema {
                    budget: PostgresSchemaBudget::Verify { scripts },
                    ..
                } => config.schema_verify_phase_timeout(u64::from(*scripts)),
                _ => config.command_timeout_secs,
            };
            let pod = match req {
                K3sRequest::PostgresSchema { pod, .. } => pod.as_str(),
                _ => "postgres-0",
            };
            validate_dns_label("PostgreSQL pod", pod)?;
            if config.kubeconfig_path.is_none() {
                return Err(K8sError::Config(
                    "PostgreSQL SQL import requires an explicit kubeconfig".into(),
                ));
            }
            let mut argv = kubectl_base_argv(config)?;
            argv.pop();
            argv.push(format!("--request-timeout={phase_timeout}s"));
            argv.extend([
                "exec".into(),
                "--namespace".into(),
                POSTGRES_NAMESPACE.into(),
                pod.into(),
                "--container=postgres".into(),
                "--stdin".into(),
                "--".into(),
                "psql".into(),
                "--no-psqlrc".into(),
                "--no-password".into(),
                "--host=/var/run/postgresql".into(),
                "--port=5432".into(),
                "--username=postgres".into(),
                format!("--dbname={database}"),
                "--set=ON_ERROR_STOP=1".into(),
            ]);
            if matches!(req, K3sRequest::PostgresSql { .. }) {
                argv.push("--single-transaction".into());
            }
            argv.push("--file=-".into());
            let mut request = bounded_process(config, argv, StdinPolicy::Bytes(sql.clone()));
            request.timeout = TimeoutPolicy::Bounded(Duration::from_secs(phase_timeout));
            request.env = EnvPolicy::Cleared {
                retain: vec!["PATH".into(), "HOME".into(), "LANG".into(), "LC_ALL".into()],
                set: if matches!(req, K3sRequest::PostgresSchema { .. }) {
                    // The WebSocket exec stream can wait for stdin after an early psql exit.
                    [("KUBECTL_REMOTE_COMMAND_WEBSOCKETS".into(), "false".into())].into()
                } else {
                    Default::default()
                },
            };
            Ok(request)
        }
        K3sRequest::FetchUrl { url } => {
            validate_https_url("url", url)?;
            Ok(bounded_process(
                config,
                vec!["curl".to_string(), "-fsSL".to_string(), url.clone()],
                StdinPolicy::Null,
            ))
        }
        K3sRequest::RunK3sInstaller {
            installer_path,
            version,
            write_kubeconfig_mode,
            node_name,
        } => {
            validate_no_parent_traversal("installer_path", installer_path)?;
            validate_dns_label("node_name", node_name)?;
            if write_kubeconfig_mode.len() != 3
                || !write_kubeconfig_mode
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'7'))
            {
                return Err(K8sError::Validation(
                    "write_kubeconfig_mode must be a 3-digit octal mode".into(),
                ));
            }
            let mut argv = vec!["sudo".to_string(), "-n".to_string()];
            if let Some(version) = version {
                validate_k3s_version(version)?;
                argv.push(format!("INSTALL_K3S_VERSION={version}"));
            }
            argv.extend([
                "/bin/sh".to_string(),
                "--".to_string(),
                installer_path.to_string_lossy().into_owned(),
                "server".to_string(),
                "--write-kubeconfig-mode".to_string(),
                write_kubeconfig_mode.clone(),
                "--node-name".to_string(),
                node_name.clone(),
            ]);
            let mut request = bounded_process(config, argv, StdinPolicy::Null);
            request.teardown = TeardownPolicy::ProcessGroup {
                grace: Duration::from_secs(2),
                kill_wait: Duration::from_secs(2),
            };
            Ok(request)
        }
        K3sRequest::AptUpdate => Ok(bounded_process(
            config,
            vec![
                "sudo".to_string(),
                "-n".to_string(),
                "apt-get".to_string(),
                "update".to_string(),
            ],
            StdinPolicy::Null,
        )),
        K3sRequest::AptInstall { packages } => {
            if packages.is_empty() {
                return Err(K8sError::Validation(
                    "apt_install packages must not be empty".into(),
                ));
            }
            let mut argv = vec![
                "sudo".to_string(),
                "-n".to_string(),
                "apt-get".to_string(),
                "install".to_string(),
                "-y".to_string(),
            ];
            for pkg in packages {
                validate_safe_token("apt_package", pkg)?;
                argv.push(pkg.clone());
            }
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::GpgDearmor { armored_key } => {
            if armored_key.is_empty() {
                return Err(K8sError::Validation(
                    "gpg armored_key must not be empty".into(),
                ));
            }
            Ok(bounded_process(
                config,
                vec!["gpg".to_string(), "--dearmor".to_string()],
                StdinPolicy::Bytes(armored_key.clone()),
            ))
        }
        K3sRequest::WritePrivilegedFile { path, content } => {
            validate_no_parent_traversal("privileged_file_path", path)?;
            if !path.is_absolute() {
                return Err(K8sError::Validation(
                    "privileged_file_path must be absolute".into(),
                ));
            }
            Ok(bounded_process(
                config,
                vec![
                    "sudo".to_string(),
                    "-n".to_string(),
                    "tee".to_string(),
                    path.to_string_lossy().into_owned(),
                ],
                StdinPolicy::Bytes(content.clone()),
            ))
        }
    }
}
