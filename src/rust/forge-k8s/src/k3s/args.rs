//! Pure argv and ProcessRequest builders for `k3s` and `kubectl` operations (no shell wrapper).

use crate::config::K3sConfig;
use crate::error::K8sError;
use crate::helm::postgres::POSTGRES_NAMESPACE;
use crate::k3s::postgres_sql::validate_database;
use crate::port::K3sRequest;
use crate::validation::{
    validate_dns_label, validate_https_url, validate_k3s_version, validate_label_selector,
    validate_no_parent_traversal, validate_safe_token,
};
use forge_clients::process::{
    EnvPolicy, ProcessRequest, StdinPolicy, StdioPolicy, TeardownPolicy, TimeoutPolicy,
};
use std::time::Duration;

fn bounded_process(config: &K3sConfig, argv: Vec<String>, stdin: StdinPolicy) -> ProcessRequest {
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

fn kubectl_base_argv(config: &K3sConfig) -> Result<Vec<String>, K8sError> {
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

/// Build an explicit-argv, bounded [`ProcessRequest`] for any [`K3sRequest`].
///
/// Guarantees zero `sh -c` / `bash -c` invocations; pipelines become explicit
/// `StdinPolicy::Bytes` inputs to individual target binaries.
pub fn build_k3s_process_request(
    config: &K3sConfig,
    req: &K3sRequest,
) -> Result<ProcessRequest, K8sError> {
    match req {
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
            let mut argv = kubectl_base_argv(config)?;
            argv.extend([
                "wait".to_string(),
                "--namespace".to_string(),
                namespace.clone(),
                format!("--for={condition}"),
                target.clone(),
                format!("--timeout={}s", (*timeout_secs).clamp(5, 600)),
            ]);
            Ok(bounded_process(config, argv, StdinPolicy::Null))
        }
        K3sRequest::PostgresSql { database, sql }
        | K3sRequest::PostgresSchema { database, sql, .. } => {
            validate_database(database)?;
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
            argv.push(format!(
                "--request-timeout={}s",
                config.command_timeout_secs
            ));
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
