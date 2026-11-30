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
    feature = "trunk",
    feature = "python"
))]
pub(crate) use modules::types::{
    build_bounded_request, validate_extra_args, validate_non_empty_path, validate_program,
    validate_tool_bounds,
};

#[cfg(any(
    feature = "cargo",
    feature = "make",
    feature = "nodejs",
    feature = "python"
))]
pub(crate) use modules::types::validate_flag_safe_token;
