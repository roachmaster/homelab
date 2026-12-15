//! Trusted, per-assignment coordinator. Its only client command means "observe
//! durable state"; all authorization, writer identities and targets come from the store.
use forge_core::task::Task;
use forge_host::workspace_wake::{CoordinatorHealth, Request, SOCKET};
use forge_postgres::{
    boot::{installed_workspace_proxy_with_verifier, installed_workspace_publish_handoff},
    PgConfig, PgStage1EvidenceObserver, PgWorkQueueStore,
};
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::WorkQueueService;
use forge_work::worker::workspace_sync::{
    Assignment, BundleVerificationCompletion, PublishOrderObservation, SyncScope,
};
use std::{
    env, fs,
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::UnixListener,
    },
    path::Path,
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};

fn configured_assignment() -> Result<(String, Assignment), String> {
    let agent = env::var("FORGE_AGENT").map_err(|_| "missing agent")?;
    if env::var("FORGE_ROLE").as_deref() != Ok("workspace-control")
        || !matches!(agent.as_str(), "grok" | "agy" | "codex" | "muse")
    {
        return Err("invalid coordinator scope".into());
    }
    let assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: agent.clone(),
        },
        namespace: "cicd".into(),
        claim: format!("forge-{agent}-proxy-smoke-workspace"),
        branch: env::var("FORGE_AGENT_BRANCH").map_err(|_| "missing branch")?,
    };
    Ok((agent, assignment))
}

fn complete_verification(args: &[std::ffi::OsString]) -> Result<(), String> {
    let mut source_lease: Option<String> = None;
    let mut verification_digest: Option<String> = None;
    let mut verified_by: Option<String> = None;
    let mut candidate_commit: Option<String> = None;
    let mut candidate_tree: Option<String> = None;
    let mut idx = 1;
    while idx < args.len() {
        let flag = args[idx]
            .to_str()
            .ok_or("invalid UTF-8 verification completion flag")?;
        let val = args
            .get(idx + 1)
            .and_then(|s| s.to_str())
            .ok_or("missing verification completion argument value")?;
        match flag {
            "--source-lease" => source_lease = Some(val.to_owned()),
            "--verification-digest" => verification_digest = Some(val.to_owned()),
            "--verified-by" => verified_by = Some(val.to_owned()),
            "--candidate-commit" => candidate_commit = Some(val.to_owned()),
            "--candidate-tree" => candidate_tree = Some(val.to_owned()),
            _ => return Err("unsupported verification completion flag".into()),
        }
        idx += 2;
    }
    let completion = BundleVerificationCompletion::from_strings(
        source_lease.as_deref().ok_or("missing --source-lease")?,
        verification_digest.ok_or("missing --verification-digest")?,
        verified_by.ok_or("missing --verified-by")?,
        candidate_commit.ok_or("missing --candidate-commit")?,
        candidate_tree.ok_or("missing --candidate-tree")?,
    )?;
    let (_, assignment) = configured_assignment()?;
    let holder = assignment.coordinator_id()?;
    let pg_host = env::var("FORGE_PG_HOST").unwrap_or_else(|_| "/database-socket".into());
    let handoff = installed_workspace_publish_handoff(
        PgConfig {
            host: pg_host,
            user: "forge_agent".into(),
            ..PgConfig::new("mission-control")
        },
        assignment,
        holder,
    )?;
    let outcome = handoff.run(completion)?;
    let status = match &outcome.observation {
        PublishOrderObservation::Pending { .. } => "pending",
        PublishOrderObservation::Published { .. } => "published",
        PublishOrderObservation::Retry { .. } => "retry",
        PublishOrderObservation::OomKilled => "oom_killed",
    };
    println!(
        "{}",
        serde_json::json!({
            "receipt_id": outcome.receipt_id,
            "publish_lease": outcome.lease.lease,
            "main_revision": outcome.lease.main_revision,
            "status": status,
        })
    );
    Ok(())
}

fn build_workspace_proxy(
    pg: PgConfig,
    assignment: Assignment,
) -> Result<
    impl Task<
        Input = (),
        Output = forge_work::worker::workspace_sync::Turn,
        Error = forge_work::worker::workspace_sync::SyncError,
    >,
    String,
> {
    let holder = assignment.coordinator_id()?;
    let verifier = PgStage1EvidenceObserver::new(pg.clone())?;
    installed_workspace_proxy_with_verifier(pg, assignment, holder, verifier)
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--check-writer-admission"] {
        return forge_host::workspace_supervisor::check_admission();
    }
    if args == ["--supervise"] {
        return forge_host::workspace_supervisor::run();
    }
    if args.first().and_then(|s| s.to_str()) == Some("--complete-verification") {
        return complete_verification(&args);
    }
    if args == ["--ready"] {
        return Request::Readiness
            .send(SOCKET.as_ref())
            .ok()
            .filter(|ok| *ok)
            .map(|_| ())
            .ok_or_else(|| "coordinator has no recent successful turn".to_string());
    }
    if !args.is_empty() {
        return Err("unsupported workspace coordinator operation".into());
    }
    let (_, assignment) = configured_assignment()?;
    // A stable logical observer can resume an existing lease after replacement.
    // Every writer is a distinct immutable Job, fenced by its recorded lease and Pod UID.
    // Correlated PostgreSQL Stage-1 attestations (unit + component) for the active workspace
    // claim automatically trigger WorkspacePublishHandoffTask on the next coordinator turn.
    let pg = PgConfig {
        host: "/database-socket".into(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let proxy = build_workspace_proxy(pg.clone(), assignment.clone())?;
    let queue = WorkQueueService::new(
        assignment.scope.owner.clone(),
        [assignment.scope.project.clone()].into_iter().collect(),
        PgWorkQueueStore::new(pg, VisibilityBoundary::Internal),
    )
    .map_err(|error| error.to_string())?;
    let path = Path::new(SOCKET);
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.file_type().is_socket() {
            return Err("unexpected control socket path".into());
        }
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    let listener = UnixListener::bind(path).map_err(|e| e.to_string())?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (subscription_stop, subscription_stopped) = mpsc::channel();
    let subscription = std::thread::spawn(move || {
        forge_host::workspace_subscription::listen(&assignment, subscription_stopped, |ready| {
            if queue
                .workspace_pvc_claim_completed(&ready)
                .map_err(|error| error.to_string())?
            {
                Request::Turn
                    .send(SOCKET.as_ref())
                    .map_err(|error| error.to_string())
            } else {
                Ok(false)
            }
        })
    });
    let (stop, stopped) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = stop.try_send(());
    })
    .map_err(|_| "cannot install shutdown handler")?;
    let mut health = CoordinatorHealth::default();
    loop {
        match listener.accept() {
            Ok((client, _)) => {
                let _ = health.handle(client, &proxy);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.to_string()),
        }
        if stopped.recv_timeout(Duration::from_millis(250)) != Err(mpsc::RecvTimeoutError::Timeout)
        {
            drop(subscription_stop);
            drop(listener);
            subscription
                .join()
                .map_err(|_| "workspace subscriber panicked")?;
            return Ok(());
        }
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("forge-workspace-control: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_assignment() -> Assignment {
        Assignment {
            scope: SyncScope {
                owner: "mission-control".into(),
                project: "homelab".into(),
                agent: "agy".into(),
            },
            namespace: "cicd".into(),
            claim: "forge-agy-proxy-smoke-workspace".into(),
            branch: "feature/agy".into(),
        }
    }

    #[test]
    fn observer_slot_wires_pg_stage1_evidence_observer_and_rejects_wrong_role() {
        let valid_pg = PgConfig {
            host: "/database-socket".into(),
            user: "forge_agent".into(),
            ..PgConfig::new("mission-control")
        };
        assert!(build_workspace_proxy(valid_pg.clone(), sample_assignment()).is_ok());

        let mut wrong_role = valid_pg;
        wrong_role.user = "forge_coding_worker".into();
        let err = build_workspace_proxy(wrong_role, sample_assignment())
            .err()
            .expect("non-forge_agent role must be rejected");
        assert!(err.contains("forge_agent"), "unexpected error: {err}");
    }
}
