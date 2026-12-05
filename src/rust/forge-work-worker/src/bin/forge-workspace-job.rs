//! A checkout Job consumes a projected, lease-bound controller order. This
//! process has no database credentials, release rights, or publication token.
use forge_clients::{
    boot::{FsCoreMode, GitConfig, ProcessCoreMode},
    fs::FsConfig,
    git::GitPolicy,
    process::boot::Config,
    register, FacadeConfig,
};
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_work_worker::workspace_sync::{
    Assignment, CheckoutError, Repair, SyncAttempt, WorkspaceCheckout,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env,
    fs::File,
    io::{Read, Write},
    process::ExitCode,
};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    assignment: Assignment,
    kind: String,
    main: String,
    lease: Uuid,
    repair: Option<Repair>,
}
fn run() -> Result<Value, String> {
    let mut bytes = vec![];
    File::open("/run/forge-job/order.json")
        .map_err(|_| "missing workspace order")?
        .take(16385)
        .read_to_end(&mut bytes)
        .map_err(|_| "unreadable workspace order")?;
    if bytes.len() > 16384 {
        return Err("oversized workspace order".into());
    }
    let order: Order = serde_json::from_slice(&bytes).map_err(|_| "invalid workspace order")?;
    order.assignment.validate()?;
    let assigned = &order.assignment;
    if !matches!(
        assigned.scope.agent.as_str(),
        "grok" | "codex" | "agy" | "muse"
    ) || env::var("FORGE_ROLE").as_deref() != Ok("workspace-job")
        || env::var("FORGE_AGENT").as_deref() != Ok(assigned.scope.agent.as_str())
        || env::var("FORGE_JOB_LEASE")
            .ok()
            .and_then(|v| v.parse().ok())
            != Some(order.lease)
        || order.lease.is_nil()
        || assigned.namespace != "cicd"
        || assigned.scope.owner != "mission-control"
        || assigned.scope.project != "homelab"
        || assigned.claim != format!("forge-{}-proxy-smoke-workspace", assigned.scope.agent)
    {
        return Err("order does not match the assigned writer".into());
    }
    let config = FacadeConfig::empty()
        .with_process(ProcessCoreMode::production(Config::default()))
        .with_git(GitConfig::production(
            Config::default(),
            GitPolicy::default(),
        ))
        .with_fs(FsCoreMode::production(FsConfig::default()));
    let facade = Registry::new()
        .register(register(config).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?
        .into_factories()
        .1
        .create()
        .map_err(|e| e.to_string())?;
    let checkout = WorkspaceCheckout::new(
        facade.git().map_err(|e| e.to_string())?,
        facade.fs().map_err(|e| e.to_string())?,
        "/workspace/homelab".into(),
        "https://github.com/roachmaster/homelab.git".into(),
        assigned.clone(),
    )
    .map_err(|_| "invalid checkout configuration")?;
    let mut attempt = SyncAttempt {
        scope: assigned.scope.clone(),
        lease: order.lease,
        main_revision: order.main,
    };
    let operation = env::var("FORGE_JOB_ACTION").map_err(|_| "missing workspace Job action")?;
    let result = match (order.kind.as_str(), operation.as_str(), order.repair) {
        ("Sync", "prepare", None) => checkout
            .prepare(attempt)
            .map(|checkout| json!({"status":"prepared","checkout":checkout})),
        ("Repair", "continue" | "abort", Some(repair))
            if repair.stage.job_action() == Some(operation.as_str())
                && repair.conflict.main_revision == attempt.main_revision
                && !repair.task_id.is_nil() =>
        {
            attempt.lease = repair.task_id;
            if operation == "continue" {
                checkout
                    .resume(attempt)
                    .map(|checkout| json!({"status":"prepared","checkout":checkout}))
            } else {
                checkout
                    .abort_repair(&attempt)
                    .map(|checkpoint| json!({"status":"aborted","checkpoint":checkpoint}))
            }
        }
        _ => return Err("workspace Job operation differs from its order".into()),
    };
    match result {
        Ok(value) => Ok(value),
        Err(CheckoutError::Conflict(conflict)) => {
            Ok(json!({"status":"conflict","conflict":conflict}))
        }
        Err(CheckoutError::RemoteChanged { observed }) => {
            Ok(json!({"status":"remote_changed","observed":observed}))
        }
        Err(CheckoutError::Operational(_)) => {
            Ok(json!({"status":"retry","reason":"workspace Git operation failed"}))
        }
        Err(CheckoutError::Uncertain(_)) => {
            Err("workspace process cleanup or observation is uncertain".into())
        }
    }
}
fn main() -> ExitCode {
    let result = run().and_then(|outcome| {
        let bytes = serde_json::to_vec(&outcome).map_err(|_| "invalid workspace outcome")?;
        if bytes.len() > 4096 {
            return Err("workspace outcome exceeds termination message capacity".into());
        }
        File::options()
            .write(true)
            .open("/dev/termination-log")
            .and_then(|mut f| f.write_all(&bytes))
            .map_err(|_| "cannot persist workspace outcome".into())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("forge-workspace-job: {e}");
            ExitCode::FAILURE
        }
    }
}
