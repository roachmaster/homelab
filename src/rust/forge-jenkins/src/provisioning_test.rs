use super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;

#[test]
fn run_env_with_routes_through_forge_process_without_raw_spawn() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"ok\n", b"");
    double.push_timeout(Duration::from_secs(5), true);

    let argv = vec!["/usr/bin/systemctl".into(), "status".into()];
    let out = run_env_with(&double, &argv, 5, &[("SYSTEMD_COLORS".into(), "0".into())]).unwrap();
    assert_eq!(out, "ok\n");

    let timed = run_env_with(&double, &argv, 5, &[]).unwrap_err();
    assert!(timed.contains("timed out"));

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].argv, argv);
    assert!(matches!(recorded[0].env, EnvPolicy::InheritWith(_)));
    assert_eq!(
        recorded[0].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(5))
    );
}

#[test]
fn jenkins_cleared_request_retires_env_i_and_sets_uid_gid_credentials() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"Logged in\n", b"");

    let argv = vec!["/usr/bin/gh".into(), "auth".into(), "status".into()];
    let req = jenkins_cleared_request(&argv, "/var/lib/jenkins", 112, 118);
    let out = run_cleared_with(&double, req, &[0]).unwrap();
    assert_eq!(out, "Logged in\n");

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].argv, argv);
    assert!(!recorded[0].argv.iter().any(|a| a.contains("/usr/bin/env")));
    assert_eq!(
        recorded[0].credentials,
        Some(UnixCredentials {
            uid: 112,
            gid: 118,
            clear_supplementary_groups: false,
        })
    );
    match &recorded[0].env {
        EnvPolicy::Cleared { retain, set } => {
            assert!(retain.is_empty());
            assert_eq!(
                set.get("HOME").map(String::as_str),
                Some("/var/lib/jenkins")
            );
            assert_eq!(
                set.get("PATH").map(String::as_str),
                Some("/usr/local/bin:/usr/bin:/bin")
            );
            assert_eq!(set.get("LANG").map(String::as_str), Some("C.UTF-8"));
        }
        other => panic!("expected cleared env, got {other:?}"),
    }
}

#[test]
fn run_env_with_facade_routes_through_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::ProcessSpyRecorder;
    use forge_core::bootstrap::Registry;
    use forge_core::provider::Factory;

    let double = MemoryProcessClient::new();
    double.push_exit(0, b"facade-jenkins-ok\n", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));
    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), facade_factory) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    let out = run_env_with_facade(
        &facade,
        &["/usr/bin/systemctl".into(), "status".into()],
        5,
        &[],
    )
    .unwrap();
    assert_eq!(out, "facade-jenkins-ok\n");
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv,
        vec!["/usr/bin/systemctl", "status"]
    );
}
