//! Standard `boot` contract module for `forge-mcp`.
//!
//! `forge-mcp` is a pure contract crate: it owns `MISSION_CONTROL_BINDING`,
//! defines the `IoClient` request/response/error contract over `McRequest`,
//! `McResponse`, and `McError`, and exports an in-memory `boot::memory::FakePort`
//! double without any production transport or SQL adapter.

use crate::contract::{McError, McRequest, McResponse};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;

pub const GROUP_ID: &str = "forge.mcp";
pub const MISSION_CONTROL_BINDING: &str = "forge.mcp.mission_control";

pub type MissionControlRequest = McRequest;
pub type MissionControlResponse = McResponse;
pub type MissionControlError = McError;

/// Pure startup configuration for `forge-mcp` consumers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub default_events_limit: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_events_limit: 50,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), BootError> {
        if !(1..=500).contains(&self.default_events_limit) {
            return Err(BootError::Configuration(
                "default_events_limit must be within 1..=500".into(),
            ));
        }
        Ok(())
    }
}

/// Typed boot failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "mcp configuration error: {msg}"),
            Self::Registration(err) => write!(f, "mcp registration error: {err}"),
            Self::Construction(msg) => write!(f, "mcp construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}

/// Repeatable `Factory` for an injected Mission Control `IoClient`.
#[derive(Clone, Debug)]
pub struct ClientFactory<C> {
    client: C,
    fail_on_create: bool,
}

impl<C: Clone> Factory<C> for ClientFactory<C> {
    type Error = BootError;

    fn create(&self) -> Result<C, Self::Error> {
        if self.fail_on_create {
            return Err(BootError::Construction(
                "mission control client construction failed".into(),
            ));
        }
        Ok(self.client.clone())
    }
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct Factories<C> {
    pub mission_control: ClientFactory<C>,
}

/// Stage any `IoClient` implementing the Mission Control contract under `MISSION_CONTROL_BINDING`.
pub fn register_with<C>(config: Config, client: C) -> Result<PreparedGroup<Factories<C>>, BootError>
where
    C: IoClient<Request = McRequest, Response = McResponse, Error = McError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[MISSION_CONTROL_BINDING],
        &[],
        Factories {
            mission_control: ClientFactory {
                client,
                fail_on_create: false,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    use super::*;
    use crate::contract::{EventView, WorkView, WorkflowView};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.mcp.memory";

    #[derive(Default, Debug)]
    struct State {
        works: BTreeMap<String, WorkView>,
        workflows: BTreeMap<String, WorkflowView>,
        events: Vec<EventView>,
    }

    /// In-memory `IoClient` double implementing the Mission Control contract.
    #[derive(Clone, Default, Debug)]
    pub struct FakePort {
        state: Arc<Mutex<State>>,
    }

    impl FakePort {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn seed_work(&self, view: WorkView) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .works
                .insert(view.task_id.clone(), view);
        }

        pub fn seed_workflow(&self, view: WorkflowView) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .workflows
                .insert(view.workflow_id.clone(), view);
        }

        pub fn seed_event(&self, event: EventView) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .events
                .push(event);
        }
    }

    impl IoClient for FakePort {
        type Request = McRequest;
        type Response = McResponse;
        type Error = McError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                McRequest::WorkGet { task_id } => state
                    .works
                    .get(&task_id)
                    .cloned()
                    .map(McResponse::Work)
                    .ok_or_else(|| McError::NotFound {
                        what: format!("task {task_id}"),
                    }),
                McRequest::WorkflowGet { workflow_id } => state
                    .workflows
                    .get(&workflow_id)
                    .cloned()
                    .map(McResponse::Workflow)
                    .ok_or_else(|| McError::NotFound {
                        what: format!("workflow {workflow_id}"),
                    }),
                McRequest::EventsList { limit } => Ok(McResponse::Events(
                    state.events.iter().take(limit as usize).cloned().collect(),
                )),
                McRequest::WorkSubmit(submit) => Ok(McResponse::Submitted {
                    task_id: format!("task-{}", submit.idempotency_key),
                }),
                McRequest::WorkCancel { task_id, .. } => Ok(McResponse::Cancelled { task_id }),
                McRequest::Decide(decide) => Ok(McResponse::Decided {
                    task_id: decide.task_id,
                }),
            }
        }
    }

    #[derive(Clone, Default, Debug)]
    pub struct MemorySeed {
        pub port: FakePort,
    }

    /// Stage `FakePort` under `MISSION_CONTROL_BINDING` (`requires: &[]`).
    pub fn register(seed: MemorySeed) -> Result<PreparedGroup<Factories<FakePort>>, BootError> {
        PreparedGroup::new(
            MEMORY_GROUP_ID,
            &[MISSION_CONTROL_BINDING],
            &[],
            Factories {
                mission_control: ClientFactory {
                    client: seed.port,
                    fail_on_create: false,
                },
            },
        )
        .map_err(BootError::Registration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{FakePort, MemorySeed};
    use crate::contract::WorkView;
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton};

    // Conformance Test 1: register() performs zero I/O (bad config rejected purely, construction fails at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config {
            default_events_limit: 0,
        };
        assert!(matches!(
            register_with(bad, FakePort::new()),
            Err(BootError::Configuration(_))
        ));

        let failing_group = PreparedGroup::new(
            GROUP_ID,
            &[MISSION_CONTROL_BINDING],
            &[],
            Factories {
                mission_control: ClientFactory {
                    client: FakePort::new(),
                    fail_on_create: true,
                },
            },
        )
        .unwrap();
        let frozen = Registry::new()
            .register(failing_group)
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(
            f.mission_control.create(),
            Err(BootError::Construction(_))
        ));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register_with(Config::default(), FakePort::new()).unwrap())
            .unwrap();
        let dup = reg
            .register(register_with(Config::default(), FakePort::new()).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.mcp.conflict", &[MISSION_CONTROL_BINDING], &[], ())
                    .unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: MISSION_CONTROL_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        assert_eq!(conflict.into_parts().0.freeze().unwrap().group_count(), 1);
    }

    // Conformance Test 3: downstream consumer requiring MISSION_CONTROL_BINDING fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.mcp.test_consumer",
                &["forge.mcp.test_consumer.out"],
                &[MISSION_CONTROL_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing mission_control binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { binding, .. } if binding == MISSION_CONTROL_BINDING
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered provider fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { .. }
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over FakePort
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let port = FakePort::new();
        port.seed_work(WorkView {
            task_id: "t-1".into(),
            status: "queued".into(),
            agent_profile: "codex".into(),
            base_revision: "abc".into(),
        });
        let frozen = Registry::new()
            .register(memory::register(MemorySeed { port }).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();
        let prov = Singleton::new(f.mission_control.create().unwrap());
        let resp = prov
            .acquire()
            .unwrap()
            .execute(McRequest::WorkGet {
                task_id: "t-1".into(),
            })
            .unwrap();
        assert!(matches!(resp, McResponse::Work(v) if v.status == "queued"));
    }
}
