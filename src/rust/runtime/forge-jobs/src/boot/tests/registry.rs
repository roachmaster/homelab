//! Registry duplicate and freeze conformance tests for `forge-jobs::boot`.

use super::super::*;
use crate::boot::memory::MemorySeed;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(Config::default()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(PreparedGroup::new("forge.jobs.conflict", &[STORE_BINDING], &[], ()).unwrap())
        .expect_err("conflicting store binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: STORE_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let worker_cfg = Config::default().worker;
    let missing = Registry::new()
        .register(register_worker_group(worker_cfg).unwrap())
        .unwrap()
        .freeze()
        .expect_err("worker without store fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, binding }
            if group == WORKER_GROUP_ID && binding == STORE_BINDING
    ));

    let misordered = Registry::new()
        .register(register_worker_group(worker_cfg).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered store group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == WORKER_GROUP_ID
    ));
}
