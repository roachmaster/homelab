use super::error::AssemblyError;
use crate::{
    ast_graph::AstGraphLimits,
    io_client::WRITE_JOURNAL,
    task::{InspectError, Limits},
};
use std::{
    ffi::OsString,
    fmt,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdeConfig {
    Native {
        root: PathBuf,
        limits: Limits,
        excluded_names: Vec<OsString>,
    },
}

impl IdeConfig {
    pub fn project(root: PathBuf) -> Self {
        Self::Native {
            root,
            limits: Limits::default(),
            excluded_names: vec![".git".into(), "target".into(), WRITE_JOURNAL.into()],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AstGraphConfig {
    Native {
        root: PathBuf,
        limits: AstGraphLimits,
        excluded_names: Vec<OsString>,
    },
}

impl AstGraphConfig {
    pub fn project(root: PathBuf) -> Self {
        Self::Native {
            root,
            limits: AstGraphLimits::default(),
            excluded_names: vec![
                ".git".into(),
                "target".into(),
                "node_modules".into(),
                WRITE_JOURNAL.into(),
            ],
        }
    }
}

/// Logical catalog key, never a path or an authenticated identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectAlias(String);

impl ProjectAlias {
    pub fn new(value: impl Into<String>) -> Result<Self, AssemblyError> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 128
            || value == "."
            || value == ".."
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(AssemblyError::Configuration(InspectError::Configuration(
                "project alias must be a bounded logical token, not a path",
            )));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProjectAlias {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(all(unix, feature = "managed-writes"))]
#[derive(Clone, Debug)]
pub struct ManagedWriterConfig {
    pub root: PathBuf,
}

pub(super) fn validate_root(root: &Path) -> Result<(), AssemblyError> {
    if !root.is_absolute()
        || root
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(AssemblyError::Configuration(InspectError::Configuration(
            "root must be absolute without parent traversal",
        )));
    }
    Ok(())
}
