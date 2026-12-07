use super::super::service::{AgentCommand, AgentReply, AgentRequest, NoSources, Service};
use crate::config::Grant;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_ide::assembly::ProjectAlias;
use forge_ide::managed_edit::{
    ManagedCommand, ManagedResponse, ManagedWriteRequest, IDE_MANAGED_WRITE,
};
use forge_ide::model::{Entry, Name, ProjectReport, TreeNode};
use forge_ide::remote::IDE_INSPECT;
use forge_ide::remote_source::{SourceSelection, IDE_SOURCE};
use forge_ide::source::SourceDocument;
use forge_remote::{now_unix_ms, NodeInfo, ReadNodeInfo, RemoteError, Target, NODE_INFO};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::{Duration, Instant},
};
struct Nodes(Rc<Cell<usize>>);
impl IoClient for Nodes {
    type Request = ReadNodeInfo;
    type Response = NodeInfo;
    type Error = RemoteError;
    fn execute(&self, _: ReadNodeInfo) -> Result<NodeInfo, RemoteError> {
        self.0.set(self.0.get() + 1);
        Ok(NodeInfo {
            node: "node".into(),
            target_os: "test".into(),
            target_arch: "test".into(),
        })
    }
}
struct Projects(Rc<Cell<usize>>);
impl IoClient for Projects {
    type Request = ProjectAlias;
    type Response = ProjectReport;
    type Error = RemoteError;
    fn execute(&self, _: ProjectAlias) -> Result<ProjectReport, RemoteError> {
        self.0.set(self.0.get() + 1);
        Ok(ProjectReport {
            format_version: 1,
            complete: true,
            entries: 1,
            files: 0,
            bytes_read: 0,
            tree: TreeNode {
                name: Name::Utf8(".".into()),
                detail: Entry::Directory { children: vec![] },
            },
        })
    }
}
fn call(route: &str, payload: AgentCommand) -> AgentRequest {
    AgentRequest {
        target: Target::new("node", "run").unwrap(),
        request: Envelope::new(
            Header::new(RouteKey::new(route, 1).unwrap(), "test").unwrap(),
            payload,
        ),
        expires: now_unix_ms().unwrap() + 1000,
    }
}
#[test]
fn direct_gate_and_resource_policy_precede_effects() {
    let n = Rc::new(Cell::new(0));
    let p = Rc::new(Cell::new(0));
    let mut grants = BTreeMap::new();
    grants.insert(
        "reader".into(),
        Grant {
            node_info: true,
            projects: BTreeSet::from([ProjectAlias::new("good").unwrap()]),
            write_projects: Default::default(),
        },
    );
    let service = Service::new(
        Target::new("node", "run").unwrap(),
        Nodes(n.clone()),
        Projects(p.clone()),
        grants,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    assert!(matches!(
        service.dispatch_inner(
            call(
                NODE_INFO,
                AgentCommand::Inspect(ProjectAlias::new("good").unwrap())
            ),
            "reader",
            deadline
        ),
        Err(RemoteError::InvalidRequest)
    ));
    assert!(matches!(
        service.dispatch_inner(
            call(
                IDE_INSPECT,
                AgentCommand::Inspect(ProjectAlias::new("denied").unwrap())
            ),
            "reader",
            deadline
        ),
        Err(RemoteError::Forbidden)
    ));
    assert!(matches!(
        service.dispatch_inner(call(NODE_INFO, AgentCommand::NodeInfo), "forged", deadline),
        Err(RemoteError::Forbidden)
    ));
    assert!(matches!(
        service.dispatch_inner(call("unknown", AgentCommand::NodeInfo), "reader", deadline),
        Err(RemoteError::UnknownRoute)
    ));
    assert_eq!((n.get(), p.get()), (0, 0));
    service
        .dispatch_inner(
            call(
                IDE_INSPECT,
                AgentCommand::Inspect(ProjectAlias::new("good").unwrap()),
            ),
            "reader",
            deadline,
        )
        .unwrap();
    assert_eq!((n.get(), p.get()), (0, 1));
}
struct Sources(Rc<Cell<usize>>);
impl IoClient for Sources {
    type Request = SourceSelection;
    type Response = SourceDocument;
    type Error = RemoteError;
    fn execute(&self, selection: SourceSelection) -> Result<SourceDocument, RemoteError> {
        self.0.set(self.0.get() + 1);
        Ok(SourceDocument {
            text: "ok".into(),
            sha256: selection.sha256,
        })
    }
}
#[test]
fn source_admission_rejects_wrong_subject_project_variant_and_target_before_io() {
    let reads = Rc::new(Cell::new(0));
    let grants = BTreeMap::from([(
        "reader".into(),
        Grant {
            node_info: false,
            projects: BTreeSet::from([ProjectAlias::new("good").unwrap()]),
            write_projects: Default::default(),
        },
    )]);
    let service = Service::new_with_source(
        Target::new("node", "run").unwrap(),
        Nodes(Rc::new(Cell::new(0))),
        Projects(Rc::new(Cell::new(0))),
        Sources(Rc::clone(&reads)),
        grants,
    )
    .unwrap();
    let selection = |project: &str| SourceSelection {
        project: ProjectAlias::new(project).unwrap(),
        path: vec![Name::Utf8("file".into())],
        sha256: forge_ide::source::digest(b"ok"),
    };
    let deadline = Instant::now() + Duration::from_secs(1);
    for (subject, project) in [("forged", "good"), ("reader", "denied")] {
        assert!(matches!(
            service.dispatch_inner(
                call(IDE_SOURCE, AgentCommand::Source(selection(project))),
                subject,
                deadline
            ),
            Err(RemoteError::Forbidden)
        ));
    }
    assert!(matches!(
        service.dispatch_inner(
            call(
                IDE_SOURCE,
                AgentCommand::Inspect(ProjectAlias::new("good").unwrap())
            ),
            "reader",
            deadline
        ),
        Err(RemoteError::InvalidRequest)
    ));
    let mut wrong = call(IDE_SOURCE, AgentCommand::Source(selection("good")));
    wrong.target = Target::new("wrong", "run").unwrap();
    assert!(matches!(
        service.dispatch_inner(wrong, "reader", deadline),
        Err(RemoteError::WrongTarget)
    ));
    assert_eq!(reads.get(), 0);
    service
        .dispatch_inner(
            call(IDE_SOURCE, AgentCommand::Source(selection("good"))),
            "reader",
            deadline,
        )
        .unwrap();
    assert_eq!(reads.get(), 1);
}

#[test]
fn managed_write_requires_both_project_grants_before_invoking_writer() {
    let good = ProjectAlias::new("good").unwrap();
    let grants = BTreeMap::from([
        (
            "reader".into(),
            Grant {
                node_info: false,
                projects: BTreeSet::from([good.clone()]),
                write_projects: BTreeSet::new(),
            },
        ),
        (
            "writer".into(),
            Grant {
                node_info: false,
                projects: BTreeSet::from([good.clone()]),
                write_projects: BTreeSet::from([good]),
            },
        ),
    ]);
    let calls = Rc::new(Cell::new(0));
    let writer_calls = Rc::clone(&calls);
    let service = Service::new_with_write(
        Target::new("node", "run").unwrap(),
        Nodes(Rc::new(Cell::new(0))),
        Projects(Rc::new(Cell::new(0))),
        NoSources,
        move |_| {
            writer_calls.set(writer_calls.get() + 1);
            Ok(ManagedResponse::Status { receipt: None })
        },
        grants,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let request = |project: &str| {
        call(
            IDE_MANAGED_WRITE,
            AgentCommand::Write(ManagedWriteRequest {
                project: project.into(),
                command: ManagedCommand::Status {
                    owner: "session".into(),
                    operation: "operation".into(),
                },
            }),
        )
    };
    for (subject, project) in [("reader", "good"), ("writer", "other"), ("unknown", "good")] {
        assert!(matches!(
            service.dispatch_inner(request(project), subject, deadline),
            Err(RemoteError::Forbidden)
        ));
    }
    assert_eq!(calls.get(), 0);
    assert!(matches!(
        service.dispatch_inner(request("good"), "writer", deadline),
        Ok(AgentReply::Write(_))
    ));
    assert_eq!(calls.get(), 1);
}
