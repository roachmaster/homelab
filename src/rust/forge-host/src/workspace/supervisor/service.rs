//! Stage the installed database and cluster ports and reconcile pending grants until shutdown.
use super::{
    api::{ApiReply, ApiRequest, ClusterApi},
    cluster::Cluster,
};
use forge_core::io_client::IoClient;
use forge_core::{bootstrap::Registry, provider::Factory, task::Task};
use forge_postgres::{
    boot::{register_workspace_supervisor, DatabaseSessionFactory},
    PgConfig,
};
use forge_work::worker::workspace_sync::GrantTurn;
use std::{
    fs::File,
    io::Read,
    sync::{mpsc, Arc},
    time::Duration,
};

pub(super) fn compose<
    A: IoClient<Request = ApiRequest, Response = ApiReply, Error = String> + Clone,
>(
    sessions: DatabaseSessionFactory,
    cluster: Cluster<A>,
) -> Result<impl Task<Input = (), Output = GrantTurn, Error = String>, String> {
    let task = Registry::new()
        .register(register_workspace_supervisor(sessions, cluster)?)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?
        .into_factories()
        .1
        .create()
        .unwrap();
    Ok(task)
}

fn installed_cluster() -> Result<Cluster<ClusterApi>, String> {
    if std::env::var("FORGE_ROLE").as_deref() != Ok("workspace-supervisor") {
        return Err("invalid workspace supervisor role".into());
    }
    let mut bytes = vec![];
    File::open("/etc/forge-workspace/job.json")
        .map_err(|_| "missing administrator Job template")?
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| "invalid Job template")?;
    if bytes.len() > 65536 {
        return Err("oversized Job template".into());
    }
    let cluster = Cluster {
        reports: "/run/forge-reports".into(),
        api: ClusterApi::installed()?,
        template: Arc::new(serde_json::from_slice(&bytes).map_err(|_| "invalid Job template")?),
    };
    Ok(cluster)
}
/// A server-side dry run checks all four writer policies using the installed supervisor identity.
pub fn check_admission() -> Result<(), String> {
    super::admission::qualify(&installed_cluster()?)
}
pub fn run() -> Result<(), String> {
    let cluster = installed_cluster()?;
    super::admission::qualify(&cluster)?;
    let sessions = DatabaseSessionFactory::new(PgConfig {
        host: "/database-socket".into(),
        user: "forge_workspace_supervisor".into(),
        ..PgConfig::new("mission-control")
    });
    let supervisor = compose(sessions, cluster)?;
    let (stop, stopped) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = stop.try_send(());
    })
    .map_err(|_| "cannot handle supervisor shutdown")?;
    let mut last = None;
    loop {
        let state = supervisor.run(());
        let description = match &state {
            Ok(r) => format!(
                "granted={} waiting={} refused={} recorded={} refused_agents={:?} new_stall_alerts={:?}",
                r.delivered, r.waiting, r.refused, r.recorded, r.refused_agents,r.new_stall_alerts
            ),
            Err(_) => "workspace grant store unavailable".into(),
        };
        if last.as_ref() != Some(&description) {
            eprintln!("{description}");
            last = Some(description);
        }
        if stopped.recv_timeout(Duration::from_secs(5)) != Err(mpsc::RecvTimeoutError::Timeout) {
            return Ok(());
        }
    }
}
