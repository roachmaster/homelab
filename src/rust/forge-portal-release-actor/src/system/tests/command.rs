//! System command tests: process request bounds for `run_command_with`.

use super::super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;

#[test]
fn run_command_with_pins_root_cwd_cleared_env_and_timeout() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"active\n", b"");
    double.push_timeout(Duration::from_secs(30), true);

    let argv = strings(&["/usr/bin/systemctl", "show", UNIT]);
    let out = run_command_with(&double, &argv, 30.0, Some(b"SELECT 1;")).unwrap();
    assert_eq!(out, b"active\n");

    let err = run_command_with(&double, &argv, 30.0, None).unwrap_err();
    assert_eq!(err, "Command timed out");

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].cwd, Some(PathBuf::from("/")));
    assert_eq!(recorded[0].stdin, StdinPolicy::Bytes(b"SELECT 1;".to_vec()));
    assert_eq!(
        recorded[0].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(30))
    );
    assert!(matches!(recorded[0].env, EnvPolicy::Cleared { .. }));
}
