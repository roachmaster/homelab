use super::config::StoreConfig;
use super::records::{Data, PENDING, REQUEST_LOCK_WAIT, SNAPSHOT, SNAPSHOT_LIMIT, STORE_VERSION};
use crate::jobs::check_token;
use crate::{JobError, State};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use std::{
    fs::TryLockError,
    io::{self, Read, Write},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct FileStore {
    directory: Dir,
    pub(super) max_jobs: usize,
}

impl FileStore {
    pub fn open(config: StoreConfig) -> Result<Self, JobError> {
        Self::open_checked(config, |_| Ok(()))
    }

    pub(super) fn open_checked(
        config: StoreConfig,
        check: impl FnOnce(&Dir) -> Result<(), JobError>,
    ) -> Result<Self, JobError> {
        config.validate()?;
        let directory = Dir::open_ambient_dir(config.directory, ambient_authority())
            .map_err(|_| JobError::StoreUnavailable)?;
        check(&directory)?;
        let store = Self {
            directory,
            max_jobs: config.max_jobs,
        };
        store.access(REQUEST_LOCK_WAIT, |_| Ok(((), false)))?;
        Ok(store)
    }

    pub(super) fn access<T>(
        &self,
        wait: Duration,
        apply: impl FnOnce(&mut Data) -> Result<(T, bool), JobError>,
    ) -> Result<T, JobError> {
        let options = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .clone();
        let read_write = OpenOptions::new().read(true).write(true).clone();
        let start = Instant::now();
        let lock = loop {
            match self.directory.open_with("jobs.lock", &options) {
                Ok(file) => break file.into_std(),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::AlreadyExists
                            | io::ErrorKind::NotFound
                            | io::ErrorKind::PermissionDenied
                    ) && start.elapsed() < wait =>
                {
                    if let Ok(file) = self.directory.open_with("jobs.lock", &read_write) {
                        break file.into_std();
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return Err(JobError::StoreUnavailable),
            }
        };
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if start.elapsed() < wait => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(TryLockError::WouldBlock) => return Err(JobError::StoreBusy),
                Err(_) => return Err(JobError::StoreUnavailable),
            }
        }
        let mut data = load(&self.directory)?;
        let (result, changed) = apply(&mut data)?;
        if changed {
            self.publish(&data)?;
        }
        Ok(result)
    }

    fn publish(&self, data: &Data) -> Result<(), JobError> {
        let encoded = serde_json::to_vec(data).map_err(|_| JobError::StoreUnavailable)?;
        if encoded.len() as u64 > SNAPSHOT_LIMIT {
            return Err(JobError::Capacity);
        }
        if let Err(error) = self.directory.remove_file(PENDING) {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(JobError::StoreUnavailable);
            }
        }
        let commit = || -> io::Result<()> {
            let mut file = self
                .directory
                .open_with(PENDING, OpenOptions::new().write(true).create_new(true))?;
            file.write_all(&encoded)?;
            file.sync_all()?;
            self.directory.rename(PENDING, &self.directory, SNAPSHOT)?;
            self.directory.open(".")?.sync_all()
        };
        commit().map_err(|_| JobError::StoreUnavailable)
    }
}

fn load(directory: &Dir) -> Result<Data, JobError> {
    let file = match directory.open(SNAPSHOT) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Data {
                version: STORE_VERSION,
                jobs: Vec::new(),
            });
        }
        Err(_) => return Err(JobError::StoreUnavailable),
    };
    let mut bytes = Vec::new();
    file.take(SNAPSHOT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| JobError::StoreUnavailable)?;
    if bytes.len() as u64 > SNAPSHOT_LIMIT {
        return Err(JobError::StoreUnavailable);
    }
    let data: Data = serde_json::from_slice(&bytes).map_err(|_| JobError::StoreUnavailable)?;
    if data.version != STORE_VERSION
        || data.jobs.len() > 4096
        || data.jobs.iter().enumerate().any(|(index, record)| {
            record.status.id.0 != index as u64 + 1
                || (record.lease_until.is_some() != (record.status.state == State::Running))
                || check_token(&record.owner.0).is_err()
                || check_token(&record.key).is_err()
                || record.work.validate().is_err()
        })
    {
        return Err(JobError::StoreUnavailable);
    }
    Ok(data)
}
