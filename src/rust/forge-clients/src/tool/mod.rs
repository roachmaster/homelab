//! Shared bounded execution support types and helpers for tool command families
//! built over [`crate::process`].

mod modules;

pub use modules::types::{
    default_tool_teardown, BoundedText, DEFAULT_TOOL_GRACE_SECS, DEFAULT_TOOL_KILL_WAIT_SECS,
    DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};

#[cfg(any(
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "pg",
    feature = "systemd",
    feature = "ssh",
    feature = "rclone",
    feature = "trunk",
    feature = "python",
    feature = "rustc",
    feature = "ip",
    feature = "fifo",
    feature = "kill"
))]
pub(crate) use modules::types::{build_bounded_request, validate_program, validate_tool_bounds};

#[cfg(any(
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "pg",
    feature = "systemd",
    feature = "ssh",
    feature = "rclone",
    feature = "trunk",
    feature = "python",
    feature = "rustc",
    feature = "ip"
))]
pub(crate) use modules::types::validate_extra_args;

#[cfg(any(
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "pg",
    feature = "systemd",
    feature = "ssh",
    feature = "rclone",
    feature = "python",
    feature = "ip"
))]
pub(crate) use modules::types::validate_flag_safe_token;

#[cfg(any(
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "pg",
    feature = "ssh",
    feature = "rclone",
    feature = "trunk",
    feature = "python",
    feature = "rustc",
    feature = "fifo"
))]
pub(crate) use modules::types::validate_non_empty_path;

#[cfg(any(feature = "pg", feature = "ssh"))]
pub(crate) use modules::types::validate_non_empty_arg;
