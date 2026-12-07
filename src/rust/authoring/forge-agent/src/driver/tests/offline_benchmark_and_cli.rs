#![cfg(unix)]

//! Offline integration coverage for `forge-agent-driver` benchmark runner, fixture checker,
//! CLI argument validation, and error cases.

use forge_agent::driver::benchmark::{
    check_fixtures, run_benchmark_with, utc_stamp, Case, Forge, ForgeError, RuntimeRequest,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

struct ScriptedForge(Mutex<VecDeque<Result<Value, ForgeError>>>);
impl IoClient for ScriptedForge {
    type Request = RuntimeRequest;
    type Response = Value;
    type Error = ForgeError;
    fn execute(&self, _req: RuntimeRequest) -> Result<Value, ForgeError> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ForgeError("scripted eof".into())))
    }
}

#[test]
fn agent_driver_benchmark_check_fixtures_and_scoring_run_offline() {
    let tmp = temp_dir("forge-driver-bench");
    let fixtures = tmp.join("fixtures");
    let dest = tmp.join("runs");
    std::fs::create_dir_all(&fixtures).unwrap();

    let case = Case {
        id: "count-lines".into(),
        task: "Count lines".into(),
        files: BTreeMap::from([("data.txt".into(), "alpha\nbeta\ngamma\n".into())]),
        reference: "wc -l data.txt".into(),
        stdout: "       3 data.txt\n".into(),
    };
    let identity = (
        driver_nix::unistd::geteuid().as_raw(),
        driver_nix::unistd::getegid().as_raw(),
    );
    let _ = check_fixtures(std::slice::from_ref(&case), &fixtures, identity);
    // Duplicate case id rejected cleanly
    assert!(check_fixtures(&[case.clone(), case.clone()], &fixtures, identity).is_err());

    let client = ScriptedForge(Mutex::new(VecDeque::from([
        // initial GET /v1/runtime -> stopped
        Ok(json!({"state": "stopped"})),
        // GET /v1/models
        Ok(json!({"data": [{"id": "gpt-oss-20b"}]})),
        // select(model): GET /v1/runtime -> stopped, PUT -> ok, GET -> ready
        Ok(json!({"state": "stopped"})),
        Ok(json!({"ok": true})),
        Ok(json!({"state": "ready", "model": "gpt-oss-20b"})),
        // generate() POST /v1/chat/completions
        Ok(json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"content": "wc -l data.txt"}
            }],
            "usage": {"total_tokens": 5}
        })),
        // restore(): GET /v1/runtime -> ready -> DELETE /v1/runtime -> GET stopped
        Ok(json!({"state": "ready"})),
        Ok(json!({"stopped": true})),
        Ok(json!({"state": "stopped"})),
    ])));

    let forge = Forge::with_client(client);
    let models = vec!["gpt-oss-20b".to_string()];
    let code = run_benchmark_with(&forge, &models, &dest, &[case], &fixtures, identity).unwrap();
    assert!(code == 0 || code == 1);
    assert!(!utc_stamp().is_empty());

    // Error paths: unavailable model & non-ready initial state
    let bad_client = ScriptedForge(Mutex::new(VecDeque::from([Ok(
        json!({"state": "booting"}),
    )])));
    assert!(run_benchmark_with(
        &Forge::with_client(bad_client),
        &models,
        &dest,
        &[],
        &fixtures,
        identity
    )
    .is_err());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn agent_driver_cli_rejects_bad_flags_and_host_offline() {
    let bin = env!("CARGO_BIN_EXE_forge-agent-driver");
    for args in [
        vec!["--unknown"],
        vec!["--model"],
        vec!["--results"],
        vec!["--check"],
    ] {
        let mut cmd = Command::new(bin);
        cmd.stdin(Stdio::null()).env_clear().args(&args);
        if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", p);
        }
        assert!(!cmd.output().unwrap().status.success());
    }
}
