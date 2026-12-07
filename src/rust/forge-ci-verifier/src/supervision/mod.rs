//! Whole-run supervision boundary. Candidate data cannot extend a deadline or
//! rewrite a captured request.
//!
//! [`guard`] watches the monotonic deadline and cancellation file, freezes the
//! same-action request intent, and preserves or removes only recorded evidence.

mod guard;

#[cfg(test)]
mod tests;

pub(crate) use guard::{
    capture_intent, cleanup_recorded_temporary_in, preserve_abandoned, record_temporary,
    DeadlineGuard,
};
