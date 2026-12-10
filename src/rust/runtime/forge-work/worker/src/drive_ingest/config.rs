//! Validated execution configuration for the Mac mini Google Drive packet pod executor.

use std::path::PathBuf;

pub const MAX_PACKET_FILE_BYTES: usize = 16 * 1024 * 1024;

/// Typed configuration controlling how the Mac mini pod verifies Drive artifacts, runs
/// candidate verification commands, commits changes, and pushes target git branches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveIngestExecutorConfig {
    pub worker_id: String,
    pub drive_mount_root: PathBuf,
    pub repo_mirror_dir: PathBuf,
    pub scratch_worktree_root: PathBuf,
    pub git_binary: String,
    pub git_remote: String,
    pub git_author_name: String,
    pub git_author_email: String,
    pub git_ssh_command: Option<String>,
    pub plan_commit_subdir: String,
    pub candidate_test_argv: Vec<String>,
    pub pull_request_verify_argv: Option<Vec<String>>,
    pub git_timeout_secs: u64,
    pub verify_timeout_secs: u64,
}

impl DriveIngestExecutorConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.worker_id.trim().is_empty()
            || self.worker_id.len() > 128
            || !self
                .worker_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err("worker_id must be 1..=128 ASCII identifier characters".into());
        }
        for (name, path) in [
            ("drive_mount_root", &self.drive_mount_root),
            ("repo_mirror_dir", &self.repo_mirror_dir),
            ("scratch_worktree_root", &self.scratch_worktree_root),
        ] {
            if path.as_os_str().is_empty() || !path.is_absolute() {
                return Err(format!("{name} must be a non-empty absolute path"));
            }
        }
        if self.drive_mount_root == self.scratch_worktree_root
            || self.repo_mirror_dir == self.scratch_worktree_root
        {
            return Err(
                "scratch_worktree_root must be isolated from drive_mount_root and repo_mirror_dir"
                    .into(),
            );
        }
        if self.git_binary.trim().is_empty() {
            return Err("git_binary must not be blank".into());
        }
        if self.git_remote.trim().is_empty()
            || self.git_remote.starts_with('-')
            || self.git_remote.len() > 64
        {
            return Err("git_remote must be a safe 1..=64 byte git remote alias".into());
        }
        if self.git_author_name.trim().is_empty() || self.git_author_email.trim().is_empty() {
            return Err("git_author_name and git_author_email must not be blank".into());
        }
        if let Some(ssh) = &self.git_ssh_command {
            if ssh.trim().is_empty() || ssh.chars().any(char::is_control) {
                return Err("git_ssh_command must be non-blank without control characters".into());
            }
        }
        if !valid_rel_subdir(&self.plan_commit_subdir) {
            return Err(
                "plan_commit_subdir must be a clean relative slash-delimited directory".into(),
            );
        }
        validate_argv("candidate_test_argv", &self.candidate_test_argv)?;
        if let Some(argv) = &self.pull_request_verify_argv {
            validate_argv("pull_request_verify_argv", argv)?;
        }
        if !(5..=3_600).contains(&self.git_timeout_secs) {
            return Err("git_timeout_secs must be between 5 and 3600 seconds".into());
        }
        if !(5..=14_400).contains(&self.verify_timeout_secs) {
            return Err("verify_timeout_secs must be between 5 and 14400 seconds".into());
        }
        Ok(())
    }
}

fn validate_argv(label: &str, argv: &[String]) -> Result<(), String> {
    if argv.is_empty() || argv.len() > 64 {
        return Err(format!("{label} must contain 1..=64 arguments"));
    }
    if argv[0].trim().is_empty() {
        return Err(format!("{label} executable must not be blank"));
    }
    if argv.iter().any(|arg| arg.contains('\0')) {
        return Err(format!("{label} arguments must not contain NUL bytes"));
    }
    Ok(())
}

fn valid_rel_subdir(subdir: &str) -> bool {
    !subdir.is_empty()
        && subdir.len() <= 128
        && !subdir.starts_with('/')
        && !subdir.ends_with('/')
        && !subdir.contains('\\')
        && subdir.split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}
