//! Select the controller credential and connect the registered cluster I/O to its durable grant store.
use crate::{boot::DatabaseSessionFactory, dao::workspace_pod_grants::PgWriterGrants};
use forge_core::{bootstrap::PreparedGroup, provider::Factory};
use forge_work::worker::workspace_sync::WorkspaceGrantTask;

pub struct GrantFactory<K> {
    sessions: DatabaseSessionFactory,
    cluster: K,
}
impl<K: Clone> Factory<WorkspaceGrantTask<PgWriterGrants, K>> for GrantFactory<K> {
    type Error = std::convert::Infallible;
    fn create(&self) -> Result<WorkspaceGrantTask<PgWriterGrants, K>, Self::Error> {
        Ok(WorkspaceGrantTask {
            store: PgWriterGrants(self.sessions.clone()),
            cluster: self.cluster.clone(),
        })
    }
}
pub fn register_workspace_supervisor<K>(
    sessions: DatabaseSessionFactory,
    cluster: K,
) -> Result<PreparedGroup<GrantFactory<K>>, String> {
    let cfg = sessions.config();
    cfg.validate().map_err(|e| e.to_string())?;
    if cfg.owner != "mission-control"
        || cfg.user != "forge_workspace_supervisor"
        || cfg.dbname != "forge_agent"
    {
        return Err("workspace supervisor requires its dedicated database identity".into());
    }
    PreparedGroup::new(
        "forge.pg.workspace_supervisor",
        &["workspace-supervisor"],
        &[],
        GrantFactory { sessions, cluster },
    )
    .map_err(|e| e.to_string())
}
