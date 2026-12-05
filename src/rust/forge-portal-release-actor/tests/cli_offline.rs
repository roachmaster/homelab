use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn portal_release_actor_binary_fails_closed_non_root_and_bad_args() {
    let bin = env!("CARGO_BIN_EXE_forge-portal-release-actor");
    for args in [
        vec![],
        vec!["plan"],
        vec!["plan", "rel-1"],
        vec!["bogus", "rel-1"],
    ] {
        let mut child = Command::new(bin)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(mut sin) = child.stdin.take() {
            let _ = sin.write_all(b"{}");
        }
        let out = child.wait_with_output().unwrap();
        assert!(!out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("\"status\":\"unavailable\""));
    }
}
