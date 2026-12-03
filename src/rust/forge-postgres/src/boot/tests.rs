//! Boot registry and factory conformance tests for `forge-postgres`.

use super::*;
use crate::boot::memory::{MemoryProofFs, MemorySeed};
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton};

// Conformance Test 1: register() performs zero I/O (bad paths/dead endpoints pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let mut bad = Config::new("leonardo");
    bad.max_pending = 0;
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let mut cfg = Config::new("leonardo");
    cfg.proof_root = PathBuf::from("/nonexistent/forge-postgres-proofs");
    let group = register(cfg).expect("register succeeds without touching PG or disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register(Config::new("leonardo")).unwrap())
        .unwrap();
    let dup = reg
        .register(register(Config::new("leonardo")).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.postgres.conflict", &[WORK_STORE_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting store binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: WORK_STORE_BINDING.into(),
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

// Conformance Test 3: downstream consumer requiring forge-postgres bindings fails if missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.postgres.test_consumer",
            &["forge.postgres.test_consumer.out"],
            &[WORK_STORE_BINDING, WORKER_STORE_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing postgres bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register(Config::new("leonardo")).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered postgres group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory double
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let fs = MemoryProofFs::new();
    let frozen = Registry::new()
        .register(register_with(Config::new("leonardo"), fs).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    let fs_prov = Singleton::new(f.fs.create().unwrap());
    let client = fs_prov.acquire().unwrap();
    let path = PathBuf::from("/var/lib/forge/proofs/route.json");
    client
        .execute(ProofFsRequest::WriteBytes {
            path: path.clone(),
            bytes: b"{\"proof\":true}".to_vec(),
        })
        .unwrap();
    let out = client.execute(ProofFsRequest::ReadBytes(path)).unwrap();
    assert_eq!(out, ProofFsResponse::Bytes(b"{\"proof\":true}".to_vec()));

    let mem_frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem_frozen.group_count(), 1);
}

#[test]
fn facade_registration_requires_process_and_git_bindings() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig, GitConfig};
    use forge_clients::git::GitPolicy;
    use forge_clients::process::boot::memory::MemoryProcessClient;

    let missing_facade = Registry::new()
        .register(register_with_facade(Config::new("leonardo")).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail forge-postgres freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let missing_git = Registry::new()
        .register(
            register_clients(
                FacadeConfig::empty()
                    .with_process(CoreMode::memory(MemoryProcessClient::default())),
            )
            .unwrap(),
        )
        .unwrap()
        .register(register_with_facade(Config::new("leonardo")).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled git binding must fail forge-postgres freeze");
    assert!(matches!(
        missing_git.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_GIT_BINDING
    ));

    let cfg = FacadeConfig::empty()
        .with_process(CoreMode::memory(MemoryProcessClient::default()))
        .with_git(GitConfig::memory(
            MemoryProcessClient::default(),
            GitPolicy::default(),
        ));
    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::new("leonardo")).unwrap())
        .unwrap()
        .freeze()
        .expect("process + git cores satisfy forge-postgres facade freeze");
    assert_eq!(frozen.group_count(), 2);
}
