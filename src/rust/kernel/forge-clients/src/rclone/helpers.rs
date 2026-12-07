//! Domain location type and shared argument builders for `rclone`.

use super::{RcloneCommonOptions, RcloneTargetOptions, RcloneTransferOptions};
use crate::process::ProcessError;
use crate::tool::{validate_extra_args, validate_flag_safe_token, validate_non_empty_path};
use std::path::PathBuf;

/// Typed source/destination location for `rclone` operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RcloneLocation {
    Local(PathBuf),
    Remote { remote: String, path: String },
}

impl RcloneLocation {
    pub fn remote(remote: impl Into<String>, path: impl Into<String>) -> Self {
        Self::Remote {
            remote: remote.into(),
            path: path.into(),
        }
    }
}

fn render_location(field: &str, location: &RcloneLocation) -> Result<String, ProcessError> {
    match location {
        RcloneLocation::Local(path) => {
            validate_non_empty_path(field, path)?;
            Ok(path.to_string_lossy().into_owned())
        }
        RcloneLocation::Remote { remote, path } => {
            validate_flag_safe_token(field, remote)?;
            if remote.contains(':') {
                return Err(ProcessError::InvalidRequest(format!(
                    "{field} remote name must not contain ':'"
                )));
            }
            if path.contains('\0') {
                return Err(ProcessError::InvalidRequest(format!(
                    "{field} remote path must not contain NUL bytes"
                )));
            }
            let mut rendered = String::with_capacity(remote.len() + 1 + path.len());
            rendered.push_str(remote);
            rendered.push(':');
            rendered.push_str(path);
            Ok(rendered)
        }
    }
}

fn validate_and_push_common(
    argv: &mut Vec<String>,
    common: &RcloneCommonOptions,
) -> Result<(), ProcessError> {
    if let Some(cfg) = &common.config_path {
        validate_non_empty_path("rclone.config_path", cfg)?;
    }
    if let Some(root_id) = &common.drive_root_folder_id {
        validate_flag_safe_token("rclone.drive_root_folder_id", root_id)?;
    }
    validate_extra_args("rclone.extra_args", &common.extra_args)?;

    if let Some(cfg) = &common.config_path {
        argv.push("--config".to_string());
        argv.push(cfg.to_string_lossy().into_owned());
    }
    if let Some(root_id) = &common.drive_root_folder_id {
        argv.push("--drive-root-folder-id".to_string());
        argv.push(root_id.clone());
    }
    if common.dry_run {
        argv.push("--dry-run".to_string());
    }
    Ok(())
}

pub(crate) fn push_transfer_args(
    argv: &mut Vec<String>,
    options: &RcloneTransferOptions,
) -> Result<(), ProcessError> {
    let source = render_location("rclone.source", &options.source)?;
    let destination = render_location("rclone.destination", &options.destination)?;
    validate_and_push_common(argv, &options.common)?;
    argv.push(source);
    argv.push(destination);
    argv.extend(options.common.extra_args.iter().cloned());
    Ok(())
}

pub(crate) fn push_target_args(
    argv: &mut Vec<String>,
    options: &RcloneTargetOptions,
) -> Result<(), ProcessError> {
    let target = render_location("rclone.target", &options.target)?;
    validate_and_push_common(argv, &options.common)?;
    argv.push(target);
    argv.extend(options.common.extra_args.iter().cloned());
    Ok(())
}
