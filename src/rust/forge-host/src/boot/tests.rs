//! Boot registry and factory conformance tests for `forge-host`.

use super::*;
use crate::boot::memory::{assemble_in_memory, sample_config, MemorySeed};
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::InstanceProvider;
use std::path::PathBuf;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let mut bad = sample_config("leonardo");
    bad.owner = "   ".into();
    assert!(matches!(register(&bad), Err(BootError::Configuration(_))));

    let mut cfg = sample_config("leonardo");
    cfg.worker.workspace_root = PathBuf::from("/nonexistent/forge-host-workspace");
    assert!(register(&cfg).is_ok());
    assert!(matches!(
        assemble_gpu_worker(cfg),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let cfg = sample_config("leonardo");
    let reg = Registry::new().register(register(&cfg).unwrap()).unwrap();
    let dup = reg
        .register(register(&cfg).unwrap())
        .expect_err("duplicate host group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(PreparedGroup::new("forge.host.conflict", &[RUNNER_BINDING], &[], ()).unwrap())
        .expect_err("conflicting host binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: RUNNER_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    assert_eq!(conflict.original().group_count(), 1);
}

// Conformance Test 3: missing or misordered upstream groups fail at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let cfg = sample_config("leonardo");
    let missing = Registry::new()
        .register(register(&cfg).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing upstream bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
    ));

    let misordered = Registry::new()
        .register(register_daemon(DaemonKind::GpuWorker, &cfg).unwrap())
        .unwrap()
        .register(
            forge_postgres::boot::memory::register(
                forge_postgres::boot::memory::MemorySeed::default(),
            )
            .unwrap(),
        )
        .unwrap()
        .register(usage_boot::register(cfg.usage.clone()).unwrap())
        .unwrap()
        .register(worker_boot::register(cfg.worker.clone()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered host group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: full 7-crate cross-crate Registry::freeze() + execution over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let cfg = sample_config("leonardo");
    let host = assemble_in_memory(cfg, MemorySeed::default()).unwrap();
    assert_eq!(host.frozen_group_count, 7);
    assert!(host
        .work_catalog
        .acquire()
        .unwrap()
        .project("homelab")
        .is_some());
    assert_eq!(host.coding_worker_plan.daemon, DaemonKind::CodingWorker);
    assert_eq!(host.runner_plan.daemon, DaemonKind::Runner);
    assert_eq!(
        host.publication_worker_plan.daemon,
        DaemonKind::PublicationWorker
    );
    assert_eq!(
        host.external_delivery_plan.daemon,
        DaemonKind::ExternalDelivery
    );
    assert_eq!(host.gpu_worker_plan.daemon, DaemonKind::GpuWorker);
}
