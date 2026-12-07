//! Selects GPU session and wakeup bindings from the host's passfile.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use forge_work::worker::error::WorkerError;

use super::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::manager::DirectGpuStore;
use crate::publication_store_adapter::RetryingPublicationListener;

pub(crate) fn compose_gpu_store(config: PgConfig) -> DirectGpuStore {
    DirectGpuStore::with_clients(
        DatabaseSessionFactory::gpu(config.clone()),
        RetryingPublicationListener::for_gpu(config),
    )
}

pub(crate) fn gpu_passfile_config(path: &Path, port: u16) -> Result<PgConfig, WorkerError> {
    let meta = path
        .symlink_metadata()
        .map_err(|_| WorkerError::protocol("Invalid GPU passfile"))?;
    if !path.is_absolute() || !meta.is_file() || meta.mode() & 0o077 != 0 {
        return Err(WorkerError::protocol("Invalid GPU passfile permissions"));
    }
    let host = "127.0.0.1";
    let dbname = "forge_agent";
    let user = "forge_gpu_worker";
    let password = crate::worker_composition::passfile_password(path, host, port, dbname, user)
        .ok_or_else(|| WorkerError::protocol("No matching GPU passfile entry"))?;
    Ok(PgConfig {
        host: host.into(),
        port,
        dbname: dbname.into(),
        user: user.into(),
        password: Some(password),
        owner: "mission-control".into(),
        connect_timeout: Duration::from_secs(4),
        statement_timeout: Duration::from_secs(5),
    })
}
