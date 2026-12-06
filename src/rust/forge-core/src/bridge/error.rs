//! Route registration and header-dispatch errors.

use crate::ingress::{AdmissionDenied, RouteKey};
use std::{error::Error, fmt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateRoute(pub RouteKey);

impl fmt::Display for DuplicateRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "duplicate route {}", self.0)
    }
}

impl Error for DuplicateRoute {}

#[derive(Debug, PartialEq, Eq)]
pub enum DispatchError<E> {
    /// Also used for an unregistered contract version of a known destination.
    UnknownRoute(RouteKey),
    Admission(AdmissionDenied),
    PayloadMismatch(RouteKey),
    Handler(E),
}

impl<E: fmt::Display> fmt::Display for DispatchError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRoute(route) => write!(f, "unregistered route {route}"),
            Self::Admission(error) => error.fmt(f),
            Self::PayloadMismatch(route) => write!(f, "payload variant does not match {route}"),
            Self::Handler(error) => write!(f, "handler failed: {error}"),
        }
    }
}

impl<E: Error + 'static> Error for DispatchError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Admission(error) => Some(error),
            Self::Handler(error) => Some(error),
            _ => None,
        }
    }
}
