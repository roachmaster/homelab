//! Target-bound destination: trusted admission, operation policy, and dispatch.
//!
//! A transport keeps this endpoint on its owning thread. Authentication stays
//! with the adapter; this module only admits an already verified subject.

use crate::client::{NodeCall, NodeCommand, NodeReply, CONTRACT_VERSION, NODE_INFO};
use crate::error::RemoteError;
use crate::node_info::{NodeInfo, NodeInfoSource, ReadNodeInfo};
use crate::target::{valid_token, Target};
use forge_core::bridge::{Bridge, DispatchError, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Header, RouteKey};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Trusted injected operation policy. Authentication alone grants no operation.
pub trait Authorize {
    fn allow(&self, subject: &str, target: &Target, header: &Header) -> bool;
}
impl<F: Fn(&str, &Target, &Header) -> bool> Authorize for F {
    fn allow(&self, subject: &str, target: &Target, header: &Header) -> bool {
        self(subject, target, header)
    }
}
struct Context {
    subject: String,
    target: Target,
    header: Header,
    deadline: Instant,
}
struct Admission<A>(A);
impl<A: Authorize> AdmissionPolicy<Context> for Admission<A> {
    fn admit(&self, header: &Header, context: &Context) -> Result<(), AdmissionDenied> {
        if header != &context.header
            || Instant::now() >= context.deadline
            || !self.0.allow(&context.subject, &context.target, header)
        {
            return Err(AdmissionDenied);
        }
        // Recheck after trusted policy code; it may have consumed the budget.
        if Instant::now() >= context.deadline {
            return Err(AdmissionDenied);
        }
        Ok(())
    }
}
/// Single-owner synchronous endpoint. Bridge closures remain non-Send/non-Sync;
/// a transport must keep this value on its owning thread. Trusted observation or
/// policy callbacks cannot be preempted and their panics are not caught.
pub struct Destination<'a, A> {
    target: Target,
    bridge: Bridge<'a, NodeCommand, Context, NodeInfo, RemoteError, Admission<A>>,
}
impl<'a, A: Authorize> Destination<'a, A> {
    pub fn new<C: NodeInfoSource + 'a>(target: Target, source: C, policy: A) -> Self {
        let mut routes = RegistryBuilder::new();
        routes
            .register(
                RouteKey::new(NODE_INFO, CONTRACT_VERSION).expect("static route"),
                NodeCommand::Info,
                move |_: NodeCommand, _: &Context| {
                    let info = source.execute(ReadNodeInfo)?;
                    info.validate()?;
                    Ok(info)
                },
            )
            .expect("one static route");
        Self {
            target,
            bridge: Bridge::new(routes.freeze(), Admission(policy)),
        }
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    /// `verified_subject` MUST originate at a trusted authenticated adapter, never
    /// a request-body/header claim. This method is a trusted in-process seam, not
    /// an authentication API or a network-facing principal constructor.
    pub fn dispatch_verified(
        &self,
        call: NodeCall,
        verified_subject: &str,
    ) -> Result<NodeReply, RemoteError> {
        self.dispatch(call, verified_subject, None)
    }
    /// Apply an additional host-local monotonic deadline (for example a bounded
    /// connection budget). It can shorten, never extend, the unchanged call expiry.
    pub fn dispatch_verified_before(
        &self,
        call: NodeCall,
        verified_subject: &str,
        local_deadline: Instant,
    ) -> Result<NodeReply, RemoteError> {
        self.dispatch(call, verified_subject, Some(local_deadline))
    }
    fn dispatch(
        &self,
        call: NodeCall,
        verified_subject: &str,
        local_deadline: Option<Instant>,
    ) -> Result<NodeReply, RemoteError> {
        if !valid_token(verified_subject) {
            return Err(RemoteError::Unauthenticated);
        }
        if call.target != self.target {
            return Err(RemoteError::WrongTarget);
        }
        let remaining = call
            .expires_unix_ms
            .checked_sub(now_unix_ms()?)
            .filter(|ms| *ms > 0)
            .ok_or(RemoteError::Deadline {
                may_have_executed: false,
            })?;
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(remaining))
            .ok_or(RemoteError::InvalidRequest)?;
        let deadline = local_deadline.map_or(deadline, |local| local.min(deadline));
        if Instant::now() >= deadline {
            return Err(RemoteError::Deadline {
                may_have_executed: false,
            });
        }
        let context = Context {
            subject: verified_subject.into(),
            target: call.target,
            header: call.request.header.clone(),
            deadline,
        };
        let response =
            self.bridge
                .dispatch(call.request, &context)
                .map_err(|error| match error {
                    DispatchError::UnknownRoute(_) => RemoteError::UnknownRoute,
                    DispatchError::Admission(_) => {
                        if Instant::now() >= context.deadline {
                            RemoteError::Deadline {
                                may_have_executed: false,
                            }
                        } else {
                            RemoteError::Forbidden
                        }
                    }
                    DispatchError::PayloadMismatch(_) => RemoteError::InvalidRequest,
                    DispatchError::Handler(error) => error,
                })?;
        if response.payload.node != self.target.node() {
            return Err(RemoteError::InvalidResponse);
        }
        if Instant::now() >= context.deadline {
            return Err(RemoteError::Deadline {
                may_have_executed: true,
            });
        }
        Ok(NodeReply {
            responder: self.target.clone(),
            response,
        })
    }
}
pub fn now_unix_ms() -> Result<u64, RemoteError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| d.as_millis().try_into().ok())
        .ok_or(RemoteError::Unavailable)
}

#[cfg(test)]
mod tests;
