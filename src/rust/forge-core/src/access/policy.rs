//! Explicit per-subject route grants and admission policy.

use super::boundary::{valid_subject, Context};
use super::error::GrantError;
use crate::ingress::{AdmissionDenied, AdmissionPolicy, Header, RouteKey};
use std::{collections::BTreeMap, time::Instant};

pub struct Grant {
    pub subject: String,
    pub route: RouteKey,
    pub discoverable: bool,
}

pub struct RoutePolicy {
    grants: BTreeMap<String, BTreeMap<RouteKey, bool>>,
}

impl RoutePolicy {
    pub fn new(grants: impl IntoIterator<Item = Grant>) -> Result<Self, GrantError> {
        let mut policy = Self {
            grants: BTreeMap::new(),
        };
        for grant in grants {
            if !valid_subject(&grant.subject) {
                return Err(GrantError::InvalidIdentity);
            }
            if policy
                .grants
                .entry(grant.subject)
                .or_default()
                .insert(grant.route, grant.discoverable)
                .is_some()
            {
                return Err(GrantError::DuplicateRoute);
            }
        }
        Ok(policy)
    }

    pub fn visible(&self, route: &RouteKey, context: &Context) -> bool {
        self.permission(route, context).copied().unwrap_or(false)
    }

    fn permission(&self, route: &RouteKey, context: &Context) -> Option<&bool> {
        if context.deadline() <= Instant::now() {
            return None;
        }
        self.grants.get(context.subject())?.get(route)
    }
}

impl AdmissionPolicy<Context> for RoutePolicy {
    fn admit(&self, header: &Header, context: &Context) -> Result<(), AdmissionDenied> {
        self.permission(header.route(), context)
            .map(|_| ())
            .ok_or(AdmissionDenied)
    }
}
