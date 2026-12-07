//! Boot registry and factory conformance tests for `forge-agent-driver`.

use super::*;
use crate::driver::boot::memory::{MemoryBenchmarkClient, MemoryCommandPolicyClient, MemorySeed};
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};
use serde_json::json;
use std::collections::BTreeMap;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("relative/token", "/var/lib/runs");
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new("/nonexistent/forge-agent-driver.token", "/var/lib/runs");
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(
        f.benchmark.create(),
        Err(BootError::Construction(_))
    ));
}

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
        .register(
            PreparedGroup::new("forge.agent_driver.conflict", &[BENCHMARK_BINDING], &[], ())
                .unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: BENCHMARK_BINDING.into(),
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

// Conformance Test 3: downstream consumer requiring agent-driver bindings fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.agent_driver.test_consumer",
            &["forge.agent_driver.test_consumer.out"],
            &[BENCHMARK_BINDING, COMMAND_POLICY_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing agent-driver bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered agent-driver group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let bench = MemoryBenchmarkClient::new();
    bench.seed_cases(
        "/fixtures/cases.yaml",
        vec![Case {
            id: "c-1".into(),
            task: "count lines".into(),
            files: BTreeMap::from([("data.txt".into(), "a\nb\n".into())]),
            reference: "wc -l data.txt".into(),
            stdout: "2 data.txt\n".into(),
        }],
    );
    bench.set_chat_reply(json!({"command": "wc -l data.txt"}));
    let policy = MemoryCommandPolicyClient::returning("2 data.txt\n");

    let frozen = Registry::new()
        .register(register_with(Config::default(), bench, policy).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let bench_prov = Singleton::new(f.benchmark.create().unwrap());
    let loaded = bench_prov
        .acquire()
        .unwrap()
        .execute(BenchmarkRequest::LoadCases {
            path: PathBuf::from("/fixtures/cases.yaml"),
        })
        .unwrap();
    assert!(matches!(loaded, BenchmarkResponse::Cases(c) if c.len() == 1));

    let pol_prov = Transient::new(f.command_policy);
    let out = pol_prov
        .acquire()
        .unwrap()
        .execute(CommandPolicyRequest {
            command: "wc -l data.txt".into(),
            files: vec!["data.txt".into()],
            directory: PathBuf::from("/tmp/fixture"),
            uid: 65534,
            gid: 65534,
        })
        .unwrap();
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "2 data.txt\n");

    let mem_frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem_frozen.group_count(), 1);
}

#[test]
fn facade_registration_requires_process_binding_and_runs_over_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessSpyRecorder;

    let missing_proc = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail forge-agent-driver freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let missing_facade = Registry::new()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail forge-agent-driver freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let double = MemoryProcessClient::new();
    double.push_exit(0, b"2 foo.txt\n", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), driver_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let policy_client = driver_factories.bind_command_policy(facade);
    let resp = policy_client
        .execute(CommandPolicyRequest {
            command: "wc -l foo.txt".into(),
            files: vec!["foo.txt".into()],
            directory: PathBuf::from("/tmp/fixture"),
            uid: 65534,
            gid: 65534,
        })
        .unwrap();
    assert_eq!(resp.exit_code, 0);
    assert_eq!(resp.stdout, "2 foo.txt\n");
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv,
        vec!["/usr/bin/wc", "-l", "--", "foo.txt"]
    );
}
