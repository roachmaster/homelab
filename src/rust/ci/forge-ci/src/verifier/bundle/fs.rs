//! Root-owned no-follow file and bounded subprocess helpers for verifier staging.

use forge_clients::process::{
    Config as ProcessConfig, EnvPolicy, ProcessError, ProcessRequest, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

const MAX_COMMAND_OUTPUT: usize = 4 * 1024 * 1024;

pub fn sha256_hex(raw: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw);
    format!("{:x}", hasher.finalize())
}

/// Read a private owned file without following symlinks: regular, single-link,
/// owned by `owner`, `mode & mode_mask == 0`, and `size <= maximum`.
pub fn read_owned(
    path: &Path,
    owner: u32,
    maximum: usize,
    mode_mask: u32,
) -> Result<Vec<u8>, String> {
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    let mut file = options
        .open(path)
        .map_err(|_| "Unsafe private CI configuration".to_string())?;
    let metadata = file
        .metadata()
        .map_err(|_| "Unsafe private CI configuration".to_string())?;
    if !metadata.is_file()
        || metadata.uid() != owner
        || metadata.mode() & mode_mask != 0
        || metadata.nlink() != 1
        || metadata.len() > maximum as u64
    {
        return Err("Unsafe private CI configuration".to_string());
    }
    let mut data = Vec::new();
    (&mut file)
        .take(maximum as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() > maximum {
        return Err("Oversized private CI configuration".to_string());
    }
    Ok(data)
}

/// Atomic file install with explicit owner, group, mode, and parent directory fsync.
pub fn install_file(
    path: &Path,
    content: &[u8],
    owner: u32,
    group: u32,
    mode: u32,
) -> Result<(), String> {
    if path.is_symlink() || (path.exists() && !path.is_file()) {
        return Err("Unexpected provisioned file type".to_string());
    }
    let temporary = path.with_file_name(format!(
        "{}.forge-new",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    let mut options = std::fs::OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .mode(mode);
    let mut file = options
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    let result = (|| -> Result<(), String> {
        file.write_all(content)
            .and_then(|_| file.sync_all())
            .map_err(|error| error.to_string())?;
        nix::unistd::fchown(
            &file,
            Some(nix::unistd::Uid::from_raw(owner)),
            Some(nix::unistd::Gid::from_raw(group)),
        )
        .map_err(|error| error.to_string())?;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))
            .map_err(|error| error.to_string())?;
        drop(file);
        std::fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        let dir = std::fs::File::open(path.parent().unwrap_or(Path::new("/")))
            .map_err(|error| error.to_string())?;
        dir.sync_all().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if temporary.exists() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Create or seal a directory with explicit owner, group, and mode without following symlinks.
pub fn directory(path: &Path, owner: u32, group: u32, mode: u32) -> Result<(), String> {
    if path.is_symlink() {
        return Err("Unexpected directory symlink".to_string());
    }
    if !path.exists() {
        std::fs::create_dir_all(path).map_err(|error| error.to_string())?;
    }
    let meta = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("Expected regular directory".to_string());
    }
    nix::unistd::chown(
        path,
        Some(nix::unistd::Uid::from_raw(owner)),
        Some(nix::unistd::Gid::from_raw(group)),
    )
    .map_err(|error| error.to_string())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| error.to_string())
}

/// Run a bounded subprocess through `forge_clients::process::SystemProcessClient`.
pub fn run_bounded(argv: &[String], timeout_seconds: u64) -> Result<String, String> {
    let program = argv.first().map(String::as_str).unwrap_or("");
    let req = ProcessRequest {
        argv: argv.to_vec(),
        cwd: None,
        env: EnvPolicy::InheritWith(BTreeMap::new()),
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Capture {
            max_stdout: Some(MAX_COMMAND_OUTPUT),
            max_stderr: Some(MAX_COMMAND_OUTPUT),
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(timeout_seconds.max(1))),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    };
    let client = SystemProcessClient::new(ProcessConfig::default());
    let resp = client.execute(req).map_err(|err| match err {
        ProcessError::TimedOut { .. } => format!("Command {program} timed out"),
        other => format!("{program}: {other}"),
    })?;
    if resp.stdout_truncated || resp.stderr_truncated {
        return Err("Command output exceeds limit".to_string());
    }
    if resp.status.success() {
        Ok(String::from_utf8_lossy(&resp.stdout).into_owned())
    } else {
        Err(format!(
            "Command {program} exited with {}: {}",
            resp.status,
            String::from_utf8_lossy(&resp.stderr)
                .chars()
                .take(512)
                .collect::<String>()
        ))
    }
}
