#![cfg(unix)]

//! Offline tests for `forge-agent-driver` CLI argument validation, `benchmark::load_cases`,
//! `RuntimeRequest`, `ForgeError`, and registration.

use forge_agent::driver::benchmark::{load_cases, ForgeError, RuntimeRequest};
use serde_json::json;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

#[test]
fn forge_agent_driver_cli_and_benchmark_helpers_work_offline() {
    let bin = env!("CARGO_BIN_EXE_forge-agent-driver");
    for args in [
        vec!["--unknown"],
        vec!["--model"],
        vec!["--results"],
        vec!["--check"],
        vec!["--model", "gpt-oss-20b", "--results", "/tmp/out"],
    ] {
        let out = Command::new(bin)
            .stdin(Stdio::null())
            .args(&args)
            .output()
            .unwrap();
        assert!(!out.status.success());
    }

    let dir = temp_dir("forge-drv-off");
    std::fs::create_dir_all(&dir).unwrap();
    let cases_path = dir.join("cases.yaml");
    std::fs::write(
        &cases_path,
        r#"- id: c1
  task: count lines
  files:
    sample.txt: "a\nb\n"
  reference: "wc -l sample.txt"
  stdout: "2 sample.txt\n"
"#,
    )
    .unwrap();
    let cases = load_cases(&cases_path).unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].id, "c1");
    assert!(load_cases(&dir.join("missing.yaml")).is_err());

    let req = RuntimeRequest::new("POST", "/v1/chat", Some(json!({"q": 1})));
    assert_eq!(req.method, "POST");
    let err = ForgeError("boom".into());
    assert_eq!(err.to_string(), "boom");

    let _ = std::fs::remove_dir_all(&dir);
}
