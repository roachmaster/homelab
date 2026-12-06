//! Non-mutating rejection envelopes that retain the unmodified registry.

use super::error::{RegistrationError, ValidationError};
use super::group::PreparedGroup;
use super::registry::Registry;
use std::{error::Error, fmt};

/// A non-mutating failed group commit. No factory/debug bound is required.
pub struct Rejected<G, F> {
    // Allocation happens only on failure; potentially large typed factory tuples
    // do not inflate every successful Result's stack representation.
    state: Box<RejectedState<G, F>>,
}

struct RejectedState<G, F> {
    original: Registry<G>,
    group: PreparedGroup<F>,
    reason: RegistrationError,
}

impl<G, F> Rejected<G, F> {
    pub(super) fn new(
        original: Registry<G>,
        group: PreparedGroup<F>,
        reason: RegistrationError,
    ) -> Self {
        Self {
            state: Box::new(RejectedState {
                original,
                group,
                reason,
            }),
        }
    }

    pub fn reason(&self) -> &RegistrationError {
        &self.state.reason
    }

    pub fn original(&self) -> &Registry<G> {
        &self.state.original
    }

    pub fn into_parts(self) -> (Registry<G>, PreparedGroup<F>, RegistrationError) {
        let state = *self.state;
        (state.original, state.group, state.reason)
    }
}

impl<G, F> fmt::Debug for Rejected<G, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.state.reason.fmt(f)
    }
}

impl<G, F> fmt::Display for Rejected<G, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.state.reason.fmt(f)
    }
}

impl<G, F> Error for Rejected<G, F> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.state.reason)
    }
}

/// Validation failure retains the complete unmodified pending registry.
pub struct FreezeRejected<G> {
    state: Box<FreezeRejectedState<G>>,
}

struct FreezeRejectedState<G> {
    original: Registry<G>,
    reason: ValidationError,
}

impl<G> FreezeRejected<G> {
    pub(super) fn new(original: Registry<G>, reason: ValidationError) -> Self {
        Self {
            state: Box::new(FreezeRejectedState { original, reason }),
        }
    }

    pub fn reason(&self) -> &ValidationError {
        &self.state.reason
    }

    pub fn original(&self) -> &Registry<G> {
        &self.state.original
    }

    pub fn into_parts(self) -> (Registry<G>, ValidationError) {
        let state = *self.state;
        (state.original, state.reason)
    }
}

impl<G> fmt::Debug for FreezeRejected<G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.state.reason.fmt(f)
    }
}

impl<G> fmt::Display for FreezeRejected<G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.state.reason.fmt(f)
    }
}

impl<G> Error for FreezeRejected<G> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.state.reason)
    }
}
