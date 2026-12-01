use super::*;

#[test]
fn logical_stage_mapping() {
    assert_eq!(
        logical_stage_for_v3_phase("backend-main", "tests", "main").0,
        "backend-suites"
    );
    assert_eq!(
        logical_stage_for_v3_phase("imports", "verification", "branch").0,
        "imports-deps"
    );
    assert_eq!(
        logical_stage_for_v3_phase("something", "tests", "branch").0,
        "unit-tests"
    );
}

#[test]
fn redaction_strips_secrets_and_controls() {
    let text = concat!(
        "token ghp_",
        "abcdefghijklmnopqrstuvwxyz0123456789 here\x07\n-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\n"
    );
    let out = redact_console_str(text, MAX_STAGE_LOG_BYTES);
    assert!(out.contains("[REDACTED_TOKEN]"), "{out}");
    assert!(out.contains("[REDACTED_PRIVATE_KEY]"), "{out}");
    assert!(!out.contains("abc"), "{out}");
    assert!(!out.contains('\x07'));
}

#[test]
fn spans_and_summaries() {
    let log = b"FORGE_FIXED_CHECK_START 0\ntest result: ok. 3 passed; 0 failed; 1 ignored;\nFORGE_FIXED_CHECK_END 0 rc=0 elapsed_ms=42\n";
    let spans = split_log_spans_from_bytes(log);
    let (start, end) = spans[&0];
    assert_eq!(
        &log[start..end],
        b"test result: ok. 3 passed; 0 failed; 1 ignored;\n"
    );
    let (passed, failed, skipped, summary) = parse_test_summary(
        "test result: ok. 3 passed; 0 failed; 1 ignored;\ntest alpha ... FAILED\n",
        "",
        "tests",
        None,
    );
    assert_eq!((passed, failed, skipped), (Some(3), Some(0), Some(1)));
    assert_eq!(summary["framework"], "cargo-test");
    assert_eq!(summary["cases"][0]["name"], "alpha");
    let (p, f, s, summary) = parse_test_summary(
        "Ran 10 tests in 1.0s\n\nFAILED (failures=2, skipped=1)\nFAIL: test_x (m)\n",
        "",
        "tests",
        None,
    );
    assert_eq!((p, f, s), (Some(7), Some(2), Some(1)));
    assert_eq!(summary["framework"], "unittest");
}

#[test]
fn chunking_bounds() {
    let text = "x".repeat(20000);
    let (sha, len, count, chunks) = chunk_stage_log(&text);
    assert!(sha.is_some());
    assert_eq!(len, 20000);
    assert_eq!(count, 2);
    assert_eq!(chunks[0]["byte_len"], 16384);
    assert_eq!(chunk_stage_log(""), (None, 0, 0, vec![]));
}
