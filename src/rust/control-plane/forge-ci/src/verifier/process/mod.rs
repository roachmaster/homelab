//! Dedicated typed process boundary. Candidate commands run only through the
//! separately installed private root-only identity-drop helper.
//!
//! [`native`] owns process groups, cleared environments, bounded output,
//! cancellation, and the monotonic deadline. [`child`] is the distinct
//! root-only helper executable and is never a public launcher mode.

mod child;
mod native;

pub use child::private_child_main;
pub(crate) use native::{ChildSpec, ChildState, ChildStatus};
pub use native::{ExecutionRequest, ExecutionResult, NativeProcess, ProcessAuthority};
