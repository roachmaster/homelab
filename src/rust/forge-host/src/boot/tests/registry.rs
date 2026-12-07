//! Duplicate-group and freeze-order conformance tests for `forge-host::boot`.

use super::super::*;
use crate::boot::memory::sample_config;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};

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
