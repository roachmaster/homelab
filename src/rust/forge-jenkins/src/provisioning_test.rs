use super::*;
use forge_process::boot::memory::MemoryProcessClient;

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
