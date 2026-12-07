//! Path, archive, and signature checks for Studio artifacts.

use super::super::limits::suffix_of;
use super::super::zip::{zip_read, zip_write};
use super::super::*;
#[cfg(feature = "server")]
use std::path::Path;
#[cfg(feature = "server")]
use std::time::Duration;

#[cfg(feature = "server")]
use forge_clients::process::{EnvPolicy, StdioPolicy, TimeoutPolicy};

#[test]
fn path_and_suffix_rules() {
    assert!(path_ok("game/index.html"));
    assert!(!path_ok("/abs"));
    assert!(!path_ok("a//b"));
    assert!(!path_ok("a b"));
    assert_eq!(suffix_of("x.tar.gz"), Some(".gz"));
    assert_eq!(suffix_of(".hidden"), None);
    assert_eq!(content_type("a/b.wasm"), Some("application/wasm"));
    assert_eq!(content_type("a/b.exe"), None);
}

#[test]
fn zip_round_trip() {
    let zip = zip_write(&[
        ("index.html".to_string(), b"<h1>hi</h1>".to_vec()),
        ("main.js".to_string(), b"void 0".to_vec()),
    ]);
    let read_back = zip_read(&zip, "index.html");
    assert_eq!(
        read_back,
        Some(b"<h1>hi</h1>".to_vec()),
        "zip hex: {}",
        zip.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    assert_eq!(zip_read(&zip, "missing"), None);
    assert_eq!(
        asset(&zip, "main.js").map(|(kind, _)| kind),
        Some("text/javascript; charset=utf-8".to_string())
    );
}

#[cfg(feature = "server")]
#[test]
fn signature_window() {
    let secret = b"studio-preview-secret-0123456789";
    let digest = sha256_hex(b"artifact");
    let token = sign(secret, &digest, Some(1_000));
    assert!(valid_signature(secret, &digest, &token, Some(1_000)));
    assert!(valid_signature(secret, &digest, &token, Some(1_900)));
    assert!(!valid_signature(secret, &digest, &token, Some(1_901)));
    assert!(!valid_signature(
        b"other-secret",
        &digest,
        &token,
        Some(1_000)
    ));
    assert!(!valid_signature(secret, &digest, "bad", Some(1_000)));
}

#[cfg(feature = "server")]
#[test]
fn read_archive_with_pins_git_hygiene_cap_and_timeout() {
    let double = forge_clients::process::boot::memory::MemoryProcessClient::new();
    double.push_exit(0, b"tar-bytes", b"");
    double.push_truncated(
        forge_clients::process::ExitStatus::Exited(0),
        vec![0u8; 16],
        Vec::new(),
        true,
        false,
    );
    double.push_timeout(Duration::from_secs(BUILD_SECONDS), true);
    double.push_exit(128, b"", b"");

    let ok = read_archive_with(&double, Path::new("/repo"), "abc123", "dist").unwrap();
    assert_eq!(ok, b"tar-bytes");

    let trunc = read_archive_with(&double, Path::new("/repo"), "abc123", "dist").unwrap_err();
    assert_eq!(trunc, "git archive exceeds limit");

    let timeout = read_archive_with(&double, Path::new("/repo"), "abc123", "dist").unwrap_err();
    assert_eq!(timeout, "git archive timed out");

    let fail = read_archive_with(&double, Path::new("/repo"), "abc123", "dist").unwrap_err();
    assert_eq!(fail, "git archive failed");

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 4);
    assert_eq!(
        recorded[0].argv,
        vec![
            "/usr/bin/git",
            "--no-optional-locks",
            "-C",
            "/repo",
            "archive",
            "--format=tar",
            "abc123",
            "--",
            "dist",
        ]
    );
    assert_eq!(
        recorded[0].stdio,
        StdioPolicy::Capture {
            max_stdout: Some(MAX_ARCHIVE),
            max_stderr: None,
            discard_stderr: true,
        }
    );
    assert_eq!(
        recorded[0].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(BUILD_SECONDS))
    );
    match &recorded[0].env {
        EnvPolicy::Cleared { retain, set } => {
            assert!(retain.is_empty());
            assert_eq!(
                set.get("GIT_TERMINAL_PROMPT").map(String::as_str),
                Some("0")
            );
            assert_eq!(
                set.get("GIT_CONFIG_GLOBAL").map(String::as_str),
                Some("/dev/null")
            );
        }
        other => panic!("expected cleared env, got {other:?}"),
    }
}
