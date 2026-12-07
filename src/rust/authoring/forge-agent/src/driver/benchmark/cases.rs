//! Fixture cases: YAML load and on-disk reference check.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde::Deserialize;

use crate::driver::command_policy::{execute, parse_command, CommandError, ExecuteError};

#[derive(Debug, Clone, Deserialize)]
pub struct Case {
    pub id: String,
    pub task: String,
    pub files: BTreeMap<String, String>,
    pub reference: String,
    pub stdout: String,
}

pub fn load_cases(path: &Path) -> Result<Vec<Case>, String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_yaml_ng::from_str(&text).map_err(|error| error.to_string())
}

fn valid_name(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    !chars.is_empty()
        && chars.len() <= 64
        && chars[0].is_ascii_alphanumeric()
        && chars
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub fn check_fixtures(
    cases: &[Case],
    directory: &Path,
    identity: (u32, u32),
) -> Result<(), String> {
    let mut names = Vec::new();
    for case in cases {
        if names.contains(&case.id) || !valid_name(&case.id) {
            return Err(format!("Invalid or duplicate case ID {:?}", case.id));
        }
        names.push(case.id.clone());
        let fixture = directory.join(&case.id);
        std::fs::create_dir(&fixture).map_err(|error| error.to_string())?;
        std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| error.to_string())?;
        for (filename, content) in &case.files {
            if !valid_name(filename) {
                return Err(format!("Invalid fixture name {filename:?}"));
            }
            let path = fixture.join(filename);
            std::fs::write(&path, content).map_err(|error| error.to_string())?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444))
                .map_err(|error| error.to_string())?;
        }
        let file_names: Vec<String> = case.files.keys().cloned().collect();
        let reference =
            parse_command(&case.reference, &file_names).map_err(|error: CommandError| error.0)?;
        let (status, stdout, stderr) = execute(&reference, &fixture, identity.0, identity.1)
            .map_err(|error| match error {
                ExecuteError::Timeout => "Reference command timed out".to_string(),
                ExecuteError::Io(error) => error.to_string(),
            })?;
        if status != 0 || stdout != case.stdout {
            return Err(format!(
                "Reference failed for {:?}: {status}, {stdout:?}, {stderr:?}",
                case.id
            ));
        }
    }
    Ok(())
}
