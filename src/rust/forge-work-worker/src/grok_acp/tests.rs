use super::*;
use serde_json::{json, Value};
use std::os::unix::fs::symlink;

const SID: &str = "00000000-0000-4000-8000-000000000041";

fn tempdir(tag: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("forge-acp-{tag}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn tool(name: &str, raw: Value) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": "call-1", "rawInput": raw,
           "_meta": {"x.ai/tool": {"version": 1, "namespace": "grok_build", "name": name}}})
}

fn initialize(transport: &mut GrokAcpTransport) -> (Value, Value, Value) {
    let first: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(first["method"], "initialize");
    transport
        .feed(&wire(&json!({"jsonrpc": "2.0", "id": "host-initialize",
                            "result": {"protocolVersion": 1}})))
        .unwrap();
    let new: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(new["params"], json!({"cwd": WORKSPACE, "mcpServers": []}));
    transport
        .feed(&wire(&json!({"jsonrpc": "2.0", "id": "host-new",
                            "result": {"sessionId": SID}})))
        .unwrap();
    let prompt: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(prompt["params"]["sessionId"], SID);
    (first, new, prompt)
}

fn update(transport: &mut GrokAcpTransport, value: Value) -> Result<Vec<u8>, String> {
    transport.feed(&wire(&json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": SID, "update": value}})))
}

fn permission(
    transport: &mut GrokAcpTransport,
    call: &Value,
    options: Option<Value>,
) -> Result<Vec<u8>, String> {
    let options = options.unwrap_or_else(|| {
        json!([
            {"optionId": "native-allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "native-reject", "name": "Reject once", "kind": "reject_once"},
            {"optionId": "native-always", "name": "Always", "kind": "allow_always"},
        ])
    });
    transport.feed(&wire(&json!({"jsonrpc": "2.0", "id": "permission-1",
        "method": "session/request_permission",
        "params": {"sessionId": SID, "toolCall": call, "options": options}})))
}

fn plan_permissions(root: &Path) -> (Permissions, PathBuf) {
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("file"), "source").unwrap();
    let note = root.join("approved-plan.md");
    std::fs::write(&note, "immutable plan").unwrap();
    let paths = NativePaths::new(
        workspace.clone(),
        vec![(format!("{STATE}/approved-plan.md"), note)],
        Vec::new(),
    );
    (Permissions::new("plan", paths, true).unwrap(), workspace)
}

#[test]
fn compound_read_only_git_is_admitted() {
    let root = tempdir("compound");
    let (plan, _) = plan_permissions(&root);
    let command = "git status --short --branch && echo \\\"---BRANCH---\\\" && git branch --show-current && echo \\\"---HEAD---\\\" && git rev-parse HEAD && echo \\\"---LOG---\\\" && git log -5 --oneline && echo \\\"---WORKTREES---\\\" && git worktree list";
    assert!(plan.terminal(Some(&json!(command)), None));
    assert!(plan.admit(&tool(
        "run_terminal_command",
        json!({"command": command, "description": "read inventory"})
    )));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn shell_writes_substitutions_and_unknown_tools_rejected() {
    let root = tempdir("reject");
    let (plan, _) = plan_permissions(&root);
    for command in [
        "git status && git push",
        "git branch feature/evil",
        "git commit -am x",
        "git log --output=/tmp/leak",
        "git -c core.fsmonitor=evil status",
        "git status; touch x",
        "git status > /tmp/out",
        "git status | cat",
        "git status && $(id)",
        "git status && `id`",
        "git status &",
        "env git status",
        "sh -c \"git status\"",
        "cd /tmp && git status",
        "git status\nrm -rf x",
        "python3 -c print(1)",
        "curl https://example.com",
        "cargo test",
    ] {
        assert!(!plan.terminal(Some(&json!(command)), None), "{command}");
    }
    assert!(!plan.terminal(Some(&json!("git status")), Some(&json!("/tmp"))));
    for name in [
        "MCPTool",
        "mcp__read",
        "spawn_subagent",
        "web_search",
        "unknown",
    ] {
        assert!(!plan.admit(&tool(name, json!({"path": "file"}))), "{name}");
    }
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn shell_expansion_cannot_inject_rg_operands() {
    let root = tempdir("rg");
    let (plan, _) = plan_permissions(&root);
    for expression in ["*", "?", "[fl]*", "{file,linked-note}", "~", "@(file)"] {
        for quoted in [
            expression.to_string(),
            format!("'{expression}'"),
            format!("\"{expression}\""),
        ] {
            assert!(
                !plan.terminal(Some(&json!(format!("rg -n -- {quoted}"))), None),
                "{quoted}"
            );
        }
    }
    assert!(plan.terminal(Some(&json!("rg -n -- source")), None));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn native_paths_notes_and_symlinks_are_scoped() {
    let root = tempdir("paths");
    let (plan, workspace) = plan_permissions(&root);
    assert!(plan.admit(&tool(
        "read_file",
        json!({"target_file": "file", "limit": 100})
    )));
    assert!(plan.admit(&tool(
        "read_file",
        json!({"target_file": format!("{STATE}/approved-plan.md")})
    )));
    for path in [
        format!("{STATE}/home/.grok/auth.json"),
        format!("{STATE}/prompt.txt"),
        "../outside".to_string(),
        "/etc/passwd".to_string(),
        ".git/config".to_string(),
    ] {
        assert!(
            !plan.admit(&tool("read_file", json!({"target_file": path}))),
            "{path}"
        );
    }
    symlink(root.join("approved-plan.md"), workspace.join("link")).unwrap();
    assert!(!plan.admit(&tool("read_file", json!({"target_file": "link"}))));
    assert!(!plan.admit(&tool(
        "read_file",
        json!({"target_file": "file", "path": "/etc/passwd"})
    )));
    let mut fake = tool("read_file", json!({"target_file": "file"}));
    fake["_meta"]["x.ai/tool"]["namespace"] = json!("mcp");
    assert!(!plan.admit(&fake));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn report_helper_and_implementation_capability() {
    let root = tempdir("helper");
    let (plan, _) = plan_permissions(&root);
    let command = format!("{STATE}/forge-report-progress plan 'Inspect current baseline'");
    assert!(plan.terminal(Some(&json!(command)), None));
    let no_progress = Permissions::new("plan", plan.paths.clone(), false).unwrap();
    assert!(!no_progress.terminal(Some(&json!(command)), None));
    assert!(!plan.terminal(Some(&json!(format!("{command} && git push"))), None));
    assert!(!plan.terminal(Some(&json!(format!("python3 {STATE}/other.py"))), None));
    assert!(!plan.admit(&tool(
        "write",
        json!({"file_path": "file", "contents": "edit"})
    )));
    let implementation = Permissions::new("implement", plan.paths.clone(), false).unwrap();
    assert!(implementation.admit(&tool(
        "write",
        json!({"file_path": "new", "contents": "edit"})
    )));
    assert!(implementation.admit(&tool(
        "search_replace",
        json!({"path": "file", "old_string": "source", "new_string": "edit"})
    )));
    assert!(!implementation.admit(&tool(
        "write",
        json!({"path": "file", "file_path": "/etc/outside", "contents": "edit"})
    )));
    assert!(implementation.terminal(Some(&json!("cargo test --offline --locked")), None));
    assert!(!implementation.terminal(Some(&json!("cargo test --config core.x=y")), None));
    assert!(!implementation.terminal(
        Some(&json!("cargo test --manifest-path /tmp/Cargo.toml")),
        None
    ));
    assert!(!implementation.terminal(Some(&json!("cargo publish")), None));
    assert!(!implementation.admit(&tool(
        "write",
        json!({"file_path": format!("{STATE}/home/.grok/config.toml"), "contents": "x"})
    )));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn git_executable_config_is_not_approved() {
    let root = tempdir("gitconfig");
    let (plan, workspace) = plan_permissions(&root);
    let config = root.join("config");
    let scoped = Permissions::new(
        "plan",
        NativePaths::new(workspace, Vec::new(), vec![config.clone()]),
        false,
    )
    .unwrap();
    std::fs::write(&config, "[core]\n bare = true\n").unwrap();
    assert!(scoped.terminal(Some(&json!("git status")), None));
    for content in [
        "[core]\n fsmonitor = evil\n",
        "[include]\n path = /tmp/evil\n",
        "[core] fsmonitor = /tmp/fixture-never-executed\n",
        "[filter \"demo\"]\n clean = /tmp/fixture-never-executed\n",
        "[log]\n showSignature = true\n[gpg]\n program = /tmp/fixture-never-executed\n",
        "[core]\n attributesFile = /tmp/fixture-never-read\n",
        "[diff \"x\"]\n textconv = evil\n",
        "[alias]\n status = !evil\n",
    ] {
        std::fs::write(&config, content).unwrap();
        assert!(
            !scoped.terminal(Some(&json!("git status")), None),
            "{content}"
        );
    }
    let _ = plan;
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn git_common_config_bound_for_bare_and_legacy_worktrees() {
    let root = tempdir("gitdirs");
    for common in [root.join("owned.git"), root.join("canonical/.git")] {
        let directory = common.join("worktrees/task");
        let (config, worktree, system) = git_config_paths(&directory).unwrap();
        assert_eq!(config, common.join("config"));
        assert_eq!(worktree, directory.join("config.worktree"));
        assert_eq!(system, PathBuf::from("/etc/gitconfig"));
    }
    assert!(git_config_paths(&root.join("arbitrary")).is_err());
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn implementation_tools_do_not_enable_publish() {
    let root = tempdir("impl");
    let (plan, _) = plan_permissions(&root);
    let implement = Permissions::new("implement", plan.paths.clone(), false).unwrap();
    for command in [
        "make ci-preflight",
        "python3 -B -m unittest test_example -q",
        "cargo check --offline",
        "python3 -B -m unittest discover -s src/resources/deploy/mission-control/agent-runner -p test_example.py -q",
        "python3 -B src/resources/deploy/mission-control/backend-suites.py --scope branch",
    ] {
        assert!(implement.terminal(Some(&json!(command)), None), "{command}");
        assert!(!plan.terminal(Some(&json!(command)), None), "{command}");
    }
    for command in [
        "make deploy",
        "python3 -B script.py",
        "python3 -B -m unittest /tmp/test.py",
        "cargo run",
        "cargo test && git push",
        "make ci-preflight NETWORK=on",
    ] {
        assert!(
            !implement.terminal(Some(&json!(command)), None),
            "{command}"
        );
    }
    std::fs::remove_dir_all(root).ok();
}

fn make_transport() -> GrokAcpTransport {
    let paths = NativePaths::new(PathBuf::from("/nonexistent"), Vec::new(), Vec::new());
    let permissions = Permissions::new("plan", paths, false).unwrap();
    GrokAcpTransport::new("Bound task", permissions).unwrap()
}

#[test]
fn initialize_session_prompt_shape() {
    let mut transport = make_transport();
    let (first, new, prompt) = initialize(&mut transport);
    assert_eq!(first["params"]["clientCapabilities"]["terminal"], false);
    assert_eq!(
        first["params"]["clientCapabilities"]["fs"],
        json!({"readTextFile": false, "writeTextFile": false})
    );
    assert!(new["params"].get("_meta").is_none());
    assert_eq!(new["params"]["mcpServers"], json!([]));
    let text = prompt["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(text.contains("CONTROLLER PERMISSION BOUNDARY"));
}

#[test]
fn partial_messages_and_result_output_only() {
    let mut transport = make_transport();
    initialize(&mut transport);
    let raw = wire(&json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": SID, "update": {"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "Public answer"}}}}));
    let mut output = Vec::new();
    for byte in &raw {
        output.extend(transport.feed(&[*byte]).unwrap());
    }
    let event: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(event, json!({"type": "text", "data": "Public answer"}));
    let silent = update(
        &mut transport,
        json!({"sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": "private prompt echo"}}),
    )
    .unwrap();
    assert!(silent.is_empty());
    let terminal = transport
        .feed(&wire(&json!({"jsonrpc": "2.0", "id": "host-prompt",
                            "result": {"stopReason": "end_turn"}})))
        .unwrap();
    let event: Value = serde_json::from_slice(&terminal).unwrap();
    assert_eq!(event["sessionId"], SID);
    assert!(event["usage"].is_null());
    transport.eof().unwrap();
    assert!(transport.feed(&raw).is_err());
}

#[test]
fn denial_selects_reject_once_and_turn_continues() {
    let mut transport = make_transport();
    initialize(&mut transport);
    let call = tool("run_terminal_command", json!({"command": "git push"}));
    update(&mut transport, call.clone()).unwrap();
    permission(&mut transport, &call, None).unwrap();
    let reply: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(
        reply["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "native-reject"})
    );
    assert!(reply["result"]["_meta"]["homelab/permission"]
        .as_str()
        .unwrap()
        .contains("Do not use shell"));
    assert!(!transport.complete);
    let output = update(
        &mut transport,
        json!({"sessionUpdate": "agent_message_chunk",
        "content": {"type": "text", "text": "Useful alternative"}}),
    )
    .unwrap();
    assert!(String::from_utf8_lossy(&output).contains("Useful alternative"));
}

#[test]
fn allow_once_only_by_provided_option_identity() {
    let mut transport = make_transport();
    initialize(&mut transport);
    let call = tool("run_terminal_command", json!({"command": "git status"}));
    update(&mut transport, call.clone()).unwrap();
    permission(
        &mut transport,
        &call,
        Some(json!([
            {"optionId": "opaque-42", "name": "Once", "kind": "allow_once"},
            {"optionId": "bad-always", "name": "Always", "kind": "allow_always"},
        ])),
    )
    .unwrap();
    let reply: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(
        reply["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "opaque-42"})
    );
}

#[test]
fn permission_identity_change_and_missing_option_fail() {
    // Changed rawInput at permission time.
    let mut transport = make_transport();
    initialize(&mut transport);
    let call = tool("run_terminal_command", json!({"command": "git status"}));
    update(&mut transport, call.clone()).unwrap();
    let changed = tool("run_terminal_command", json!({"command": "git push"}));
    // A changed command is not an identity break: the proof fails
    // and the answer is reject_once, not a protocol error.
    permission(&mut transport, &changed, None).unwrap();
    let reply: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(
        reply["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "native-reject"})
    );
    assert!(reply["result"]["_meta"]["homelab/permission"]
        .as_str()
        .unwrap()
        .contains("Do not use shell"));
    // No allow/reject-once option for the wanted kind.
    let mut transport = make_transport();
    initialize(&mut transport);
    update(&mut transport, call.clone()).unwrap();
    assert!(permission(
        &mut transport,
        &call,
        Some(json!([{"optionId": "x", "name": "Always", "kind": "allow_always"}]))
    )
    .is_err());
    // A changed rawInput in an update is discarded progress data:
    // it neither errors nor lends the original any new arguments.
    let mut transport = make_transport();
    initialize(&mut transport);
    update(&mut transport, call.clone()).unwrap();
    let silent = update(
        &mut transport,
        json!({"sessionUpdate": "tool_call_update",
        "toolCallId": "call-1", "rawInput": {"command": "git push"}}),
    )
    .unwrap();
    assert!(silent.is_empty());
    // Status metadata may progress without changing identity.
    let mut transport = make_transport();
    initialize(&mut transport);
    update(&mut transport, call.clone()).unwrap();
    let silent = update(
        &mut transport,
        json!({"sessionUpdate": "tool_call_update",
        "toolCallId": "call-1", "status": "failed",
        "_meta": {"toolNotRun": "cancelled"}}),
    )
    .unwrap();
    assert!(silent.is_empty());
    let changed = json!({"sessionUpdate": "tool_call_update", "toolCallId": "call-1",
        "_meta": {"x.ai/tool": {"name": "write"}}});
    assert!(update(&mut transport, changed).is_err());
}

#[test]
fn descriptor_proves_terminal_arguments_and_mismatch_rejects() {
    let call = tool(
        "run_terminal_command",
        json!({"command": "git status", "description": "read inventory"}),
    );
    let descriptor = |command: &str| {
        json!({"toolCallId": "call-1",
               "_meta": {"x.ai/tool": {"version": 1, "namespace": "grok_build",
                   "name": "run_terminal_command",
                   "input": {"command": command, "description": "read inventory"}}}})
    };
    // A complete descriptor reconstructing the captured args
    // admits, even with no rawInput in the permission request.
    let mut transport = make_transport();
    initialize(&mut transport);
    update(&mut transport, call.clone()).unwrap();
    permission(&mut transport, &descriptor("git status"), None).unwrap();
    let reply: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(
        reply["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "native-allow"})
    );
    // The same descriptor naming a different command proves
    // nothing: reject_once.
    let mut transport = make_transport();
    initialize(&mut transport);
    update(&mut transport, call.clone()).unwrap();
    permission(&mut transport, &descriptor("git push"), None).unwrap();
    let reply: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(
        reply["result"]["outcome"],
        json!({"outcome": "selected", "optionId": "native-reject"})
    );
}

#[test]
fn descriptor_and_tagged_variants_prove_captured_input() {
    let previous = |name: &str, raw: Value| {
        json!({"toolCallId": "call-1", "rawInput": raw,
               "_meta": {"x.ai/tool": {"version": 1, "namespace": "grok_build",
                   "name": name}}})
    };
    let notes: Vec<String> = Vec::new();
    // Tagged Bash equivalent with its observed defaults.
    let terminal = previous("run_terminal_command", json!({"command": "git status"}));
    let tagged = json!({"toolCallId": "call-1",
        "rawInput": {"variant": "Bash", "command": "git status", "is_background": false}});
    assert!(same_tool_input(&terminal, &tagged, &notes));
    let background = json!({"toolCallId": "call-1",
        "rawInput": {"variant": "Bash", "command": "git status", "is_background": true}});
    assert!(!same_tool_input(&terminal, &background, &notes));
    let extra = json!({"toolCallId": "call-1",
        "rawInput": {"variant": "Bash", "command": "git status",
                     "is_background": false, "extra": 1}});
    assert!(!same_tool_input(&terminal, &extra, &notes));
    // JSON types are part of the proof: true is not 1.
    let read = previous("read_file", json!({"target_file": "a.rs", "limit": 1}));
    let aliased = json!({"toolCallId": "call-1",
        "rawInput": {"target_file": "a.rs", "limit": true}});
    assert!(!same_tool_input(&read, &aliased, &notes));
    // A read descriptor normalizes the path against the symbolic
    // workspace root; it cannot redirect outside it, omit a
    // captured argument, or borrow a note path it was not given.
    let read = previous(
        "read_file",
        json!({"target_file": "src/main.rs", "offset": 0, "limit": 10}),
    );
    let described = |input: Value| {
        json!({"toolCallId": "call-1",
               "_meta": {"x.ai/tool": {"version": 1, "namespace": "grok_build",
                   "name": "read_file", "input": input}}})
    };
    assert!(same_tool_input(
        &read,
        &described(json!({"path": "/run/forge-coding-workspace/src/main.rs",
                          "offset": 0, "limit": 10})),
        &notes
    ));
    assert!(!same_tool_input(
        &read,
        &described(json!({"path": "/etc/passwd", "offset": 0, "limit": 10})),
        &notes
    ));
    assert!(!same_tool_input(
        &read,
        &described(json!({"path": "/run/forge-coding-workspace/src/main.rs",
                          "offset": 0})),
        &notes
    ));
    let note = "/run/forge-coding-attempt/approved-plan.md";
    let note_read = previous("read_file", json!({"target_file": note}));
    let note_described = described(json!({"path": note}));
    assert!(!same_tool_input(&note_read, &note_described, &notes));
    assert!(same_tool_input(
        &note_read,
        &note_described,
        &[note.to_string()]
    ));
    // Unknown authority fields in the request metadata fail closed.
    let mut unknown = described(json!({"path": "/run/forge-coding-workspace/src/main.rs",
                                       "offset": 0, "limit": 10}));
    unknown["_meta"]["surprise"] = json!(true);
    assert!(!same_tool_input(&read, &unknown, &notes));
}

#[test]
fn initial_native_metadata_is_validated() {
    let mut transport = make_transport();
    initialize(&mut transport);
    let partial = json!({"sessionUpdate": "tool_call", "toolCallId": "call-9",
        "rawInput": {"command": "git status"},
        "_meta": {"x.ai/tool": {"name": "run_terminal_command"}}});
    assert!(update(&mut transport, partial)
        .unwrap_err()
        .contains("Invalid ACP native tool metadata"));
    let mut transport = make_transport();
    initialize(&mut transport);
    let extra = json!({"sessionUpdate": "tool_call", "toolCallId": "call-9",
        "rawInput": {"command": "git status"},
        "_meta": {"x.ai/tool": {"version": 1, "namespace": "grok_build",
                  "name": "run_terminal_command"}, "surprise": 1}});
    assert!(update(&mut transport, extra)
        .unwrap_err()
        .contains("Invalid ACP native tool metadata"));
}

#[test]
fn grep_admission_bounds() {
    let root = tempdir("grep");
    let (plan, _) = plan_permissions(&root);
    // No path: the grep reads the workspace itself; the observed
    // vendor defaults are admitted within their bounds.
    assert!(plan.admit(&tool(
        "grep",
        json!({"pattern": "needle", "glob": null, "-i": false,
               "head_limit": 25, "type": "rust"})
    )));
    assert!(!plan.admit(&tool("grep", json!({"pattern": ""}))));
    assert!(!plan.admit(&tool("grep", json!({"pattern": "needle", "head_limit": 0}))));
    assert!(!plan.admit(&tool("grep", json!({"pattern": "needle", "-A": 5000}))));
    assert!(!plan.admit(&tool(
        "grep",
        json!({"pattern": "needle", "type": "not a type!"})
    )));
    assert!(!plan.admit(&tool(
        "grep",
        json!({"pattern": "needle", "glob": "../outside"})
    )));
    assert!(!plan.admit(&tool("grep", json!({"pattern": "needle", "-i": "yes"}))));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn early_notification_replayed_after_session() {
    let mut transport = make_transport();
    transport.drain();
    transport
        .feed(&wire(&json!({"jsonrpc": "2.0", "id": "host-initialize",
                            "result": {"protocolVersion": 1}})))
        .unwrap();
    transport.drain();
    update(
        &mut transport,
        json!({"sessionUpdate": "available_commands",
        "availableCommands": []}),
    )
    .unwrap();
    transport
        .feed(&wire(&json!({"jsonrpc": "2.0", "id": "host-new",
                            "result": {"sessionId": SID}})))
        .unwrap();
    let prompt: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(prompt["method"], "session/prompt");
}

#[test]
fn notification_spend_never_becomes_turn_spend() {
    let mut transport = make_transport();
    initialize(&mut transport);
    transport
        .feed(&wire(
            &json!({"jsonrpc": "2.0", "method": "_x.ai/session/update",
            "params": {"sessionId": SID, "update": {"sessionUpdate": "turn_completed",
                "stop_reason": "end_turn", "usage": {"inputTokens": 99999}}}}),
        ))
        .unwrap();
    let event = transport
        .feed(&wire(&json!({"jsonrpc": "2.0", "id": "host-prompt",
                            "result": {"stopReason": "end_turn"}})))
        .unwrap();
    let event: Value = serde_json::from_slice(&event).unwrap();
    assert!(event["usage"].is_null());
}

#[test]
fn terminal_usage_projection_and_invalid_totals() {
    let usage = terminal_usage(Some(&json!({"inputTokens": 10061,
        "cachedReadTokens": 4224, "cacheCreationTokens": 0,
        "outputTokens": 808, "totalTokens": 10869})))
    .unwrap()
    .unwrap();
    assert_eq!(
        usage,
        json!({"input_tokens": 5837, "cache_read_input_tokens": 4224,
               "cache_creation_input_tokens": 0, "output_tokens": 808,
               "total_tokens": 10869})
    );
    for bad in [
        json!({"inputTokens": 1, "cachedReadTokens": 2, "cacheCreationTokens": 0}),
        json!({"inputTokens": 10, "outputTokens": 5, "totalTokens": 14}),
        json!({"inputTokens": true}),
    ] {
        assert!(terminal_usage(Some(&bad)).is_err(), "{bad}");
    }
}

#[test]
fn client_effect_rpc_is_rejected_not_executed() {
    let mut transport = make_transport();
    initialize(&mut transport);
    transport
        .feed(&wire(&json!({"jsonrpc": "2.0", "id": "terminal-x",
            "method": "terminal/create",
            "params": {"sessionId": SID, "command": "id"}})))
        .unwrap();
    let reply: Value = serde_json::from_slice(&transport.drain()).unwrap();
    assert_eq!(reply["error"]["code"], -32601);
}

#[test]
fn native_errors_classified_without_raw_prose() {
    for (message, code, canonical) in [
        (
            "Authentication required PRIVATE",
            -32000,
            "authentication_required",
        ),
        (
            "usage_limit_reached PRIVATE resets in 1h",
            -32000,
            "usage_limit_reached",
        ),
        ("PRIVATE", -32800, "cancelled"),
    ] {
        let mut transport = make_transport();
        initialize(&mut transport);
        let output = transport
            .feed(&wire(&json!({"jsonrpc": "2.0", "id": "host-prompt",
                "error": {"code": code, "message": message}})))
            .unwrap();
        assert!(!String::from_utf8_lossy(&output).contains("PRIVATE"));
        let event: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(event["message"], canonical);
        if canonical == "usage_limit_reached" {
            assert_eq!(
                transport.quota_diagnostic.as_ref().unwrap()["retry_after_seconds"],
                3600
            );
        }
    }
}

#[test]
fn malformed_frames_fail_closed() {
    for raw in [
        b"{\"jsonrpc\":\"2.0\",\"id\":\"host-initialize\",\"id\":\"x\",\"result\":{}}\n".to_vec(),
        wire(&json!({"jsonrpc": "2.0", "id": "wrong", "result": {}})),
        wire(&json!({"jsonrpc": "2.0", "id": "host-initialize",
                     "result": {"protocolVersion": true}})),
        b"{\"x\":NaN}\n".to_vec(),
        b"[]\n".to_vec(),
        vec![b'x'; MAX_FRAME + 1],
    ] {
        let mut transport = make_transport();
        transport.drain();
        assert!(transport.feed(&raw).is_err(), "{} bytes", raw.len());
    }
    let mut fresh = make_transport();
    initialize(&mut fresh);
    assert!(fresh.eof().is_err());
}
