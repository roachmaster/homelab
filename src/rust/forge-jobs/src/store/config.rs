use super::file_store::FileStore;
use crate::JobError;
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct StoreConfig {
    /// An existing private directory owned by the operator.
    pub directory: PathBuf,
    pub max_jobs: usize,
}

impl StoreConfig {
    pub(super) fn validate(&self) -> Result<(), JobError> {
        if self.directory.as_os_str().is_empty() || !(1..=4096).contains(&self.max_jobs) {
            return Err(JobError::InvalidConfiguration);
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct StoreFactory {
    config: StoreConfig,
    #[cfg(unix)]
    owner: Option<u32>,
}

impl Factory<FileStore> for StoreFactory {
    type Error = JobError;

    fn create(&self) -> Result<FileStore, JobError> {
        #[cfg(unix)]
        if let Some(owner) = self.owner {
            return FileStore::open_checked(self.config.clone(), |directory| {
                use cap_std::fs::MetadataExt;
                let metadata = directory
                    .dir_metadata()
                    .map_err(|_| JobError::StoreUnavailable)?;
                if metadata.uid() != owner || metadata.mode() & 0o077 != 0 {
                    return Err(JobError::PrivateDirectoryRequired);
                }
                Ok(())
            });
        }
        FileStore::open(self.config.clone())
    }
}

pub fn register_store(config: StoreConfig) -> Result<PreparedGroup<StoreFactory>, JobError> {
    prepare(StoreFactory {
        config,
        #[cfg(unix)]
        owner: None,
    })
}

/// Verify ownership and privacy on the same directory handle the store uses.
#[cfg(unix)]
pub fn register_private_store(
    config: StoreConfig,
    owner: u32,
) -> Result<PreparedGroup<StoreFactory>, JobError> {
    prepare(StoreFactory {
        config,
        owner: Some(owner),
    })
}

fn prepare(factory: StoreFactory) -> Result<PreparedGroup<StoreFactory>, JobError> {
    factory.config.validate()?;
    Ok(
        PreparedGroup::new("durable.jobs", &["durable.jobs.store"], &[], factory)
            .expect("fixed job store group"),
    )
}
