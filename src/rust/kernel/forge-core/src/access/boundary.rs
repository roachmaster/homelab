//! Evidence verification, authenticated boundary, and issued authority context.

use super::error::AuthenticationError;
use std::time::{Duration, Instant};

/// Trusted facts produced by a configured verifier after it validates evidence.
pub struct IdentityFacts {
    pub subject: String,
    pub valid_until: Instant,
}

pub trait Verifier<Evidence> {
    type Error;

    fn verify(&self, evidence: Evidence) -> Result<IdentityFacts, Self::Error>;
}

pub struct AuthenticatedBoundary<V> {
    verifier: V,
    max_call: Duration,
}

/// Authority issued by the boundary. Callers can inspect it but cannot mint it.
pub struct Context {
    subject: String,
    deadline: Instant,
}

impl Context {
    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }
}

impl<V> AuthenticatedBoundary<V> {
    pub fn new(verifier: V, max_call: Duration) -> Self {
        Self { verifier, max_call }
    }

    pub fn authenticate<Evidence>(
        &self,
        evidence: Evidence,
        requested_budget: Duration,
    ) -> Result<Context, AuthenticationError<V::Error>>
    where
        V: Verifier<Evidence>,
    {
        let now = Instant::now();
        let verification = self
            .verifier
            .verify(evidence)
            .map_err(AuthenticationError::Verification)?;
        if !valid_subject(&verification.subject) {
            return Err(AuthenticationError::InvalidIdentity);
        }
        let deadline = now
            .checked_add(requested_budget.min(self.max_call))
            .ok_or(AuthenticationError::Expired)?
            .min(verification.valid_until);
        if deadline <= Instant::now() {
            return Err(AuthenticationError::Expired);
        }
        Ok(Context {
            subject: verification.subject,
            deadline,
        })
    }
}

pub(super) fn valid_subject(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}
