//! Pure argv and ProcessRequest builders for `helm` operations.

use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::port::HelmRequest;
use crate::validation::{
    validate_chart_path, validate_dns_label, validate_no_parent_traversal, validate_safe_token,
    validate_set_pair,
};
use forge_clients::process::{
    EnvPolicy, ProcessRequest, StdinPolicy, StdioPolicy, TeardownPolicy, TimeoutPolicy,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

fn bounded_helm_process(config: &HelmConfig, argv: Vec<String>) -> ProcessRequest {
    ProcessRequest {
        argv,
        cwd: None,
        env: EnvPolicy::Inherit,
        stdin: StdinPolicy::Null,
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

fn push_kube_flags(config: &HelmConfig, argv: &mut Vec<String>) -> Result<(), K8sError> {
    if let Some(kubeconfig) = &config.kubeconfig_path {
        validate_no_parent_traversal("kubeconfig_path", kubeconfig)?;
        argv.push("--kubeconfig".to_string());
        argv.push(kubeconfig.to_string_lossy().into_owned());
    }
    if let Some(ctx) = &config.kube_context {
        validate_safe_token("kube_context", ctx)?;
        argv.push("--kube-context".to_string());
        argv.push(ctx.clone());
    }
    Ok(())
}

fn push_values_and_sets(
    argv: &mut Vec<String>,
    values_files: &[PathBuf],
    set_values: &BTreeMap<String, String>,
    set_string_values: &BTreeMap<String, String>,
) -> Result<(), K8sError> {
    for vf in values_files {
        validate_no_parent_traversal("values_file", vf)?;
        argv.push("--values".to_string());
        argv.push(vf.to_string_lossy().into_owned());
    }
    for (k, v) in set_values {
        validate_set_pair(k, v)?;
        argv.push("--set".to_string());
        argv.push(format!("{k}={v}"));
    }
    for (k, v) in set_string_values {
        validate_set_pair(k, v)?;
        argv.push("--set-string".to_string());
        argv.push(format!("{k}={v}"));
    }
    Ok(())
}

/// Build an explicit-argv, bounded [`ProcessRequest`] for any [`HelmRequest`].
pub fn build_helm_process_request(
    config: &HelmConfig,
    req: &HelmRequest,
) -> Result<ProcessRequest, K8sError> {
    match req {
        HelmRequest::Version => Ok(bounded_helm_process(
            config,
            vec!["helm".to_string(), "version".to_string()],
        )),
        HelmRequest::Lint {
            chart_dir,
            values_files,
        } => {
            let resolved_chart = validate_chart_path(&config.chart_root, chart_dir)?;
            let mut argv = vec![
                "helm".to_string(),
                "lint".to_string(),
                resolved_chart.to_string_lossy().into_owned(),
            ];
            for vf in values_files {
                validate_no_parent_traversal("values_file", vf)?;
                argv.push("--values".to_string());
                argv.push(vf.to_string_lossy().into_owned());
            }
            Ok(bounded_helm_process(config, argv))
        }
        HelmRequest::Template {
            release,
            chart_dir,
            namespace,
            values_files,
            set_values,
            set_string_values,
        } => {
            validate_dns_label("release", release)?;
            validate_dns_label("namespace", namespace)?;
            let resolved_chart = validate_chart_path(&config.chart_root, chart_dir)?;
            let mut argv = vec![
                "helm".to_string(),
                "template".to_string(),
                release.clone(),
                resolved_chart.to_string_lossy().into_owned(),
                "--namespace".to_string(),
                namespace.clone(),
            ];
            push_values_and_sets(&mut argv, values_files, set_values, set_string_values)?;
            Ok(bounded_helm_process(config, argv))
        }
        HelmRequest::UpgradeInstall {
            release,
            chart_dir,
            namespace,
            values_files,
            set_values,
            set_string_values,
            dry_run,
            atomic,
            wait,
            timeout_secs,
            create_namespace,
        } => {
            validate_dns_label("release", release)?;
            validate_dns_label("namespace", namespace)?;
            let resolved_chart = validate_chart_path(&config.chart_root, chart_dir)?;
            let mut argv = vec!["helm".to_string()];
            push_kube_flags(config, &mut argv)?;
            argv.extend([
                "upgrade".to_string(),
                "--install".to_string(),
                release.clone(),
                resolved_chart.to_string_lossy().into_owned(),
                "--namespace".to_string(),
                namespace.clone(),
            ]);
            if *create_namespace {
                argv.push("--create-namespace".to_string());
            }
            if *atomic {
                argv.push("--atomic".to_string());
            }
            if *wait {
                argv.push("--wait".to_string());
            }
            if *dry_run {
                argv.push("--dry-run".to_string());
            }
            argv.push("--timeout".to_string());
            argv.push(format!("{}s", (*timeout_secs).clamp(10, 600)));
            push_values_and_sets(&mut argv, values_files, set_values, set_string_values)?;
            Ok(bounded_helm_process(config, argv))
        }
        HelmRequest::Uninstall {
            release,
            namespace,
            ignore_not_found,
            wait,
            timeout_secs,
        } => {
            validate_dns_label("release", release)?;
            validate_dns_label("namespace", namespace)?;
            let mut argv = vec!["helm".to_string()];
            push_kube_flags(config, &mut argv)?;
            argv.extend([
                "uninstall".to_string(),
                release.clone(),
                "--namespace".to_string(),
                namespace.clone(),
            ]);
            if *ignore_not_found {
                argv.push("--ignore-not-found".to_string());
            }
            if *wait {
                argv.push("--wait".to_string());
            }
            argv.push("--timeout".to_string());
            argv.push(format!("{}s", (*timeout_secs).clamp(5, 600)));
            Ok(bounded_helm_process(config, argv))
        }
        HelmRequest::Status { release, namespace } => {
            validate_dns_label("release", release)?;
            validate_dns_label("namespace", namespace)?;
            let mut argv = vec!["helm".to_string()];
            push_kube_flags(config, &mut argv)?;
            argv.extend([
                "status".to_string(),
                release.clone(),
                "--namespace".to_string(),
                namespace.clone(),
                "--output".to_string(),
                "json".to_string(),
            ]);
            Ok(bounded_helm_process(config, argv))
        }
        HelmRequest::List { namespace } => {
            validate_dns_label("namespace", namespace)?;
            let mut argv = vec!["helm".to_string()];
            push_kube_flags(config, &mut argv)?;
            argv.extend([
                "list".to_string(),
                "--namespace".to_string(),
                namespace.clone(),
                "--output".to_string(),
                "json".to_string(),
            ]);
            Ok(bounded_helm_process(config, argv))
        }
    }
}
