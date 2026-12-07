use crate::process::{
    self, EnvPolicy, ExitStatus, ProcessResponse, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::types::{
    build_bounded_request, default_tool_teardown, format_octal_mode, validate_extra_args,
    validate_flag_safe_token, validate_kv_assignment, validate_non_empty_path, validate_program,
    validate_tool_bounds, BoundedText,
};
use std::path::Path;
use std::time::Duration;

#[test]
fn bounded_text_converts_lossily_from_process_response() {
    let resp = ProcessResponse {
        status: ExitStatus::Exited(2),
        stdout: vec![b'o', b'k', 0xff],
        stderr: b"warn\n".to_vec(),
        timed_out: true,
        stdout_truncated: true,
        stderr_truncated: false,
        cleanup_confirmed: true,
    };
    let text = BoundedText::from(resp);
    assert_eq!(text.status, ExitStatus::Exited(2));
    assert_eq!(text.stdout, "ok\u{FFFD}");
    assert_eq!(text.stderr, "warn\n");
    assert!(text.timed_out);
    assert!(text.stdout_truncated);
    assert!(!text.stderr_truncated);
    assert!(text.cleanup_confirmed);
}

#[test]
fn tool_validation_helpers_enforce_bounds_and_modes() {
    let td = default_tool_teardown();
    let cfg = process::Config::default();
    assert!(validate_program("prog", "  ").is_err());
    assert!(validate_program("prog", "a\0b").is_err());
    assert!(validate_program("prog", "git").is_ok());

    assert!(validate_tool_bounds("git", &cfg, 0, 1, td).is_err());
    assert!(validate_tool_bounds("git", &cfg, 1, 0, td).is_err());
    let zero_td = TeardownPolicy::ProcessGroup {
        grace: Duration::ZERO,
        kill_wait: Duration::ZERO,
    };
    assert!(validate_tool_bounds("git", &cfg, 10, 10, zero_td).is_err());
    assert!(validate_tool_bounds("git", &cfg, 10, 10, td).is_ok());

    assert!(validate_non_empty_path("p", Path::new("")).is_err());
    assert!(validate_non_empty_path("p", Path::new("a\0b")).is_err());
    assert!(validate_non_empty_path("p", Path::new("ok")).is_ok());

    assert!(validate_flag_safe_token("f", "").is_err());
    assert!(validate_flag_safe_token("f", "has space").is_err());
    assert!(validate_flag_safe_token("f", "-flag").is_err());
    assert!(validate_flag_safe_token("f", "main").is_ok());

    assert!(validate_extra_args("args", &["ok".into()]).is_ok());
    assert!(validate_extra_args("args", &["bad\0".into()]).is_err());

    assert_eq!(format_octal_mode("m", 0o755).unwrap(), "0755");
    assert!(format_octal_mode("m", 0o10000).is_err());

    assert!(validate_kv_assignment("env", "A=B", "v").is_err());
    assert!(validate_kv_assignment("env", "KEY", "v\0").is_err());
    assert!(validate_kv_assignment("env", "KEY", "val").is_ok());

    let req = build_bounded_request(
        vec!["git".into()],
        None,
        EnvPolicy::Inherit,
        1024,
        512,
        false,
        TimeoutPolicy::Bounded(Duration::from_secs(5)),
        td,
    );
    assert_eq!(req.argv, vec!["git"]);
}
