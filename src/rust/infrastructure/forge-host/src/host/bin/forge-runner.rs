//! Authenticated Mission Control runner for work, drive-packet, usage, and workspace APIs.

use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use forge_clients::jetstream::Credentials;
use forge_clients::process::{boot::Config as ProcessConfig, ProcessService, SystemProcessClient};
use forge_host::runner_http::{
    configured_listener, load_artifact_fetch_role_tokens, load_branch_guardian_token,
    load_coding_worker_token, load_drive_packet_token, load_github_ingress_credentials,
    load_github_observer_credentials, load_release_publish_token, load_service_stager_token,
    load_task_control_token, load_task_submit_token, load_token, load_work_config,
    recovery_subscription, serve_recovery, serve_with_scoped_credentials, CliRcSmokeJobLauncher,
    CliReleasePublisherJobLauncher, DefectDlqIngress, GitHubObserverIngress, RcSmokeIngress,
    ReleaseArtifactFetchIngress, ReleaseBuildSubscription, ReleasePublisher, ServiceStagerIngress,
    Services,
};
use forge_postgres::runner_composition::{
    create_drive_packet_service, create_usage_service, create_work_service, runner_pg_config,
};
use forge_work::drive_packet::DrivePacketDispatchPort;

fn fail(message: &str) -> ! {
    eprintln!("forge-runner: {message}");
    std::process::exit(1);
}

fn main() {
    let environ: HashMap<String, String> = std::env::vars().collect();
    let (port, api_only) = match configured_listener(&environ) {
        Ok(pair) => pair,
        Err(error) => fail(&error),
    };
    let token = match load_token(&environ) {
        Ok(token) => token,
        Err(error) => fail(&error),
    };

    let task_submit_token = match load_task_submit_token(&environ, &token) {
        Ok(token) => token.map(Arc::new),
        Err(error) => fail(&error),
    };

    let control_token = load_task_control_token(
        &environ,
        &token,
        task_submit_token.as_deref().map(String::as_str),
    )
    .unwrap_or_else(|error| fail(&error))
    .map(Arc::new);

    let drive_packet_token = load_drive_packet_token(
        &environ,
        &token,
        task_submit_token.as_deref().map(String::as_str),
        control_token.as_deref().map(String::as_str),
    )
    .unwrap_or_else(|error| fail(&error))
    .map(Arc::new);

    let release_publish_token = load_release_publish_token(
        &environ,
        &[
            Some(token.as_str()),
            task_submit_token.as_deref().map(String::as_str),
            control_token.as_deref().map(String::as_str),
            drive_packet_token.as_deref().map(String::as_str),
        ],
    )
    .unwrap_or_else(|error| fail(&error));
    let github_observer_creds = load_github_observer_credentials(
        &environ,
        &[
            Some(token.as_str()),
            task_submit_token.as_deref().map(String::as_str),
            control_token.as_deref().map(String::as_str),
            drive_packet_token.as_deref().map(String::as_str),
            release_publish_token.as_deref(),
        ],
    )
    .unwrap_or_else(|error| fail(&error));
    let github_obs_tok = github_observer_creds
        .as_ref()
        .map(|(obs_tok, _)| obs_tok.clone());
    let github_ingress_creds = load_github_ingress_credentials(
        &environ,
        &[
            Some(token.as_str()),
            task_submit_token.as_deref().map(String::as_str),
            control_token.as_deref().map(String::as_str),
            drive_packet_token.as_deref().map(String::as_str),
            release_publish_token.as_deref(),
            github_obs_tok.as_deref(),
        ],
    )
    .unwrap_or_else(|error| fail(&error));
    let github_ing_tok = github_ingress_creds
        .as_ref()
        .map(|(ing_tok, _)| ing_tok.clone());
    let service_stager_token = load_service_stager_token(
        &environ,
        &[
            Some(token.as_str()),
            task_submit_token.as_deref().map(String::as_str),
            control_token.as_deref().map(String::as_str),
            drive_packet_token.as_deref().map(String::as_str),
            release_publish_token.as_deref(),
            github_obs_tok.as_deref(),
            github_ing_tok.as_deref(),
        ],
    )
    .unwrap_or_else(|error| fail(&error));
    let coding_worker_token = load_coding_worker_token(
        &environ,
        &[
            Some(token.as_str()),
            task_submit_token.as_deref().map(String::as_str),
            control_token.as_deref().map(String::as_str),
            drive_packet_token.as_deref().map(String::as_str),
            release_publish_token.as_deref(),
            github_obs_tok.as_deref(),
            github_ing_tok.as_deref(),
            service_stager_token.as_deref(),
        ],
    )
    .unwrap_or_else(|error| fail(&error));
    let branch_guardian_token = load_branch_guardian_token(
        &environ,
        &[
            Some(token.as_str()),
            task_submit_token.as_deref().map(String::as_str),
            control_token.as_deref().map(String::as_str),
            drive_packet_token.as_deref().map(String::as_str),
            release_publish_token.as_deref(),
            github_obs_tok.as_deref(),
            github_ing_tok.as_deref(),
            service_stager_token.as_deref(),
            Some(coding_worker_token.as_str()),
        ],
    )
    .unwrap_or_else(|error| fail(&error));
    let artifact_fetch_tokens = load_artifact_fetch_role_tokens(
        &environ,
        &[
            Some(token.as_str()),
            task_submit_token.as_deref().map(String::as_str),
            control_token.as_deref().map(String::as_str),
            drive_packet_token.as_deref().map(String::as_str),
            release_publish_token.as_deref(),
            github_obs_tok.as_deref(),
            github_ing_tok.as_deref(),
            service_stager_token.as_deref(),
            Some(coding_worker_token.as_str()),
            branch_guardian_token.as_deref(),
        ],
    )
    .unwrap_or_else(|error| fail(&error));
    // Work + Drive packet services (config load) + workflow thread start.
    let mut work_service = None;
    let mut drive_packet_service: Option<Arc<dyn DrivePacketDispatchPort>> = None;
    let mut workflow_thread = None;
    let mut work_config = None;
    if let Some(path) = environ.get(forge_work::work_config::CONFIG_ENV_VAR) {
        let config = match load_work_config(path) {
            Ok(config) => config,
            Err(error) => fail(&error),
        };
        let pg = match runner_pg_config(&config.owner) {
            Ok(pg) => pg,
            Err(error) => fail(&error),
        };
        match create_drive_packet_service(&config, &pg) {
            Ok(svc) => drive_packet_service = Some(Arc::new(svc)),
            Err(error) => fail(&format!("drive packet service failed: {error}")),
        }
        match create_work_service(&config, &pg) {
            Ok(runner_work) => {
                work_service = Some(runner_work.service);
                workflow_thread = Some(runner_work.workflow_thread);
                work_config = Some(config);
            }
            Err(error) => fail(&format!("work service failed: {error}")),
        }
    }

    // Usage service: Python loads the usage config separately;
    // without one it falls back to the work config's shape, and
    // with neither there is no usage service.
    let usage_config =
        if let Some(path) = environ.get(forge_work::work_config::USAGE_CONFIG_ENV_VAR) {
            match load_work_config(path) {
                Ok(config) => Some(config),
                Err(error) => fail(&error),
            }
        } else {
            work_config.clone()
        };
    let usage_service = match &usage_config {
        Some(config) => {
            let pg = match runner_pg_config(&config.owner) {
                Ok(pg) => pg,
                Err(error) => fail(&error),
            };
            match create_usage_service(config, &pg) {
                Ok(service) => service.map(Arc::new),
                Err(error) => fail(&format!("usage service failed: {error}")),
            }
        }
        None => None,
    };

    let workspace = runner_pg_config("mission-control").unwrap_or_else(|e| fail(&e));
    let mut github_callers = Vec::new();
    if let Some(obs) = github_observer_creds {
        github_callers.push(obs);
    }
    if let Some(ing) = github_ingress_creds {
        github_callers.push(ing);
    }
    let github_observer = if github_callers.is_empty() {
        None
    } else {
        let projects = std::collections::BTreeSet::from(["homelab".to_string()]);
        let repos = std::collections::BTreeSet::from(["roachmaster/homelab".to_string()]);
        Some(
            GitHubObserverIngress::for_postgres_callers(
                workspace.clone(),
                projects,
                repos,
                github_callers,
            )
            .unwrap_or_else(|error| fail(&error)),
        )
    };
    let recovery_store = forge_postgres::PgKernelStore::new(
        workspace.clone(),
        forge_work::kernel::VisibilityBoundary::Internal,
    );
    let service_stager = service_stager_token.map(|credential| {
        ServiceStagerIngress::with_store(
            Arc::new(recovery_store.clone()),
            workspace.owner.clone(),
            credential,
        )
    });
    let global_release_root = environ
        .get("FORGE_RELEASE_GLOBAL_ROOT")
        .cloned()
        .unwrap_or_else(|| "/global-release".into());
    let global_web_root = environ
        .get("FORGE_RELEASE_WEB_ROOT")
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from);
    let artifact_fetch = if artifact_fetch_tokens.is_empty() {
        None
    } else {
        Some(
            ReleaseArtifactFetchIngress::for_global_roots(
                global_release_root.into(),
                global_web_root,
                artifact_fetch_tokens,
            )
            .unwrap_or_else(|error| fail(&error)),
        )
    };
    let defect_dlq = Some(DefectDlqIngress::for_postgres(
        workspace.clone(),
        coding_worker_token,
    ));
    let rc_smoke = branch_guardian_token.map(|credential| {
        let chart_dir = environ
            .get("FORGE_RC_SMOKE_CHART_DIR")
            .cloned()
            .unwrap_or_else(|| "/opt/homelab-forge/charts/forge-rc-smoke".into());
        let kubeconfig = environ
            .get("FORGE_RC_SMOKE_KUBECONFIG")
            .filter(|v| !v.trim().is_empty())
            .map(std::path::PathBuf::from);
        let proc = Arc::new(ProcessService::from_io(SystemProcessClient::new(
            ProcessConfig::default(),
        )));
        RcSmokeIngress::new(
            Arc::new(CliRcSmokeJobLauncher::new(proc, chart_dir, kubeconfig)),
            credential,
        )
    });
    let release_build = environ.get("FORGE_RELEASE_BUILD_NATS_URL").map(|endpoint| {
        let required = |key| {
            environ
                .get(key)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| {
                    fail(&format!(
                        "{key} is required for the release build subscriber"
                    ))
                })
        };
        let secret = |name| {
            let path = required(name);
            let value = std::fs::read_to_string(path)
                .unwrap_or_else(|_| fail(&format!("cannot read {name}")));
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.len() > 2048 {
                fail(&format!("invalid {name}"));
            }
            trimmed.to_owned()
        };
        let subscription = ReleaseBuildSubscription {
            endpoint: endpoint.clone(),
            credentials: Credentials {
                username: secret("FORGE_RELEASE_BUILD_NATS_USER_FILE"),
                password: secret("FORGE_RELEASE_BUILD_NATS_PASSWORD_FILE"),
            },
            sequence_dir: required("FORGE_RELEASE_BUILD_SEQUENCE_DIR").into(),
        };
        let launcher = CliReleasePublisherJobLauncher::new(
            Arc::new(ProcessService::from_io(SystemProcessClient::new(
                ProcessConfig::default(),
            ))),
            required("FORGE_RELEASE_BUILD_CHART_DIR").into(),
            required("FORGE_RELEASE_BUILD_VALUES_FILE").into(),
            environ
                .get("FORGE_RELEASE_BUILD_KUBECONFIG")
                .map(Into::into),
        );
        (subscription, launcher)
    });
    let release_publisher = release_publish_token
        .map(|credential| ReleasePublisher::new(workspace.clone(), credential));
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = Arc::clone(&stop);
        if ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst)).is_err() {
            fail("failed to install the stop handler");
        }
    }

    // Acquire the listener before any background claimant can start.
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(error) => fail(&format!("unable to bind 127.0.0.1:{port}: {error}")),
    };

    let recovery = recovery_subscription(&environ).unwrap_or_else(|error| fail(&error));
    let recovery_failed = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(true));
    let mut background: Vec<std::thread::JoinHandle<()>> = Vec::new();
    {
        let stop = Arc::clone(&stop);
        let ready = Arc::clone(&ready);
        let recovery_failed = Arc::clone(&recovery_failed);
        background.push(std::thread::spawn(move || {
            if let Err(error) = serve_recovery(recovery, recovery_store, &stop) {
                eprintln!("forge-runner: release recovery responder stopped: {error}");
                recovery_failed.store(true, Ordering::SeqCst);
                ready.store(false, Ordering::SeqCst);
                stop.store(true, Ordering::SeqCst);
            }
        }));
    }
    if !api_only {
        if let (Some(start), Some(service)) = (workflow_thread, &work_service) {
            background.push(start.spawn(Arc::clone(service), Arc::clone(&stop)));
        }
    }

    if let Some((subscription, launcher)) = release_build {
        let stop = Arc::clone(&stop);
        background.push(std::thread::spawn(move || subscription.run(launcher, stop)));
    }

    let services = Arc::new(Services {
        release_publisher,
        service_stager,
        artifact_fetch,
        github_observer,
        defect_dlq,
        rc_smoke,
        workspace,
        work: work_service,
        usage: usage_service,
        drive_packets: drive_packet_service,
    });
    serve_with_scoped_credentials(
        listener,
        services,
        Arc::new(token),
        task_submit_token,
        control_token,
        drive_packet_token,
        ready,
        Arc::clone(&stop),
    );
    stop.store(true, Ordering::SeqCst);
    for handle in background {
        let _ = handle.join();
    }
    if recovery_failed.load(Ordering::SeqCst) {
        fail("release recovery responder did not remain available");
    }
}
