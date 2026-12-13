//! Component driver and a virtual disk behind the production project ports.

use super::super::{AgentCommand, AgentReply, AgentRequest, Projects, Service, Sources};
use crate::config::Grant;
use forge_core::{
    ingress::{Envelope, Header, RouteKey},
    io_client::IoClient,
    provider::Singleton,
};
use forge_ide::{
    assembly::ProjectAlias,
    io_client::{EntryKind, FsEntry, FsError, FsRequest, FsResponse},
    model::{Entry, FileContent, Name},
    remote::IDE_INSPECT,
    remote_source::{SourceSelection, IDE_SOURCE},
    source::{digest, SourceTask, MAX_SOURCE_BYTES},
    task::{InspectTask, Limits},
};
use forge_remote::{now_unix_ms, NodeInfo, ReadNodeInfo, RemoteError, Target};
use forge_scene::bdd::{ensure, verify, Steps};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

const FEATURE: &str =
    include_str!("../../../../forge-scene/features/forge_source_agent_component.feature");
const FILE: &str = "notes.txt";
const TEXT: &[u8] = b"inspected fixture text\n";

#[derive(Clone, Copy)]
enum Fixture {
    Bytes(&'static [u8]),
    Missing,
    Oversize,
}

#[derive(Clone)]
struct VirtualDisk {
    fixture: Fixture,
    operations: Rc<RefCell<Vec<FsRequest>>>,
}

impl IoClient for VirtualDisk {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;

    fn execute(&self, request: FsRequest) -> Result<FsResponse, FsError> {
        self.operations.borrow_mut().push(request.clone());
        match request {
            FsRequest::List { path, max_entries }
                if path.as_os_str().is_empty() && max_entries > 0 =>
            {
                let entries = match self.fixture {
                    Fixture::Bytes(bytes) => vec![FsEntry {
                        name: FILE.into(),
                        kind: EntryKind::File,
                        size_bytes: bytes.len() as u64,
                    }],
                    Fixture::Missing | Fixture::Oversize => Vec::new(),
                };
                Ok(FsResponse::Listed(entries))
            }
            FsRequest::Read { path, max_bytes } if path.as_os_str() == FILE => match self.fixture {
                Fixture::Bytes(bytes) if bytes.len() <= max_bytes => {
                    Ok(FsResponse::Read(bytes.to_vec()))
                }
                Fixture::Bytes(_) | Fixture::Oversize => Err(FsError::LimitExceeded {
                    name: "file bytes",
                    limit: max_bytes,
                }),
                Fixture::Missing => Err(FsError::Io {
                    operation: "read",
                    path,
                    source: io::ErrorKind::NotFound.into(),
                }),
            },
            FsRequest::List { path, .. } | FsRequest::Read { path, .. } => {
                Err(FsError::InvalidPath(path))
            }
        }
    }
}

struct UnusedNode;
impl IoClient for UnusedNode {
    type Request = ReadNodeInfo;
    type Response = NodeInfo;
    type Error = RemoteError;
    fn execute(&self, _: ReadNodeInfo) -> Result<NodeInfo, RemoteError> {
        panic!("source component scenarios do not request node information")
    }
}

struct Driver {
    service: Service,
    target: Target,
}

impl Driver {
    fn new(disk: VirtualDisk) -> Self {
        let project = ProjectAlias::new("workspace").unwrap();
        let target = Target::new("node", "instance").unwrap();
        let grants = BTreeMap::from([(
            "portal".into(),
            Grant {
                projects: BTreeSet::from([project.clone()]),
                write_projects: BTreeSet::new(),
                node_info: false,
            },
        )]);
        let projects = Projects(BTreeMap::from([(
            project.clone(),
            Singleton::new(InspectTask::new(disk.clone(), Limits::default(), Vec::new()).unwrap()),
        )]));
        let sources = Sources(BTreeMap::from([(
            project,
            Singleton::new(SourceTask::new(disk, Vec::new())),
        )]));
        Self {
            service: Service::new_with_source(
                target.clone(),
                UnusedNode,
                projects,
                sources,
                grants,
            )
            .unwrap(),
            target,
        }
    }

    fn dispatch(
        &self,
        route: &str,
        command: AgentCommand,
        expired: bool,
    ) -> Result<AgentReply, RemoteError> {
        let now = now_unix_ms().unwrap();
        let call = AgentRequest {
            target: self.target.clone(),
            request: Envelope::new(
                Header::new(RouteKey::new(route, 1).unwrap(), "request").unwrap(),
                command,
            ),
            expires: if expired { now } else { now + 4000 },
        };
        self.service
            .dispatch_inner(call, "portal", Instant::now() + Duration::from_secs(4))
    }

    fn inspect(&self, project: &str) -> Result<AgentReply, RemoteError> {
        self.dispatch(
            IDE_INSPECT,
            AgentCommand::Inspect(ProjectAlias::new(project).unwrap()),
            false,
        )
    }

    fn read(
        &self,
        project: &str,
        sha256: [u8; 32],
        expired: bool,
    ) -> Result<AgentReply, RemoteError> {
        self.read_selection(project, sha256, expired, vec![Name::Utf8(FILE.into())])
    }

    fn read_selection(
        &self,
        project: &str,
        sha256: [u8; 32],
        expired: bool,
        path: Vec<Name>,
    ) -> Result<AgentReply, RemoteError> {
        self.dispatch(
            IDE_SOURCE,
            AgentCommand::Source(SourceSelection {
                project: ProjectAlias::new(project).unwrap(),
                path,
                sha256,
            }),
            expired,
        )
    }
}

struct World {
    driver: Driver,
    operations: Rc<RefCell<Vec<FsRequest>>>,
    sha256: [u8; 32],
    reply: Option<Result<AgentReply, RemoteError>>,
}

impl Default for World {
    fn default() -> Self {
        Self::new(Fixture::Bytes(TEXT), TEXT)
    }
}

impl World {
    fn new(fixture: Fixture, inspected: &[u8]) -> Self {
        let operations = Rc::new(RefCell::new(Vec::new()));
        let driver = Driver::new(VirtualDisk {
            fixture,
            operations: Rc::clone(&operations),
        });
        Self {
            driver,
            operations,
            sha256: digest(inspected),
            reply: None,
        }
    }

    fn seed(&mut self, fixture: Fixture, inspected: &[u8]) -> Result<(), String> {
        *self = Self::new(fixture, inspected);
        Ok(())
    }

    fn bounded_read(&self) -> bool {
        self.operations.borrow().as_slice()
            == [FsRequest::Read {
                path: PathBuf::from(FILE),
                max_bytes: MAX_SOURCE_BYTES,
            }]
    }
}

#[test]
fn source_agent_component_scenarios_over_virtual_disk() {
    let steps = Steps::<World>::new()
        .given("the source agent can inspect an authorized project on the virtual disk", |_, _| Ok(()))
        .given("the source agent can read the seeded file for the inspected revision", |_, _| Ok(()))
        .given("the source agent can encounter changed bytes for an inspected file", |world, _| {
            world.seed(Fixture::Bytes(b"changed"), TEXT)
        })
        .given("the source agent can encounter a missing file on the virtual disk", |world, _| {
            world.seed(Fixture::Missing, TEXT)
        })
        .given("the source agent can encounter a file that exceeds the disk read bound", |world, _| {
            world.seed(Fixture::Oversize, TEXT)
        })
        .given("the source agent can encounter binary bytes that match the inspected digest", |world, _| {
            let binary = b"contains\0binary";
            world.seed(Fixture::Bytes(binary), binary)
        })
        .when("the driver requests inspection of the granted project", |world, _| {
            world.reply = Some(world.driver.inspect("workspace")); Ok(())
        })
        .when("the driver requests inspection of an ungranted project", |world, _| {
            world.reply = Some(world.driver.inspect("private")); Ok(())
        })
        .when("the driver requests the seeded file", |world, _| {
            world.reply = Some(world.driver.read("workspace", world.sha256, false)); Ok(())
        })
        .when("the driver requests source from an ungranted project", |world, _| {
            world.reply = Some(world.driver.read("private", world.sha256, false)); Ok(())
        })
        .when("the driver submits a source selection without a file entry", |world, _| {
            world.reply = Some(world.driver.read_selection("workspace", world.sha256, false, Vec::new()));
            Ok(())
        })
        .when("the driver submits the read with an expired deadline", |world, _| {
            world.reply = Some(world.driver.read("workspace", world.sha256, true)); Ok(())
        })
        .then("the report lists the seeded file and the disk records one listing and one read", |world, _| {
            let Some(Ok(AgentReply::Inspect(reply))) = &world.reply else { return Err("expected inspection report".into()); };
            let report = &reply.response.payload;
            let Entry::Directory { children } = &report.tree.detail else { return Err("expected directory root".into()); };
            ensure(report.complete && report.files == 1
                && matches!(children.as_slice(), [file] if file.name == Name::Utf8(FILE.into())
                    && matches!(&file.detail, Entry::File { content: FileContent::Text { sha256, .. }, .. } if *sha256 == world.sha256))
                && matches!(world.operations.borrow().as_slice(),
                    [FsRequest::List { path: root, .. }, FsRequest::Read { path: file, .. }]
                    if root.as_os_str().is_empty() && file.as_os_str() == FILE),
                "wrong inspected file, digest, or disk effects")
        })
        .then("the agent denies the operation and the disk records no effects", |world, _| {
            ensure(matches!(world.reply, Some(Err(RemoteError::Forbidden))) && world.operations.borrow().is_empty(), "an ungranted project reached the disk")
        })
        .then("the document contains the inspected text and the disk records one bounded read", |world, _| {
            ensure(matches!(&world.reply, Some(Ok(AgentReply::Source(reply))) if reply.response.payload.text.as_bytes() == TEXT
                && reply.response.payload.sha256 == world.sha256) && world.bounded_read(), "incorrect document or read effect")
        })
        .then("the agent rejects the changed document after one bounded read", |world, _| {
            ensure(matches!(world.reply, Some(Err(RemoteError::InvalidResponse))) && world.bounded_read(), "changed source was accepted")
        })
        .then("the agent rejects the selection before any disk operation", |world, _| {
            ensure(matches!(world.reply, Some(Err(RemoteError::InvalidRequest)))
                && world.operations.borrow().is_empty(), "invalid selection reached the disk")
        })
        .then("the agent reports expiry before any disk operation", |world, _| {
            ensure(matches!(world.reply, Some(Err(RemoteError::Deadline { may_have_executed: false })))
                && world.operations.borrow().is_empty(), "expired source read reached the disk")
        })
        .then("the agent reports unavailable after one bounded read", |world, _| {
            ensure(matches!(world.reply, Some(Err(RemoteError::Unavailable))) && world.bounded_read(), "unavailable source did not produce the expected result")
        })
        .then("the agent reports a limit failure after one bounded read", |world, _| {
            ensure(matches!(world.reply, Some(Err(RemoteError::Limit))) && world.bounded_read(), "read did not preserve the filesystem limit")
        });
    assert_eq!(verify(FEATURE, &steps).unwrap().scenarios, 10);
}
