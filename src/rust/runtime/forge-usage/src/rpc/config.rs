//! Typed metadata process configuration.

use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct MetadataProcessConfig {
    pub binary: PathBuf,
    pub home: PathBuf,
    pub code_home: Option<PathBuf>,
    pub run_uid: Option<u32>,
    pub run_gid: Option<u32>,
    pub timeout_seconds: f64,
}

fn check_path(path: &Path) -> Result<(), String> {
    let Some(text) = path.to_str() else {
        return Err("Metadata process paths must be absolute".to_string());
    };
    if !path.is_absolute() || text.chars().any(|c| (c as u32) < 32) {
        return Err("Metadata process paths must be absolute".to_string());
    }
    Ok(())
}

impl MetadataProcessConfig {
    pub fn new(
        binary: PathBuf,
        home: PathBuf,
        code_home: Option<PathBuf>,
        run_uid: Option<u32>,
        run_gid: Option<u32>,
        timeout_seconds: f64,
    ) -> Result<MetadataProcessConfig, String> {
        check_path(&binary)?;
        check_path(&home)?;
        if let Some(code_home) = &code_home {
            check_path(code_home)?;
        }
        match (run_uid, run_gid) {
            (None, None) => {}
            (Some(uid), Some(gid)) if uid > 0 && gid > 0 => {}
            _ => return Err("Metadata UID/GID must select a non-root account together".to_string()),
        }
        if !timeout_seconds.is_finite() || !(1.0..=30.0).contains(&timeout_seconds) {
            return Err("Invalid metadata timeout".to_string());
        }
        Ok(MetadataProcessConfig {
            binary,
            home,
            code_home,
            run_uid,
            run_gid,
            timeout_seconds,
        })
    }

    /// The scrubbed environment: no API keys, DB credentials, Bearer [REDACTED]|    /// tokens, proxy settings or provider/base-URL overrides are
    /// inherited from the parent worker.
    pub fn environment(&self) -> Vec<(String, String)> {
        let mut result = vec![
            ("HOME".to_string(), self.home.to_string_lossy().into_owned()),
            (
                "PATH".to_string(),
                "/usr/local/bin:/usr/bin:/bin".to_string(),
            ),
            ("LANG".to_string(), "C.UTF-8".to_string()),
            ("LC_ALL".to_string(), "C.UTF-8".to_string()),
            ("RUST_LOG".to_string(), "error".to_string()),
        ];
        if let Some(code_home) = &self.code_home {
            result.push((
                "CODEX_HOME".to_string(),
                code_home.to_string_lossy().into_owned(),
            ));
        }
        result
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs_f64(self.timeout_seconds)
    }
}
