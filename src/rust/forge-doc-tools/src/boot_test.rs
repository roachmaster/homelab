use super::*;
use crate::boot::memory::{MemoryDocFs, MemoryDocProcess, MemorySeed};
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};
use std::collections::BTreeMap;

fn sample_config(repo_root: &str) -> Config {
    Config {
        repo_root: PathBuf::from(repo_root),
        mermaid_renderer: crate::EXPECTED_RENDERER.into(),
    }
}

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config {
        repo_root: PathBuf::new(),
        mermaid_renderer: crate::EXPECTED_RENDERER.into(),
    };
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let group = register(sample_config("/nonexistent/forge-doc-tools-repo"))
        .expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register(sample_config("/repo")).unwrap())
        .unwrap();
    let dup = reg
        .register(register(sample_config("/repo")).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.doc_tools.conflict", &[SERVICE_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: SERVICE_BINDING.into(),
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

// Conformance Test 3: downstream consumer requiring doc-tools bindings fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.doc_tools.test_consumer",
            &["forge.doc_tools.test_consumer.out"],
            &[SERVICE_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing doc-tools binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register(sample_config("/repo")).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered doc-tools group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let fs = MemoryDocFs::new();
    fs.seed("/repo/doc.mmd", b"graph TD\nA-->B\n".to_vec());
    let proc = MemoryDocProcess::ok("rendered");

    let frozen = Registry::new()
        .register(register_with(sample_config("/repo"), fs, proc).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let fs_prov = Singleton::new(f.fs.create().unwrap());
    let bytes = fs_prov
        .acquire()
        .unwrap()
        .execute(DocFsRequest::ReadBytes(PathBuf::from("/repo/doc.mmd")))
        .unwrap();
    assert_eq!(bytes, DocFsResponse::Bytes(b"graph TD\nA-->B\n".to_vec()));

    let proc_prov = Transient::new(f.process);
    let out = proc_prov
        .acquire()
        .unwrap()
        .execute(DocProcRequest {
            program: "mmdc".into(),
            args: vec!["--version".into()],
            env_overrides: BTreeMap::new(),
        })
        .unwrap();
    assert_eq!(out.stdout, "rendered");

    let mem_frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem_frozen.group_count(), 1);
}
