use forge_clients::process::{ExitStatus, ProcessRequest, ProcessResponse};
use forge_core::io_client::IoClient;
use forge_host::portal_release_actor::config::{
    artifact_commands, artifact_commands_for_profile, canonical, decode, is_gate_ref, is_sha40,
    is_sha64, main_checks, safe_relative, sha, v3_main_checks, v3_main_phases, CORE, IDENTITY,
};
use forge_host::portal_release_actor::system::{call_request, run_command_with};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Default)]
struct ScriptedProc {
    responses: Mutex<VecDeque<ProcessResponse>>,
}

impl IoClient for ScriptedProc {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = forge_clients::process::ProcessError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(ProcessResponse {
                status: ExitStatus::Exited(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
                timed_out: false,
                stdout_truncated: false,
                stderr_truncated: false,
                cleanup_confirmed: true,
            }))
    }
}

#[test]
fn config_strict_json_canonical_sha_and_validators_work_offline() {
    let val: Value = json!({"b": 1, "a": 2});
    let enc = canonical(&val);
    assert_eq!(enc, br#"{"a":2,"b":1}"#);
    assert_eq!(sha(b"hello").len(), 64);

    assert!(decode(br#"{"a":1,"b":{"c":2}}"#).is_ok());
    assert!(decode(br#"{"a":1,"a":2}"#).is_err());
    assert!(decode(b"\xff\xfe").is_err());
    assert!(decode(br#"{"a": NaN}"#).is_err());

    assert_eq!(IDENTITY.len(), 9);
    assert_eq!(CORE.len(), 5);
    assert!(!main_checks().is_empty());
    assert!(!v3_main_phases().is_empty());
    assert!(!v3_main_checks().is_empty());
    assert!(!artifact_commands().is_empty());
    let _ = artifact_commands_for_profile("native");

    assert!(is_sha40(&"0".repeat(40)));
    assert!(!is_sha40("short"));
    assert!(is_sha64(&"a".repeat(64)));
    assert!(!is_sha64(&"A".repeat(64)));

    assert!(is_gate_ref(&"b".repeat(64)));
    assert!(is_gate_ref("forge-sdlc-jenkins-v3:main"));
    assert!(is_gate_ref("forge-sdlc-jenkins-v4:branch/feature_agy"));
    assert!(!is_gate_ref("bad:main"));
    assert!(!is_gate_ref("forge-sdlc-jenkins-v1:branch/-bad"));

    assert_eq!(safe_relative(&json!("app.wasm")).unwrap(), "app.wasm");
    assert!(safe_relative(&json!("../escape")).is_err());
    assert!(safe_relative(&json!("/abs")).is_err());
    assert!(safe_relative(&json!(123)).is_err());
}

#[test]
fn system_call_request_and_run_command_with_enforce_bounds() {
    assert!(call_request(&["echo".into()], 0.0, None).is_err());
    assert!(call_request(&["echo".into()], f64::NAN, None).is_err());
    let req = call_request(&["echo".into(), "ok".into()], 5.0, Some(b"in")).unwrap();
    assert_eq!(req.argv, vec!["echo", "ok"]);

    let proc = ScriptedProc::default();
    proc.responses.lock().unwrap().push_back(ProcessResponse {
        status: ExitStatus::Exited(0),
        stdout: b"ready\n".to_vec(),
        stderr: Vec::new(),
        timed_out: false,
        stdout_truncated: false,
        stderr_truncated: false,
        cleanup_confirmed: true,
    });
    let out = run_command_with(&proc, &["systemctl".into()], 5.0, None).unwrap();
    assert_eq!(out, b"ready\n");

    proc.responses.lock().unwrap().push_back(ProcessResponse {
        status: ExitStatus::Exited(3),
        stdout: Vec::new(),
        stderr: b"denied".to_vec(),
        timed_out: false,
        stdout_truncated: false,
        stderr_truncated: false,
        cleanup_confirmed: true,
    });
    assert!(run_command_with(&proc, &["systemctl".into()], 5.0, None).is_err());
}
