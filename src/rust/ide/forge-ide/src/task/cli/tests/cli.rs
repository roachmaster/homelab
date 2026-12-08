use super::super::{
    bridge::{bridge, Command, AST_GRAPH_ROUTE, HELP_ROUTE, ROUTE},
    parse::{parse, AstFormat, Invocation},
};
use crate::{
    ast_graph::AstGraphTask,
    io_client::{FsError, FsRequest, FsResponse},
    task::InspectTask,
};
use forge_core::{
    ingress::{Envelope, Header, RouteKey},
    io_client::IoClient,
};
use std::{cell::Cell, ffi::OsString, rc::Rc};

struct Fake(Rc<Cell<usize>>);

impl IoClient for Fake {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;
    fn execute(&self, _: FsRequest) -> Result<FsResponse, FsError> {
        self.0.set(self.0.get() + 1);
        Ok(FsResponse::Listed(vec![]))
    }
}

#[test]
fn rejected_requests_and_help_do_not_inspect() {
    let calls = Rc::new(Cell::new(0));
    let task = InspectTask::new(Fake(calls.clone()), Default::default(), vec![]).unwrap();
    let ast_task = AstGraphTask::new(Fake(calls.clone()), Default::default(), vec![]).unwrap();
    let app = bridge(Some(task), Some(ast_task)).unwrap();
    for (route, version, command, allowed) in [
        (ROUTE, 1, Command::Inspect, false),
        (ROUTE, 1, Command::Help, true),
        (ROUTE, 2, Command::Inspect, true),
        (AST_GRAPH_ROUTE, 1, Command::AstGraph, false),
        (AST_GRAPH_ROUTE, 1, Command::Inspect, true),
        ("missing", 1, Command::Inspect, true),
    ] {
        let h = Header::new(RouteKey::new(route, version).unwrap(), "test").unwrap();
        assert!(app.dispatch(Envelope::new(h, command), &allowed).is_err());
    }
    let h = Header::new(RouteKey::new(HELP_ROUTE, 1).unwrap(), "help").unwrap();
    assert!(app.dispatch(Envelope::new(h, Command::Help), &true).is_ok());
    assert_eq!(calls.get(), 0);
    let h = Header::new(RouteKey::new(ROUTE, 1).unwrap(), "ok").unwrap();
    assert!(app
        .dispatch(Envelope::new(h, Command::Inspect), &true)
        .is_ok());
    assert_eq!(calls.get(), 1);
    let h = Header::new(RouteKey::new(AST_GRAPH_ROUTE, 1).unwrap(), "ok-ast").unwrap();
    assert!(app
        .dispatch(Envelope::new(h, Command::AstGraph), &true)
        .is_ok());
    assert_eq!(calls.get(), 2);
}

#[test]
fn grammar_is_small_and_bounded() {
    assert!(parse(["inspect", "x", "--bad"].map(Into::into)).is_err());
    assert!(parse(["inspect"].map(Into::into)).is_err());
    assert!(parse(["ast-graph"].map(Into::into)).is_err());
    assert!(matches!(
        parse(["inspect", "--help"].map(Into::into)),
        Ok(Invocation::Help)
    ));
    assert!(matches!(
        parse(["ast-graph", "--help"].map(Into::into)),
        Ok(Invocation::Help)
    ));
    assert!(matches!(
        parse(["ast-graph", "."].map(Into::into)),
        Ok(Invocation::AstGraph {
            format: AstFormat::Yaml,
            ..
        })
    ));
    assert!(matches!(
        parse(["ast-graph", "--format", "json", "."].map(Into::into)),
        Ok(Invocation::AstGraph {
            format: AstFormat::Json,
            ..
        })
    ));
    assert!(matches!(
        parse(["ast-graph", ".", "--format", "json"].map(Into::into)),
        Ok(Invocation::AstGraph {
            format: AstFormat::Json,
            ..
        })
    ));
    assert!(parse(["ast-graph", "--format", "xml", "."].map(Into::into)).is_err());
    assert!(parse(std::iter::repeat(OsString::from("x"))).is_err());
    assert!(parse([OsString::from("x".repeat(65537))]).is_err());
}
