use std::fmt;

/// The crate's single error type: domain rejections (status + stable code, mirroring Python's Rejected), missing objects, and adapter failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkError {
    Rejected { status: u16, code: String },
    NotFound { what: String },
    Store { message: String },
}

impl WorkError {
    /// Creates a new `WorkError` with a rejected status and code.
    pub fn rejected(status: u16, code: impl Into<String>) -> WorkError {
        WorkError::Rejected {
            status,
            code: code.into(),
        }
    }

    /// Creates a new `WorkError` indicating a missing object.
    pub fn not_found(what: impl Into<String>) -> WorkError {
        WorkError::NotFound { what: what.into() }
    }

    /// Creates a new `WorkError` for adapter failures.
    pub fn store(message: impl Into<String>) -> WorkError {
        WorkError::Store {
            message: message.into(),
        }
    }
}

impl fmt::Display for WorkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorkError::Rejected { status, code } => write!(f, "rejected {}: {}", status, code),
            WorkError::NotFound { what } => write!(f, "not found: {}", what),
            WorkError::Store { message } => write!(f, "store failure: {}", message),
        }
    }
}

impl std::error::Error for WorkError {}

#[cfg(test)]
#[path = "work_error_test.rs"]
mod tests;
