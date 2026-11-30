use super::*;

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
