//! Admission, dispatch, and observation timing, with an injected source.

use super::super::{now_unix_ms, Destination};
use crate::client::{NodeCall, NodeCommand, NodeReply, NODE_INFO};
use crate::error::RemoteError;
use crate::node_info::{NodeInfo, ReadNodeInfo};
use crate::target::Target;
use forge_core::ingress::{Envelope, Header, ResponseHeader, RouteKey};
use forge_core::io_client::IoClient;
use std::{cell::Cell, rc::Rc, time::Duration};

fn target() -> Target {
    Target::new("node-a", "boot-1").unwrap()
}
fn call(route: &str) -> NodeCall {
    NodeCall {
        target: target(),
        request: Envelope::new(
            Header::new(RouteKey::new(route, 1).unwrap(), "request-1")
                .unwrap()
                .with_correlation_id("parent-1")
                .unwrap(),
            NodeCommand::Info,
        ),
        expires_unix_ms: now_unix_ms().unwrap() + 5_000,
    }
}
fn info() -> NodeInfo {
    NodeInfo {
        node: "node-a".into(),
        target_os: "test".into(),
        target_arch: "fixture".into(),
    }
}
struct Source(Rc<Cell<usize>>, Result<NodeInfo, RemoteError>);
impl IoClient for Source {
    type Request = ReadNodeInfo;
    type Response = NodeInfo;
    type Error = RemoteError;
    fn execute(&self, _: ReadNodeInfo) -> Result<NodeInfo, RemoteError> {
        self.0.set(self.0.get() + 1);
        self.1.clone()
    }
}
#[test]
fn destination_preserves_header_and_uses_injected_source() {
    let calls = Rc::new(Cell::new(0));
    let destination = Destination::new(
        target(),
        Source(calls.clone(), Ok(info())),
        |subject: &str, _: &Target, _: &Header| subject == "reader",
    );
    let request = call(NODE_INFO);
    let header = ResponseHeader::from(&request.request.header);
    let reply = destination.dispatch_verified(request, "reader").unwrap();
    assert_eq!(reply.responder, target());
    assert_eq!(reply.response.header, header);
    assert_eq!(reply.response.payload, info());
    assert_eq!(calls.get(), 1);
}
#[test]
fn auth_route_target_and_expiry_fail_before_observation() {
    let calls = Rc::new(Cell::new(0));
    let destination = Destination::new(
        target(),
        Source(calls.clone(), Ok(info())),
        |subject: &str, _: &Target, _: &Header| subject == "reader",
    );
    assert_eq!(
        destination.dispatch_verified(call(NODE_INFO), "other"),
        Err(RemoteError::Forbidden)
    );
    assert_eq!(
        destination.dispatch_verified(call(NODE_INFO), ""),
        Err(RemoteError::Unauthenticated)
    );
    assert_eq!(
        destination.dispatch_verified(call("node.status"), "reader"),
        Err(RemoteError::UnknownRoute)
    );
    let mut request = call(NODE_INFO);
    request.target = Target::new("other", "boot-1").unwrap();
    assert_eq!(
        destination.dispatch_verified(request, "reader"),
        Err(RemoteError::WrongTarget)
    );
    let mut request = call(NODE_INFO);
    request.expires_unix_ms = 0;
    assert_eq!(
        destination.dispatch_verified(request, "reader"),
        Err(RemoteError::Deadline {
            may_have_executed: false
        })
    );
    assert_eq!(calls.get(), 0);
}
#[test]
fn expiry_is_rechecked_after_policy_callback() {
    let calls = Rc::new(Cell::new(0));
    let destination = Destination::new(
        target(),
        Source(calls.clone(), Ok(info())),
        |_: &str, _: &Target, _: &Header| {
            std::thread::sleep(Duration::from_millis(30));
            true
        },
    );
    let mut request = call(NODE_INFO);
    request.expires_unix_ms = now_unix_ms().unwrap() + 10;
    assert_eq!(
        destination.dispatch_verified(request, "reader"),
        Err(RemoteError::Deadline {
            may_have_executed: false
        })
    );
    assert_eq!(calls.get(), 0);
}
#[test]
fn source_failure_and_invalid_or_wrong_node_projection_are_not_success() {
    for expected in [
        Err(RemoteError::Unavailable),
        Ok(NodeInfo {
            node: "other".into(),
            ..info()
        }),
        Ok(NodeInfo {
            target_os: "".into(),
            ..info()
        }),
    ] {
        let calls = Rc::new(Cell::new(0));
        let destination = Destination::new(
            target(),
            Source(calls.clone(), expected.clone()),
            |_: &str, _: &Target, _: &Header| true,
        );
        let error = destination
            .dispatch_verified(call(NODE_INFO), "reader")
            .unwrap_err();
        assert_eq!(
            error,
            expected.err().unwrap_or(RemoteError::InvalidResponse)
        );
        assert_eq!(calls.get(), 1);
    }
}
struct SlowSource;
impl IoClient for SlowSource {
    type Request = ReadNodeInfo;
    type Response = NodeInfo;
    type Error = RemoteError;
    fn execute(&self, _: ReadNodeInfo) -> Result<NodeInfo, RemoteError> {
        std::thread::sleep(Duration::from_millis(80));
        Ok(info())
    }
}
#[test]
fn completed_observation_after_expiry_has_unknown_to_caller_outcome() {
    let destination =
        Destination::new(target(), SlowSource, |_: &str, _: &Target, _: &Header| true);
    let mut request = call(NODE_INFO);
    request.expires_unix_ms = now_unix_ms().unwrap() + 50;
    assert_eq!(
        destination.dispatch_verified(request, "reader"),
        Err(RemoteError::Deadline {
            may_have_executed: true
        })
    );
}
#[test]
fn local_connection_budget_can_shorten_but_not_extend_call_deadline() {
    let calls = Rc::new(Cell::new(0));
    let destination = Destination::new(
        target(),
        Source(calls.clone(), Ok(info())),
        |_: &str, _: &Target, _: &Header| {
            std::thread::sleep(Duration::from_millis(30));
            true
        },
    );
    assert_eq!(
        destination.dispatch_verified_before(
            call(NODE_INFO),
            "reader",
            std::time::Instant::now() + Duration::from_millis(10)
        ),
        Err(RemoteError::Deadline {
            may_have_executed: false
        })
    );
    assert_eq!(calls.get(), 0);
    let mut expired = call(NODE_INFO);
    expired.expires_unix_ms = 0;
    assert_eq!(
        destination.dispatch_verified_before(
            expired,
            "reader",
            std::time::Instant::now() + Duration::from_secs(5)
        ),
        Err(RemoteError::Deadline {
            may_have_executed: false
        })
    );
}

#[test]
fn repeated_dispatches_produce_identical_replies() {
    fn run_once() -> NodeReply {
        let calls = Rc::new(Cell::new(0));
        let destination = Destination::new(
            target(),
            Source(calls.clone(), Ok(info())),
            |subject: &str, _: &Target, _: &Header| subject == "reader",
        );
        let reply = destination
            .dispatch_verified(call(NODE_INFO), "reader")
            .unwrap();
        assert_eq!(calls.get(), 1);
        reply
    }
    let first = run_once();
    let second = run_once();
    assert_eq!(first, second);
    assert_eq!(first.responder, target());
    assert_eq!(first.response.payload, info());
}

#[test]
fn sequential_dispatches_invoke_the_source_once_each() {
    let calls = Rc::new(Cell::new(0));
    let destination = Destination::new(
        target(),
        Source(calls.clone(), Ok(info())),
        |subject: &str, _: &Target, _: &Header| subject == "reader",
    );
    let first = destination
        .dispatch_verified(call(NODE_INFO), "reader")
        .unwrap();
    let second = destination
        .dispatch_verified(call(NODE_INFO), "reader")
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(calls.get(), 2);
}
