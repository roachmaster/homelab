use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, Transient};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct ScriptedExchange {
    expected: RuntimeRequest,
    response: Result<Value, ForgeError>,
}

struct ScriptedState {
    exchanges: VecDeque<ScriptedExchange>,
    recorded: Vec<RuntimeRequest>,
}

#[derive(Clone)]
struct ScriptedForgeClient {
    state: Arc<Mutex<ScriptedState>>,
}

impl ScriptedForgeClient {
    fn new(exchanges: Vec<(RuntimeRequest, Result<Value, ForgeError>)>) -> Self {
        let exchanges = exchanges
            .into_iter()
            .map(|(expected, response)| ScriptedExchange { expected, response })
            .collect();
        Self {
            state: Arc::new(Mutex::new(ScriptedState {
                exchanges,
                recorded: Vec::new(),
            })),
        }
    }

    fn recorded(&self) -> Vec<RuntimeRequest> {
        self.state.lock().unwrap().recorded.clone()
    }

    fn remaining(&self) -> usize {
        self.state.lock().unwrap().exchanges.len()
    }
}

impl IoClient for ScriptedForgeClient {
    type Request = RuntimeRequest;
    type Response = Value;
    type Error = ForgeError;

    fn execute(&self, request: RuntimeRequest) -> Result<Value, ForgeError> {
        let mut state = self.state.lock().unwrap();
        let index = state.recorded.len();
        state.recorded.push(request.clone());
        let exchange = state
            .exchanges
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected runtime request at index {index}: {request:?}"));
        assert_eq!(
            request, exchange.expected,
            "runtime request mismatch at index {index}"
        );
        exchange.response
    }
}

struct ScriptedClientFactory {
    client: ScriptedForgeClient,
}

impl Factory<ScriptedForgeClient> for ScriptedClientFactory {
    type Error = Infallible;

    fn create(&self) -> Result<ScriptedForgeClient, Infallible> {
        Ok(self.client.clone())
    }
}

fn current_identity() -> (u32, u32) {
    (
        driver_nix::unistd::geteuid().as_raw(),
        driver_nix::unistd::getegid().as_raw(),
    )
}

#[cfg(target_os = "macos")]
const WC_STDOUT: &str = "       2 notes.txt\n";
#[cfg(not(target_os = "macos"))]
const WC_STDOUT: &str = "2 notes.txt\n";

fn owned_count_lines_case() -> Case {
    let mut files = BTreeMap::new();
    files.insert("notes.txt".to_string(), "plan\nforge\n".to_string());
    Case {
        id: "count-lines".to_string(),
        task: "Print the line count.".to_string(),
        files,
        reference: "wc -l notes.txt".to_string(),
        stdout: WC_STDOUT.to_string(),
    }
}

#[test]
fn cases_yaml_parses_block_scalars() {
    let directory = std::env::temp_dir().join(format!("forge-driver-cases-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("cases.yaml");
    let escaped_stdout = WC_STDOUT.replace('\n', "\\n");
    std::fs::write(
        &path,
        format!(
            "- id: count-lines\n  task: Print the line count.\n  files:\n    notes.txt: |\n      plan\n      forge\n  reference: wc -l notes.txt\n  stdout: \"{escaped_stdout}\"\n"
        ),
    )
    .unwrap();
    let cases = load_cases(&path).unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].files["notes.txt"], "plan\nforge\n");
    assert_eq!(cases[0].stdout, WC_STDOUT);
    let fixtures = directory.join("fixtures");
    std::fs::create_dir(&fixtures).unwrap();
    check_fixtures(&cases, &fixtures, current_identity()).unwrap();
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn stamp_shape() {
    let stamp = utc_stamp();
    assert_eq!(stamp.len(), 16);
    assert!(stamp.ends_with('Z'));
}

#[test]
fn benchmark_lifecycle_persists_ledger_and_summary() {
    let temp = TempDir::new("forge-driver-lifecycle");
    let fixtures = temp.path().join("fixtures");
    let destination = temp.path().join("runs");
    std::fs::create_dir(&fixtures).unwrap();

    let case = owned_count_lines_case();
    let cases = vec![case.clone()];
    let identity = current_identity();
    check_fixtures(&cases, &fixtures, identity).unwrap();

    let model = "qwen2.5-coder-7b";
    let stopped = json!({"state": "stopped"});
    let ready = json!({"state": "ready", "model": model});
    let expected_completion = RuntimeRequest::new(
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": model,
            "messages": [
                {"role": "system", "content": SYSTEM},
                {
                    "role": "user",
                    "content": format!("{} Available files: notes.txt.", case.task),
                },
            ],
            "temperature": 0.0,
            "max_tokens": 512,
            "stream": false,
        })),
    );
    let usage = json!({
        "prompt_tokens": 12,
        "completion_tokens": 5,
        "total_tokens": 17,
    });
    let expected_requests = vec![
        RuntimeRequest::new("GET", "/v1/runtime", None),
        RuntimeRequest::new("GET", "/v1/models", None),
        RuntimeRequest::new("GET", "/v1/runtime", None),
        RuntimeRequest::new("PUT", "/v1/runtime", Some(json!({"model": model}))),
        RuntimeRequest::new("GET", "/v1/runtime", None),
        expected_completion,
        RuntimeRequest::new("GET", "/v1/runtime", None),
        RuntimeRequest::new("DELETE", "/v1/runtime", None),
        RuntimeRequest::new("GET", "/v1/runtime", None),
    ];
    let client = ScriptedForgeClient::new(vec![
        (expected_requests[0].clone(), Ok(stopped.clone())),
        (
            expected_requests[1].clone(),
            Ok(json!({"data": [{"id": model}]})),
        ),
        (expected_requests[2].clone(), Ok(stopped.clone())),
        (expected_requests[3].clone(), Ok(ready.clone())),
        (expected_requests[4].clone(), Ok(ready.clone())),
        (
            expected_requests[5].clone(),
            Ok(json!({
                "choices": [{
                    "message": {"content": "wc -l notes.txt"},
                    "finish_reason": "stop",
                }],
                "usage": usage.clone(),
            })),
        ),
        (expected_requests[6].clone(), Ok(ready)),
        (expected_requests[7].clone(), Ok(stopped.clone())),
        (expected_requests[8].clone(), Ok(stopped.clone())),
    ]);
    let provider = Transient::new(ScriptedClientFactory {
        client: client.clone(),
    });

    let status = run_benchmark_with_provider::<_, ScriptedForgeClient>(
        &provider,
        &[model.to_string()],
        &destination,
        &cases,
        &fixtures,
        identity,
    )
    .unwrap();

    assert_eq!(status, 0);
    assert_eq!(client.remaining(), 0);
    assert_eq!(client.recorded(), expected_requests);

    let run_dirs: Vec<PathBuf> = std::fs::read_dir(&destination)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(run_dirs.len(), 1);
    let run_dir = &run_dirs[0];

    let ledger_text = std::fs::read_to_string(run_dir.join("results.jsonl")).unwrap();
    let ledger_lines: Vec<&str> = ledger_text.lines().collect();
    assert_eq!(ledger_lines.len(), 1);
    let row: Value = serde_json::from_str(ledger_lines[0]).unwrap();
    assert_eq!(row["model"], json!(model));
    assert_eq!(row["case"], json!("count-lines"));
    assert_eq!(row["expected_stdout"], json!(WC_STDOUT));
    assert_eq!(row["finish_reason"], json!("stop"));
    assert_eq!(row["usage"], usage);
    assert_eq!(row["command"], json!("wc -l notes.txt"));
    assert_eq!(row["result"], json!("passed"));
    assert_eq!(row["status"], json!(0));
    assert_eq!(row["stdout"], json!(WC_STDOUT));
    assert_eq!(row["stderr"], json!(""));
    assert!(row["seconds"].as_f64().is_some_and(|secs| secs >= 0.0));

    let summary_text = std::fs::read_to_string(run_dir.join("summary.json")).unwrap();
    let summary: Value = serde_json::from_str(&summary_text).unwrap();
    assert_eq!(summary["initial_runtime"], stopped);
    assert_eq!(summary["restored_runtime"], stopped);
    assert_eq!(summary["cases_per_model"], json!(1));
    assert!(summary.get("restore_error").is_none());
    assert_eq!(
        summary["models"],
        json!({
            model: {
                "passed": 1,
                "total": 1,
                "accuracy": 1.0,
                "outcomes": {
                    "passed": 1,
                },
            },
        })
    );
}

#[test]
fn missing_model_rejects_before_filesystem_writes() {
    let temp = TempDir::new("forge-driver-missing-model");
    let fixtures = temp.path().join("fixtures");
    let destination = temp.path().join("runs");
    std::fs::create_dir(&fixtures).unwrap();

    let cases = vec![owned_count_lines_case()];
    let identity = current_identity();
    check_fixtures(&cases, &fixtures, identity).unwrap();

    let expected_requests = vec![
        RuntimeRequest::new("GET", "/v1/runtime", None),
        RuntimeRequest::new("GET", "/v1/models", None),
    ];
    let client = ScriptedForgeClient::new(vec![
        (
            expected_requests[0].clone(),
            Ok(json!({"state": "stopped"})),
        ),
        (
            expected_requests[1].clone(),
            Ok(json!({"data": [{"id": "qwen2.5-coder-7b"}]})),
        ),
    ]);
    let provider = Transient::new(ScriptedClientFactory {
        client: client.clone(),
    });

    assert!(!destination.exists());
    let error = run_benchmark_with_provider::<_, ScriptedForgeClient>(
        &provider,
        &["qwen2.5-coder-7b".to_string(), "gpt-oss-20b".to_string()],
        &destination,
        &cases,
        &fixtures,
        identity,
    )
    .unwrap_err();

    assert_eq!(
        error,
        ForgeError("Unavailable models: gpt-oss-20b".to_string())
    );
    assert!(!destination.exists());
    assert_eq!(client.remaining(), 0);
    assert_eq!(client.recorded(), expected_requests);
}
