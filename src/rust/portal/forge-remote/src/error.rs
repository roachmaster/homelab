//! Bounded remote-node failure categories.

use std::error::Error;
use std::fmt;

/// Bounded categories, not credential-bearing native diagnostics. A timeout or
/// connection failure after sending can leave remote execution unknown. No retry
/// is performed, and request IDs are correlation rather than deduplication keys.
/// InvalidResponse and Limit can also follow an observation; absence of a boolean
/// flag on those categories is not proof that no remote work occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteError {
    InvalidRequest,
    InvalidResponse,
    Unauthenticated,
    Forbidden,
    WrongTarget,
    UnknownRoute,
    Limit,
    Unavailable,
    Deadline { may_have_executed: bool },
    Transport { may_have_executed: bool },
}
impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRequest => "invalid remote request",
            Self::InvalidResponse => "invalid remote response",
            Self::Unauthenticated => "peer authentication failed",
            Self::Forbidden => "operation forbidden",
            Self::WrongTarget => "wrong target node or incarnation",
            Self::UnknownRoute => "unregistered remote route",
            Self::Limit => "remote limit exceeded",
            Self::Unavailable => "node observation unavailable",
            Self::Deadline {
                may_have_executed: false,
            } => "deadline expired before dispatch",
            Self::Deadline {
                may_have_executed: true,
            } => "deadline expired; remote execution may have occurred",
            Self::Transport {
                may_have_executed: false,
            } => "transport failed before request send",
            Self::Transport {
                may_have_executed: true,
            } => "transport failed; remote execution may have occurred",
        })
    }
}
impl Error for RemoteError {}
