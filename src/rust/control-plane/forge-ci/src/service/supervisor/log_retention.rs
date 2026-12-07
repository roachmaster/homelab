use crate::service::config::ServiceConfig;
use forge_clients::fs::{FsError, FsOps, FsRequest, FsResponse};
use std::cmp::Reverse;

pub(crate) fn prune_run_logs(fs: &dyn FsOps, config: &ServiceConfig) -> Result<(), FsError> {
    let directory = config.state_dir.join("runs");
    if fs.execute(FsRequest::IsSymlink(directory.clone()))? == FsResponse::Bool(true) {
        return Err(FsError::Configuration(
            "run log directory is a symlink".into(),
        ));
    }
    if !fs.is_dir(directory.clone())? {
        return Ok(());
    }
    let mut numbers: Vec<u64> = fs
        .list_dir(directory.clone())?
        .into_iter()
        .filter_map(|name| {
            let number = name.strip_prefix("run-")?.strip_suffix(".log")?;
            let run = number.parse::<u64>().ok()?;
            (run != 0 && run.to_string() == number).then_some(run)
        })
        .collect();
    numbers.sort_unstable_by_key(|run| Reverse(*run));

    let mut remaining_bytes = config.max_retained_log_bytes;
    let mut remaining_logs = config.max_retained_logs;
    for run in numbers {
        let path = directory.join(format!("run-{run}.log"));
        if fs.execute(FsRequest::IsSymlink(path.clone()))? == FsResponse::Bool(true)
            || !fs.is_file(path.clone())?
        {
            continue;
        }
        let FsResponse::Len(bytes) = fs.execute(FsRequest::FileLen(path.clone()))? else {
            return Err(FsError::Io("file length response missing".into()));
        };
        if remaining_logs > 0 && bytes <= remaining_bytes {
            remaining_bytes -= bytes;
            remaining_logs -= 1;
        } else {
            fs.execute(FsRequest::RemoveFile(path))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_clients::fs::{FsService, MemoryFsClient};
    use std::path::{Path, PathBuf};

    #[test]
    fn prunes_only_numbered_logs_and_preserves_the_newest_within_both_limits() {
        let memory = MemoryFsClient::new();
        let fs = FsService::from_io(memory.clone());
        let mut config = ServiceConfig::default_for_state_dir("/state", "test-retention-token");
        config.max_retained_log_bytes = 6;
        config.max_retained_logs = 2;
        for (name, size) in [
            ("run-1.log", 1),
            ("run-2.log", 0),
            ("run-3.log", 5),
            ("run-9.log", 2),
            ("run-10.log", 3),
            ("run-000.log", 12),
            ("other.log", 12),
        ] {
            memory.seed_file(Path::new("/state/runs").join(name), vec![b'x'; size]);
        }
        memory.seed_dir("/state/runs/run-8.log");
        memory.seed_file("/state/ledger.json", b"ledger");
        memory.seed_root_owned_file("/state/results/action.json", b"receipt");
        prune_run_logs(&fs, &config).unwrap();
        prune_run_logs(&fs, &config).unwrap();
        assert_eq!(
            fs.list_dir(PathBuf::from("/state/runs")).unwrap(),
            [
                "other.log",
                "run-000.log",
                "run-10.log",
                "run-8.log",
                "run-9.log"
            ]
        );
        assert_eq!(
            fs.read_bytes("/state/ledger.json".into()).unwrap(),
            b"ledger"
        );
        assert_eq!(
            fs.read_bytes("/state/results/action.json".into()).unwrap(),
            b"receipt"
        );
    }
}
