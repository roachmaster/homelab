use super::*;

#[test]
fn log_file_shape() {
    assert!(log_file_ok("cli-20261127_101530.log"));
    assert!(!log_file_ok("cli-2026112_101530.log"));
    assert!(!log_file_ok("cli-20261127_10153.log"));
    assert!(!log_file_ok("other-20261127_101530.log"));
    assert!(!log_file_ok("cli-20261127_101530.txt"));
}

#[test]
fn error_stamp_shape() {
    let line = "E1127 10:15:30.123456 9876 provider] quota_exceeded";
    let (month, day, time) = error_stamp(line).expect("stamp");
    assert_eq!((month, day), (11, 27));
    assert_eq!(time, "10:15:30.123456");
    assert!(error_stamp("I1127 10:15:30.123456 9876 provider] x").is_none());
    assert!(error_stamp("E1127 10:15:30.12345 9876 provider] x").is_none());
    assert!(error_stamp("E1127 10:15:30.123456 abc provider] x").is_none());
    assert!(error_stamp("E1127 10:15:30.123456 9876 ] x").is_none());
}

#[test]
fn ts_nanos_parses_postgres_rendering() {
    assert_eq!(ts_nanos("1970-01-01T00:00:00+00:00"), Some(0));
    assert_eq!(
        ts_nanos("2000-02-29T12:00:00.5+00:00"),
        Some(951_825_600_500_000_000)
    );
    assert_eq!(
        ts_nanos("2000-02-29T12:00:00Z"),
        Some(951_825_600_000_000_000)
    );
    assert_eq!(ts_nanos("2000-02-29 12:00:00"), None);
}
