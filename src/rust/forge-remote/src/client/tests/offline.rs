//! Read-task preparation and reply identity checks, with a substituted client.

use super::super::{
    validate_reply, NodeCall, NodeCommand, NodeReply, ReadNodeInput, ReadNodeTask, NODE_INFO,
};
use crate::error::RemoteError;
use crate::node_info::NodeInfo;
use crate::now_unix_ms;
use crate::target::Target;
use forge_core::ingress::{Envelope, Header, Response, ResponseHeader, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use std::{cell::RefCell, rc::Rc};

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
struct FakeClient(Rc<RefCell<Vec<NodeCall>>>, Result<NodeInfo, RemoteError>);
impl IoClient for FakeClient {
    type Request = NodeCall;
    type Response = NodeReply;
    type Error = RemoteError;
    fn execute(&self, request: NodeCall) -> Result<NodeReply, RemoteError> {
        self.0.borrow_mut().push(request.clone());
        let response = Response {
            header: ResponseHeader::from(&request.request.header),
            payload: self.1.clone()?,
        };
        Ok(NodeReply {
            responder: request.target,
            response,
        })
    }
}
#[test]
fn task_builds_typed_call_and_substitutes_clients_without_io() {
    for result in [Ok(info()), Err(RemoteError::Unavailable)] {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let task = ReadNodeTask::new(FakeClient(calls.clone(), result.clone()));
        let request = call(NODE_INFO);
        let output = task.run(ReadNodeInput {
            target: request.target.clone(),
            request_id: "request-1".into(),
            correlation_id: Some("parent-1".into()),
            expires_unix_ms: request.expires_unix_ms,
        });
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(&calls.borrow()[0], &request);
        if let Err(error) = result {
            assert_eq!(output, Err(error));
        }
    }
}
#[test]
fn invalid_task_metadata_never_calls_client() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let task = ReadNodeTask::new(FakeClient(calls.clone(), Ok(info())));
    assert_eq!(
        task.run(ReadNodeInput {
            target: target(),
            request_id: "bad id".into(),
            correlation_id: None,
            expires_unix_ms: 1
        }),
        Err(RemoteError::InvalidRequest)
    );
    assert!(calls.borrow().is_empty());
}
#[test]
fn exact_reply_identity_header_and_projection_are_required() {
    let request = call(NODE_INFO);
    let reply = NodeReply {
        responder: target(),
        response: Response {
            header: ResponseHeader::from(&request.request.header),
            payload: info(),
        },
    };
    assert_eq!(validate_reply(&request, &reply), Ok(()));
    let mut wrong = reply.clone();
    wrong.responder = Target::new("node-a", "different-boot").unwrap();
    assert_eq!(
        validate_reply(&request, &wrong),
        Err(RemoteError::InvalidResponse)
    );
    let mut wrong = reply.clone();
    wrong.response.header = ResponseHeader::from(
        &Header::new(RouteKey::new(NODE_INFO, 1).unwrap(), "different-request").unwrap(),
    );
    assert_eq!(
        validate_reply(&request, &wrong),
        Err(RemoteError::InvalidResponse)
    );
    let mut wrong = reply;
    wrong.response.payload.node = "different-node".into();
    assert_eq!(
        validate_reply(&request, &wrong),
        Err(RemoteError::InvalidResponse)
    );
}
