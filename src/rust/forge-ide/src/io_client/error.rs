//! Native filesystem adapter error contract.

use std::{
    error::Error,
    fmt, io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum FsError {
    InvalidPath(PathBuf),
    InvalidLimit {
        name: &'static str,
    },
    LimitExceeded {
        name: &'static str,
        limit: usize,
    },
    Symlink(PathBuf),
    WrongKind {
        path: PathBuf,
        expected: &'static str,
    },
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(path) => write!(f, "invalid filesystem path {path:?}"),
            Self::InvalidLimit { name } => write!(f, "invalid {name} limit"),
            Self::LimitExceeded { name, limit } => write!(f, "{name} limit exceeded ({limit})"),
            Self::Symlink(path) => write!(f, "symlink access is not allowed: {path:?}"),
            Self::WrongKind { path, expected } => write!(f, "expected {expected}: {path:?}"),
            Self::Io {
                operation,
                path,
                source,
            } => write!(f, "{operation} failed at {path:?}: {source}"),
        }
    }
}

impl Error for FsError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub(super) fn io_error(operation: &'static str, path: &Path, source: io::Error) -> FsError {
    FsError::Io {
        operation,
        path: path.into(),
        source,
    }
}
