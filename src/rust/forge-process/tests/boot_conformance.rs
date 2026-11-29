//! Layer 2 component boot-conformance tests for `forge-process` over
//! `boot::memory::MemoryProcessClient`.

use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_process::boot::memory::MemoryProcessClient;
use forge_process::boot::{register, register_with, BootError, Config, BOUNDED_BINDING, GROUP_ID};
use forge_process::{
    EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy,
};
use std::collections::BTreeMap;
use std::time::Duration;

fn sample_request(argv: &[&str]) -> ProcessRequest {
    ProcessRequest {
        argv: argv.iter().map(|s| (*s).to_string()).collect(),
        cwd: None,
        env: EnvPolicy::Cleared {
            retain: vec!["PATH".into()],
            set: BTreeMap::from([("LANG".into(), "C".into())]),
        },
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Capture {
            max_stdout: Some(4096),
            max_stderr: Some(1024),
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(10)),
        teardown: TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        },
        credentials: None,
    }
}

// Conformance Test 1: effect-free register and freeze-time config validation
#[test]
fn conformance_register_is_effect_free_and_validates_config() {
    let bad_cap = Config {
        allow_unbounded: false,
        max_capture_bytes: Some(0),
        max_timeout: None,
    };
    assert!(matches!(
        register(bad_cap),
        Err(BootError::Configuration(_))
    ));

    let bad_timeout = Config {
        allow_unbounded: false,
        max_capture_bytes: None,
        max_timeout: Some(Duration::ZERO),
    };
    assert!(matches!(
        register(bad_timeout),
        Err(BootError::Configuration(_))
    ));

    let double = MemoryProcessClient::new();
    let prepared = register_with(Config::default(), double.clone()).unwrap();
    assert_eq!(prepared.info().id(), GROUP_ID);
    assert_eq!(prepared.info().provides(), &[BOUNDED_BINDING]);
    assert!(double.recorded_requests().is_empty());
}

// Conformance Test 2: duplicate group and conflicting binding rejection preserve Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register_with(Config::default(), MemoryProcessClient::new()).unwrap())
        .unwrap();

    let dup = reg
        .register(register_with(Config::default(), MemoryProcessClient::new()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.process.conflict", &[BOUNDED_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: BOUNDED_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );

    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved after rejection");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: missing or misordered requires fails at freeze
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.process.test_consumer",
            &["forge.process.test_consumer.svc"],
            &[BOUNDED_BINDING],
            (),
        )
        .unwrap()
    };

    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing process binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register_with(Config::default(), MemoryProcessClient::new()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered process group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over MemoryProcessClient
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_double() {
    let config = Config {
        allow_unbounded: false,
        max_capture_bytes: Some(8192),
        max_timeout: Some(Duration::from_secs(30)),
    };
    let double = MemoryProcessClient::with_config(config.clone());
    double.push_response(ProcessResponse::completed(
        ExitStatus::Exited(0),
        b"ok\n".to_vec(),
        Vec::new(),
    ));
    double.push_timeout(Duration::from_secs(10), false);
    double.push_truncated(
        ExitStatus::Exited(0),
        b"partial".to_vec(),
        Vec::new(),
        true,
        false,
    );

    let frozen = Registry::new()
        .register(register_with(config, double.clone()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();

    let singleton = Singleton::new(factories.bounded.create().unwrap());
    let client = singleton.acquire().unwrap();

    // 1. Invalid request is rejected BEFORE popping any scripted response.
    let mut bad_req = sample_request(&["/usr/bin/git", "status"]);
    bad_req.timeout = TimeoutPolicy::Unbounded;
    assert!(matches!(
        client.execute(bad_req),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert_eq!(double.remaining_responses(), 3);
    assert!(double.recorded_requests().is_empty());

    // 2. Normal exit.
    let ok = client
        .execute(sample_request(&["/usr/bin/git", "rev-parse"]))
        .unwrap();
    assert_eq!(ok.status, ExitStatus::Exited(0));
    assert_eq!(ok.stdout, b"ok\n");
    assert!(!ok.stdout_truncated);
    assert!(ok.cleanup_confirmed);

    // 3. Timeout with cleanup_confirmed: false (via Transient provider too).
    let transient = Transient::new(factories.bounded);
    let client2 = transient.acquire().unwrap();
    let timed = client2
        .execute(sample_request(&["/usr/bin/git", "merge-tree"]))
        .unwrap_err();
    assert_eq!(
        timed,
        ProcessError::TimedOut {
            elapsed: Duration::from_secs(10),
            cleanup_confirmed: false,
        }
    );

    // 4. Truncated capture.
    let trunc = client2
        .execute(sample_request(&["/usr/bin/git", "archive"]))
        .unwrap();
    assert!(trunc.stdout_truncated);
    assert_eq!(trunc.stdout, b"partial");

    // All three valid requests were recorded in exact order.
    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].argv, vec!["/usr/bin/git", "rev-parse"]);
    assert_eq!(recorded[1].argv, vec!["/usr/bin/git", "merge-tree"]);
    assert_eq!(recorded[2].argv, vec!["/usr/bin/git", "archive"]);
}
