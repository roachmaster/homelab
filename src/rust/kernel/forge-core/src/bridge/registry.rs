//! Construction-only route builder and frozen route membership registry.

use super::error::DuplicateRoute;
use crate::ingress::{Payload, RouteKey};
use std::collections::{btree_map::Entry, BTreeMap};

pub(super) type Handler<'a, P, C, R, E> = Box<dyn Fn(P, &C) -> Result<R, E> + 'a>;

pub(super) struct Binding<'a, P: Payload, C, R, E> {
    pub(super) expected: P::Kind,
    pub(super) handler: Handler<'a, P, C, R, E>,
}

/// A local construction-only builder. Failure never replaces an existing binding.
pub struct RegistryBuilder<'a, P: Payload, C, R, E> {
    bindings: BTreeMap<RouteKey, Binding<'a, P, C, R, E>>,
}

impl<P: Payload, C, R, E> Default for RegistryBuilder<'_, P, C, R, E> {
    fn default() -> Self {
        Self {
            bindings: BTreeMap::new(),
        }
    }
}

impl<'a, P: Payload, C, R, E> RegistryBuilder<'a, P, C, R, E> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<F>(
        &mut self,
        route: RouteKey,
        expected: P::Kind,
        handler: F,
    ) -> Result<(), DuplicateRoute>
    where
        F: Fn(P, &C) -> Result<R, E> + 'a,
    {
        match self.bindings.entry(route) {
            Entry::Occupied(entry) => Err(DuplicateRoute(entry.key().clone())),
            Entry::Vacant(entry) => {
                entry.insert(Binding {
                    expected,
                    handler: Box::new(handler),
                });
                Ok(())
            }
        }
    }

    /// Consumes the mutable builder. This freezes route membership only: it is
    /// not dependency graph validation, resource startup or a DI container.
    pub fn freeze(self) -> Registry<'a, P, C, R, E> {
        Registry {
            bindings: self.bindings,
        }
    }
}

/// Frozen membership. There is deliberately no public handler lookup/dispatch API.
pub struct Registry<'a, P: Payload, C, R, E> {
    bindings: BTreeMap<RouteKey, Binding<'a, P, C, R, E>>,
}

impl<'a, P: Payload, C, R, E> Registry<'a, P, C, R, E> {
    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    pub(super) fn get(&self, route: &RouteKey) -> Option<&Binding<'a, P, C, R, E>> {
        self.bindings.get(route)
    }
}
