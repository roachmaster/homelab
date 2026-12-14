//! Pure argv and ProcessRequest builders for `helm` operations.

use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::port::{HelmInstallMode, HelmRequest};
use crate::validation::{
    validate_chart_path, validate_dns_label, validate_https_url, validate_no_parent_traversal,
    validate_safe_token, validate_set_pair,
};
use forge_clients::process::{
    EnvPolicy, ProcessRequest, StdinPolicy, StdioPolicy, TeardownPolicy, TimeoutPolicy,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

pub(crate) fn bounded_helm_process(config: &HelmConfig, argv: Vec<String>) -> ProcessRequest {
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
        HelmRequest::RepoAdd {
            name,
            url,
            workspace,
        } => {
            validate_dns_label("repo_name", name)?;
            validate_https_url("repo_url", url)?;
            repository_command(config, workspace, &["repo", "add", name, url])
        }
        HelmRequest::SearchRepo { chart, workspace } => {
            validate_safe_token("chart", chart)?;
            repository_command(
                config,
                workspace,
                &["search", "repo", chart, "--output", "json"],
            )
        }
        HelmRequest::Pull {
            chart,
            version,
            workspace,
        } => {
            validate_safe_token("chart", chart)?;
            validate_safe_token("version", version)?;
            repository_command(
                config,
                workspace,
                &[
                    "pull",
                    chart,
                    "--version",
                    version,
                    "--destination",
                    &workspace.to_string_lossy(),
                ],
            )
        }
        HelmRequest::ShowValues { chart } => {
            let path = validate_chart_path(&config.chart_root, chart)?;
            Ok(bounded_helm_process(
                config,
                vec![
                    "helm".into(),
                    "show".into(),
                    "values".into(),
                    path.to_string_lossy().into_owned(),
                ],
            ))
        }
        HelmRequest::Install {
            release,
            chart,
            namespace,
            values_file,
            mode,
        } => {
            validate_dns_label("release", release)?;
            validate_dns_label("namespace", namespace)?;
            let path = validate_chart_path(&config.chart_root, chart)?;
            let mut argv = vec![
                "helm".into(),
                "install".into(),
                release.clone(),
                path.to_string_lossy().into_owned(),
                "--namespace".into(),
                namespace.clone(),
            ];
            match mode {
                HelmInstallMode::Inspect => {
                    argv.extend(["--dry-run=client".into(), "--hide-secret".into()]);
                }
                HelmInstallMode::Preflight | HelmInstallMode::Apply => {
                    push_kube_flags(config, &mut argv)?;
                    argv.push("--create-namespace".into());
                    if *mode == HelmInstallMode::Preflight {
                        argv.extend(["--dry-run=server".into(), "--hide-secret".into()]);
                    } else {
                        let timeout = config.command_timeout_secs.saturating_sub(5).max(1);
                        argv.extend([
                            "--wait".into(),
                            "--rollback-on-failure".into(),
                            "--timeout".into(),
                            format!("{timeout}s"),
                        ]);
                    }
                }
            }
            if let Some(values) = values_file {
                let values = validate_chart_path(&config.chart_root, values)?;
                argv.extend(["--values".into(), values.to_string_lossy().into_owned()]);
            }
            Ok(bounded_helm_process(config, argv))
        }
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
                argv.push("--rollback-on-failure".to_string());
            }
            if *wait {
                argv.push("--wait".to_string());
            }
            if *dry_run {
                argv.push("--dry-run=server".to_string());
                argv.push("--hide-secret".to_string());
            }
            argv.push("--timeout".to_string());
            argv.push(format!("{}s", (*timeout_secs).clamp(10, 600)));
            push_values_and_sets(&mut argv, values_files, set_values, set_string_values)?;
            Ok(bounded_helm_process(config, argv))
        }
        HelmRequest::RuntimeSmokeUpgrade {
            release,
            chart_dir,
            namespace,
            values,
            ..
        }
        | HelmRequest::RuntimeSmokeTemplate {
            release,
            chart_dir,
            namespace,
            values,
        } => {
            let root = std::path::Path::new(crate::runtime_release::SMOKE_RESULTS_ROOT);
            if chart_dir.parent() != Some(root)
                || !chart_dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("forge-ci-smoke-chart-"))
                || !release.starts_with("forge-ci-smoke-")
                || !namespace.starts_with(release)
                || !namespace.ends_with("-fixture")
            {
                return Err(K8sError::Validation(
                    "expected the protected planner smoke chart and fixture".into(),
                ));
            }
            let mut staged = config.clone();
            staged.chart_root = root.into();
            let action = if let HelmRequest::RuntimeSmokeUpgrade { dry_run, .. } = req {
                HelmRequest::UpgradeInstall {
                    release: release.clone(),
                    chart_dir: chart_dir.clone(),
                    namespace: namespace.clone(),
                    values_files: vec![],
                    set_values: Default::default(),
                    set_string_values: values.clone(),
                    dry_run: *dry_run,
                    atomic: false,
                    wait: false,
                    timeout_secs: 180,
                    create_namespace: false,
                }
            } else {
                HelmRequest::Template {
                    release: release.clone(),
                    chart_dir: chart_dir.clone(),
                    namespace: namespace.clone(),
                    values_files: vec![],
                    set_values: Default::default(),
                    set_string_values: values.clone(),
                }
            };
            let mut request = build_helm_process_request(&staged, &action)?;
            request.env = EnvPolicy::Cleared {
                retain: vec![],
                set: [("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into())].into(),
            };
            Ok(request)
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

fn repository_command(
    config: &HelmConfig,
    workspace: &std::path::Path,
    args: &[&str],
) -> Result<ProcessRequest, K8sError> {
    validate_no_parent_traversal("repository workspace", workspace)?;
    let mut argv = vec!["helm".into()];
    argv.extend(args.iter().map(|arg| (*arg).to_string()));
    argv.extend([
        "--repository-config".into(),
        workspace
            .join("repositories.yaml")
            .to_string_lossy()
            .into_owned(),
        "--repository-cache".into(),
        workspace.join("index").to_string_lossy().into_owned(),
    ]);
    Ok(bounded_helm_process(config, argv))
}
