use super::*;

#[test]
fn codex_argv_shapes() {
    let fresh = codex_argv(Path::new("/bin/codex"), "gpt-5", "read-only", None, true).unwrap();
    assert_eq!(fresh[fresh.len() - 2], "--ephemeral");
    assert_eq!(fresh[fresh.len() - 1], "-");
    let id = "12345678-1234-1234-1234-123456789012";
    let resume = codex_argv(
        Path::new("/bin/codex"),
        "gpt-5",
        "workspace-write",
        Some(id),
        false,
    )
    .unwrap();
    assert!(resume
        .windows(2)
        .any(|w| w == ["resume", "--ignore-user-config"]));
    assert_eq!(resume[resume.len() - 2], id);
    assert!(codex_argv(Path::new("/bin/codex"), "gpt-5", "bogus", None, false).is_err());
    assert!(codex_argv(
        Path::new("/bin/codex"),
        "gpt-5",
        "read-only",
        Some("nope"),
        false
    )
    .is_err());
}

#[test]
fn failure_classification() {
    assert_eq!(
        provider_error("Error: usage_limit_reached"),
        "quota_blocked"
    );
    assert_eq!(provider_error("401 unauthorized"), "blocked_auth");
    assert_eq!(provider_error("permission denied"), "blocked_permission");
    assert_eq!(provider_error("segfault"), "failed");
    assert!(is_stale_codex_session(
        &["Session not found".to_string()],
        b""
    ));
    assert!(!is_stale_codex_session(&["boom".to_string()], b"all good"));
}

#[test]
fn grok_and_muse_argv() {
    let grok = grok_argv(
        Path::new("/bin/grok"),
        "grok-4",
        Path::new("/ws"),
        Path::new("/tmp/prompt"),
        "sess-1",
        Path::new("/tmp/sock"),
        true,
    );
    assert_eq!(grok[grok.len() - 2], "--allow");
    assert_eq!(grok[grok.len() - 1], "Edit(*)");
    let muse = muse_argv(
        Path::new("/bin/muse"),
        "m1",
        Path::new("/ws"),
        Path::new("/p"),
        false,
    );
    assert_eq!(muse[muse.len() - 1], "--disable-write");
}
