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
    feature = "kill",
    feature = "gh",
    feature = "procps",
    feature = "ss",
    feature = "gpg",
    feature = "apt",
    feature = "uname"
))]
pub(crate) use modules::types::{build_bounded_request, validate_program, validate_tool_bounds};

#[cfg(feature = "gh")]
pub(crate) use modules::types::build_bounded_request_with_stdin;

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
    feature = "gh",
    feature = "procps",
    feature = "ss",
    feature = "gpg",
    feature = "apt"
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
    feature = "ip",
    feature = "gh",
    feature = "apt"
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
    feature = "fifo",
    feature = "gpg"
))]
pub(crate) use modules::types::validate_non_empty_path;

#[cfg(any(
    feature = "pg",
    feature = "ssh",
    feature = "gh",
    feature = "procps",
    feature = "ss",
    feature = "apt"
))]
pub(crate) use modules::types::validate_non_empty_arg;

#[cfg(feature = "fifo")]
pub(crate) use modules::types::format_octal_mode;

#[cfg(feature = "make")]
pub(crate) use modules::types::validate_kv_assignment;
