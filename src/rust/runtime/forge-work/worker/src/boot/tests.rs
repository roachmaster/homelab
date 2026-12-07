//! Boot registry and factory conformance tests for `forge_work::worker`.

use super::*;
use crate::worker::boot::memory::{FakeProcessExec, FakeStore, FakeWorkspaceFs, MemorySeed};
use crate::worker::ports_runtime::GitRunner;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};
use serde_json::json;
use std::path::Path;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("relative/workspaces");
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new("/nonexistent/forge-work-worker-boot-test");
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap();
    let (((), _up), f) = frozen.into_factories();
    assert!(matches!(
        f.workspace_fs.create(),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(Config::default()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 2);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.work_worker.conflict", &[WORKER_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: WORKER_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 2);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let missing = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing store/usage bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
    ));

    let misordered = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered upstream group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let exec = FakeProcessExec::ok(0, b"deadbeef\n", b"");
    let fs = FakeWorkspaceFs::new();
    let store = FakeStore::new();
    store.push_lease(json!({"lease_id": "lease-1"}));

    let frozen = Registry::new()
        .register(register_with(Config::default(), exec, fs, store).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let rt_prov = Singleton::new(f.runtime.create().unwrap());
    let rt = rt_prov.acquire().unwrap();
    let mut git = rt.git_runner();
    assert_eq!(
        git.git(Path::new("/tmp/repo"), &["rev-parse", "HEAD"])
            .unwrap(),
        "deadbeef\n"
    );
    rt.workspace_fs
        .execute(WorkspaceFsRequest::WriteBytes {
            path: PathBuf::from("/var/lib/forge/workspaces/note.txt"),
            bytes: b"ready".to_vec(),
        })
        .unwrap();

    let worker_prov = Transient::new(f.worker);
    let worker = worker_prov.acquire().unwrap();
    let claimed = worker
        .store
        .execute(WorkerStoreRequest::Claim {
            worker_id: "w-1".into(),
        })
        .unwrap();
    assert!(matches!(claimed, WorkerStoreResponse::Claimed(Some(_))));
}
