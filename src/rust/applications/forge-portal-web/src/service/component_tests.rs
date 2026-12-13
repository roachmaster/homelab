//! Drive the production Portal controller without constructing the HTTP host.

use super::{
    controller::Controller,
    dispatch::{Command, Context, Rejection, Reply},
    inspection::InspectionPort,
    state::{source_selections, AcceptedSources},
};
use crate::{
    protocol::{
        FailureKind, Outcome, PreparedInspection, PreparedSource, RequestToken, SourceOutcome,
        UiEvent,
    },
    HostConfig, HostLimits, NodeConfig, SessionAuth,
};
use forge_core::ingress::{Header, Response, RouteKey};
use forge_ide::{
    model::{Entry, FileContent, Name, ProjectReport, TreeNode},
    remote::{InspectReply, RemoteInspectInput},
    remote_source::{RemoteSourceInput, SourceReply, SourceSelection},
    source::{digest, SourceDocument},
};
use forge_remote::{now_unix_ms, RemoteError, Target};
use forge_remote_https::{ClientConfig, Credentials, Limits};
use forge_scene::bdd::{ensure, verify, Steps};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

const FEATURE: &str = include_str!(
    "../../../../authoring/forge-scene/features/forge_portal_source_component.feature"
);
const TEXT: &str = "fixture source text\n";

#[derive(Default)]
struct Harness {
    inspections: RefCell<Vec<RemoteInspectInput>>,
    reads: RefCell<Vec<RemoteSourceInput>>,
    source: SourceFixture,
}

#[derive(Default)]
enum SourceFixture {
    #[default]
    Valid,
    Corrupt,
    Unavailable,
}

fn report() -> ProjectReport {
    ProjectReport {
        format_version: 1,
        complete: true,
        entries: 2,
        files: 1,
        bytes_read: TEXT.len(),
        tree: TreeNode {
            name: Name::Utf8(".".into()),
            detail: Entry::Directory {
                children: vec![TreeNode {
                    name: Name::Utf8("notes.txt".into()),
                    detail: Entry::File {
                        size_bytes: TEXT.len() as u64,
                        content: FileContent::Text {
                            sha256: digest(TEXT.as_bytes()),
                            lines: 1,
                            rust: None,
                        },
                    },
                }],
            },
        },
    }
}

impl InspectionPort for Rc<Harness> {
    fn inspect(&self, input: RemoteInspectInput) -> Result<InspectReply, RemoteError> {
        self.inspections.borrow_mut().push(input.clone());
        Ok(InspectReply {
            responder: input.target,
            response: Response {
                header: (&Header::new(RouteKey::new("ide.inspect", 1).unwrap(), input.request_id)
                    .unwrap())
                    .into(),
                payload: report(),
            },
        })
    }

    fn source(&self, input: RemoteSourceInput) -> Result<SourceReply, RemoteError> {
        self.reads.borrow_mut().push(input.clone());
        let text = match self.source {
            SourceFixture::Valid => TEXT,
            SourceFixture::Corrupt => "different bytes",
            SourceFixture::Unavailable => return Err(RemoteError::Unavailable),
        };
        Ok(SourceReply {
            responder: input.target,
            response: Response {
                header: (&Header::new(RouteKey::new("ide.source", 1).unwrap(), input.request_id)
                    .unwrap())
                    .into(),
                payload: SourceDocument {
                    text: text.into(),
                    sha256: input.selection.sha256,
                },
            },
        })
    }
}

struct Driver {
    controller: Controller,
}

impl Driver {
    fn new(harness: Rc<Harness>) -> Self {
        let config = HostConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            public_origin: None,
            access: None,
            session_auth: SessionAuth::Pairing,
            assets: "unused".into(),
            alternate_cooked_assets: None,
            cooked_replay_archive: None,
            limits: HostLimits::default(),
            chat: None,
            #[cfg(feature = "studio-mount")]
            studio: None,
            work: None,
            usage: None,
            nodes: vec![NodeConfig {
                key: "lab".into(),
                label: "Lab".into(),
                projects: vec!["workspace".into()],
                transport: ClientConfig::MutualTls {
                    address: "127.0.0.1:1".parse().unwrap(),
                    server_name: "localhost".into(),
                    target: Target::new("node", "host").unwrap(),
                    roots: vec![vec![1]],
                    credentials: Credentials {
                        certificate_chain: vec![vec![1]],
                        private_key_pkcs8: vec![1],
                    },
                    limits: Limits::default(),
                },
            }],
        };
        let ports = BTreeMap::from([("lab".into(), Box::new(harness) as Box<dyn InspectionPort>)]);
        Self {
            controller: Controller::new(config, ports, None).unwrap(),
        }
    }

    fn token(&self, id: &str, revision: u64) -> RequestToken {
        RequestToken {
            session_epoch: self.controller.state.session.borrow().epoch().to_owned(),
            request_id: id.into(),
            revision,
        }
    }

    fn accepted_report(&self) -> RequestToken {
        self.token("report", 1)
    }

    fn seed_accepted_report(&self) {
        let entries = source_selections(&report(), "workspace").unwrap();
        self.controller
            .state
            .accepted_sources
            .replace(Some(AcceptedSources {
                token: self.accepted_report(),
                node_key: "lab".into(),
                project: "workspace".into(),
                entries,
            }));
    }

    fn inspect(&self, project: &str, authenticated: bool) -> Result<Reply, Rejection> {
        let context = Self::context("inspect", authenticated);
        let destination = "ide.inspect";
        self.controller.dispatch(
            Header::new(RouteKey::new(destination, 1).unwrap(), "inspect").unwrap(),
            Command::Inspect {
                request: PreparedInspection {
                    token: self.token("inspect", 1),
                    node_key: "lab".into(),
                    target_node: "node".into(),
                    target_incarnation: "host".into(),
                    project: project.into(),
                    destination: destination.into(),
                    contract_version: 1,
                    expires_unix_ms: context.expiry.unwrap(),
                },
            },
            &context,
        )
    }

    fn source(&self, report: RequestToken, entry: u32) -> Result<Reply, Rejection> {
        let context = Self::context("source", true);
        let destination = "ide.source";
        self.controller.dispatch(
            Header::new(RouteKey::new(destination, 1).unwrap(), "source").unwrap(),
            Command::Source {
                request: PreparedSource {
                    token: self.token("source", 2),
                    report,
                    node_key: "lab".into(),
                    target_node: "node".into(),
                    target_incarnation: "host".into(),
                    project: "workspace".into(),
                    destination: destination.into(),
                    contract_version: 1,
                    expires_unix_ms: context.expiry.unwrap(),
                    entry,
                },
            },
            &context,
        )
    }

    fn context(id: &str, authenticated: bool) -> Context {
        Context {
            authenticated,
            csrf_valid: true,
            trusted_proxy: false,
            request_id: id.into(),
            target: Some(("node".into(), "host".into())),
            expiry: Some(now_unix_ms().unwrap() + 3000),
            deadline: Instant::now() + Duration::from_secs(3),
        }
    }
}

struct World {
    harness: Rc<Harness>,
    driver: Driver,
    result: Option<Result<Reply, Rejection>>,
}

impl Default for World {
    fn default() -> Self {
        Self::new(SourceFixture::Valid)
    }
}

impl World {
    fn new(source: SourceFixture) -> Self {
        let harness = Rc::new(Harness {
            source,
            ..Harness::default()
        });
        Self {
            driver: Driver::new(Rc::clone(&harness)),
            harness,
            result: None,
        }
    }

    fn seed_source(&mut self, fixture: SourceFixture) -> Result<(), String> {
        *self = Self::new(fixture);
        self.driver.seed_accepted_report();
        Ok(())
    }

    fn source_outcome(&self) -> Option<&SourceOutcome> {
        match &self.result {
            Some(Ok(Reply {
                event: UiEvent::SourceResult { result },
                ..
            })) => Some(&result.outcome),
            _ => None,
        }
    }

    fn checked_read(&self) -> bool {
        let reads = self.harness.reads.borrow();
        self.harness.inspections.borrow().is_empty()
            && matches!(reads.as_slice(), [read] if read.selection == SourceSelection {
                project: forge_ide::remote::ProjectAlias::new("workspace").unwrap(),
                path: vec![Name::Utf8("notes.txt".into())],
                sha256: digest(TEXT.as_bytes()),
            } && read.request_id == "source")
    }

    fn source_error(&self, expected: FailureKind) -> Result<(), String> {
        ensure(
            matches!(self.source_outcome(), Some(SourceOutcome::Error { category, .. }) if *category == expected)
                && self.checked_read(),
            "source read did not return the expected typed failure",
        )
    }
}

#[test]
fn portal_inspection_and_source_component_scenarios() {
    let steps = Steps::<World>::new()
        .given("the Portal can inspect a workspace with a seeded project report", |_, _| Ok(()))
        .given("the Portal can resolve an accepted report entry with seeded source", |world, _| world.seed_source(SourceFixture::Valid))
        .given("the Portal can check seeded upstream bytes against the inspected digest", |world, _| world.seed_source(SourceFixture::Corrupt))
        .given("the Portal can represent an unavailable source dependency", |world, _| world.seed_source(SourceFixture::Unavailable))
        .when("the driver submits an inspection for the granted workspace", |world, _| {
            world.result = Some(world.driver.inspect("workspace", true)); Ok(())
        })
        .when("the driver submits an inspection for an ungranted project", |world, _| {
            world.result = Some(world.driver.inspect("private", true)); Ok(())
        })
        .when("the driver submits the inspection without an authenticated session", |world, _| {
            world.result = Some(world.driver.inspect("workspace", false)); Ok(())
        })
        .when("the driver requests the current inspected entry", |world, _| {
            world.result = Some(world.driver.source(world.driver.accepted_report(), 1)); Ok(())
        })
        .when("the driver requests a source entry from a superseded report", |world, _| {
            world.result = Some(world.driver.source(world.driver.token("old-report", 0), 1)); Ok(())
        })
        .when("the driver requests an entry outside the report", |world, _| {
            world.result = Some(world.driver.source(world.driver.accepted_report(), 2)); Ok(())
        })
        .then("the caller receives the projected report and the harness records one inspection", |world, _| {
            let Some(Ok(Reply { event: UiEvent::Result { result }, .. })) = &world.result else {
                return Err("missing inspection result".into());
            };
            let Outcome::Report { report } = &result.outcome else { return Err("missing report".into()); };
            ensure(report.entries.len() == 2
                && result.project == "workspace"
                && result.token.request_id == "inspect"
                && matches!(world.harness.inspections.borrow().as_slice(), [call] if call.project.as_str() == "workspace" && call.request_id == "inspect")
                && world.harness.reads.borrow().is_empty(), "incorrect projected report or inspection call")
        })
        .then("the Portal denies the request before any harness operation", |world, _| {
            ensure(matches!(world.result, Some(Err(Rejection::Denied)))
                && world.harness.inspections.borrow().is_empty()
                && world.harness.reads.borrow().is_empty(), "denied request reached the harness")
        })
        .then("the caller receives the verified document and the harness records one selected read", |world, _| {
            ensure(matches!(world.source_outcome(), Some(SourceOutcome::Source { document }) if document.text == TEXT)
                && world.checked_read(), "incorrect source text or selected read")
        })
        .then("the caller receives an invalid response outcome without source text", |world, _| world.source_error(FailureKind::InvalidResponse))
        .then("the caller receives an unavailable outcome without source text", |world, _| world.source_error(FailureKind::Unavailable));
    assert_eq!(verify(FEATURE, &steps).unwrap().scenarios, 8);
}
