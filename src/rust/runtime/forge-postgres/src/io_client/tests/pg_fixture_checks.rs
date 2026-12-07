//! Verifies branch fixture policy and fail-closed PostgreSQL requirements.

use super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;

#[test]
fn pg_fixture_routes_bin_and_psql_requests_through_forge_process() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"initdb ok\n", b"");
    double.push_timeout(Duration::from_secs(5), true);
    double.push_exit(0, b"SELECT 1\n", b"");

    let out = run_with(&double, "initdb", &["--version".into()], 5).unwrap();
    assert_eq!(out, "initdb ok\n");

    let timed = run_with(&double, "pg_ctl", &["start".into()], 5).unwrap_err();
    assert_eq!(timed, "pg_ctl timed out");

    let cluster = DisposablePostgresCluster {
        root: PathBuf::from("/tmp/pg-test"),
        data: PathBuf::from("/tmp/pg-test/data"),
        stopped: true,
    };
    let (code, stdout, stderr) = cluster
        .run_sql_script_with(&double, Path::new("/tmp/verify.sql"), "postgres")
        .unwrap();
    assert_eq!(code, 0);
    assert_eq!(stdout, "SELECT 1\n");
    assert!(stderr.is_empty());

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 3);
    assert_eq!(
        recorded[0].argv,
        vec![format!("{POSTGRES_BIN}/initdb"), "--version".to_string()]
    );
    assert_eq!(
        recorded[0].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(5))
    );
    assert_eq!(
        recorded[2].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(60))
    );
    assert_eq!(recorded[2].env, EnvPolicy::Inherit);
    assert_eq!(recorded[2].stdin, StdinPolicy::Null);
}

#[test]
fn pg16_available_with_returns_false_when_optional_and_missing() {
    assert!(!pg16_available_with(
        Path::new("/nonexistent/pg16/bin"),
        None,
        None,
        false,
    ));
}

#[test]
#[should_panic(expected = "FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 requires PostgreSQL 16 initdb")]
fn pg16_available_with_panics_when_required_and_initdb_missing() {
    let _ = pg16_available_with(Path::new("/nonexistent/pg16/bin"), Some("1"), None, false);
}

#[test]
#[should_panic(
    expected = "FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 conflicts with FORGE_DISABLE_DISPOSABLE_POSTGRES=1"
)]
fn pg16_available_with_panics_when_required_and_disabled() {
    let _ = pg16_available_with(
        Path::new("/nonexistent/pg16/bin"),
        Some("1"),
        Some("1"),
        false,
    );
}

#[test]
#[should_panic(
    expected = "FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cannot run disposable PostgreSQL as root"
)]
fn pg16_available_with_panics_when_required_and_root() {
    let _ = pg16_available_with(Path::new("/nonexistent/pg16/bin"), Some("1"), None, true);
}
