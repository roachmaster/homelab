//! Offline integration tests for `forge-portal-release-actor` (`FacadeSubprocessSystem`,
//! `config` parsing/validation helpers, and CLI entry validation).

use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig, FacadeProvider};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::Config as ProcessConfig;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use forge_host::portal_release_actor::config::{
    artifact_commands_for_profile, decode, is_gate_ref, is_sha40, is_sha64, read_root,
    v3_main_checks, write_root, ActorConfig,
};
use forge_host::portal_release_actor::system::{shell_split, FacadeSubprocessSystem, SystemPort};
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn memory_facade(mem: MemoryProcessClient) -> FacadeProvider {
    let cfg = FacadeConfig::empty().with_process(CoreMode::memory(mem));
    let frozen = Registry::new()
        .register(register_clients(cfg).expect("register clients"))
        .expect("clients group")
        .freeze()
        .expect("freeze");
    let ((), facade_factory) = frozen.into_factories();
    facade_factory.create().expect("create facade")
}

fn valid_actor_config_json() -> Value {
    json!({
        "owner": "leonardo",
        "project_alias": "homelab",
        "repository": "roachmaster/homelab",
        "canonical_repo": "/home/lrocha/repos/homelab",
        "ci_results_root": "/var/lib/forge-ci/results",
        "releases_root": "/opt/homelab-forge/releases",
        "web_config_root": "/etc/homelab-forge/web",
        "state_root": "/var/lib/forge-provisioning/portal-release",
        "override": "/etc/systemd/system/homelab-web.service.d/override.conf",
        "replay_archive_root": "/opt/homelab-forge/replay-archive",
        "web_user": "homelab-web",
        "web_group": "homelab-web",
        "source_account": "lrocha",
        "source_github_config_dir": "/home/lrocha/.config/gh",
        "candidate_port": 8790,
        "expected_abi": 19,
        "mcp_presence": {
            "endpoint": "127.0.0.1:8791",
            "token_file": "/etc/homelab-forge/web/mcp-presence-reader.token"
        }
    })
}

#[test]
fn facade_subprocess_system_covers_all_port_operations_and_failures() {
    let mem = MemoryProcessClient::with_config(ProcessConfig {
        allow_unbounded: false,
        max_capture_bytes: None,
        max_timeout: Some(Duration::from_secs(120)),
    });
    let cfg = ActorConfig::parse(&valid_actor_config_json()).expect("valid actor config");
    let sys = FacadeSubprocessSystem::new(memory_facade(mem.clone()));

    // show() + restart_pending()
    mem.push_exit(0, b"active\n", b"");
    assert_eq!(sys.show("ActiveState").unwrap(), "active");
    mem.push_exit(0, b"0\n", b"");
    assert!(!sys.restart_pending().unwrap());
    mem.push_exit(0, b"42\n", b"");
    assert!(sys.restart_pending().unwrap());
    mem.push_exit(0, b"012\n", b"");
    assert!(sys.restart_pending().is_err());

    // reload() + restart() + failure
    mem.push_exit(0, b"", b"");
    sys.reload().unwrap();
    mem.push_exit(0, b"", b"");
    sys.restart().unwrap();
    mem.push_exit(1, b"", b"boom");
    assert!(sys.reload().is_err());

    // authorize() success & rejection & oversized/invalid
    let job = json!({"release_id": "11111111-1111-4111-8111-111111111111"});
    let auth = json!({"lease_token": "22222222-2222-4222-8222-222222222222", "generation": 3});
    mem.push_exit(
        0,
        serde_json::to_vec(&json!({
            "allowed": true,
            "job": job,
            "checkpointed": true,
            "plan_sha256": "abc"
        }))
        .unwrap(),
        b"",
    );
    assert!(sys.authorize(&job, &auth, true, Some("abc")).unwrap());
    assert!(sys.authorize(&json!({}), &auth, false, None).is_err());
    assert!(sys.authorize(&job, &json!({}), false, None).is_err());
    mem.push_exit(0, vec![b'x'; 16385], b"");
    assert!(sys.authorize(&job, &auth, false, None).is_err());

    // current() valid and malformed
    mem.push_exit(
        0,
        b"{ path=/usr/local/bin/portal ; argv[]=/usr/local/bin/portal serve --config /etc/portal.json ; ignore_errors=no }\n",
        b"",
    );
    mem.push_exit(0, b"0\n", b"");
    mem.push_exit(0, b"simple\n", b"");
    mem.push_exit(0, b"active\n", b"");
    mem.push_exit(0, b"running\n", b"");
    mem.push_exit(0, b"\n", b"");
    let cur = sys.current().unwrap();
    assert_eq!(cur["binary"], json!("/usr/local/bin/portal"));
    assert_eq!(cur["pid"], json!(0));
    assert_eq!(cur["startup_job"], json!(false));

    mem.push_exit(0, b"bad schema\n", b"");
    assert!(sys.current().is_err());
    mem.push_exit(
        0,
        b"{ path=/a ; argv[]=/b serve --config /c ; ignore_errors=no }\n",
        b"",
    );
    assert!(sys.current().is_err());

    // main_head() valid & invalid shapes
    let sha_good = "a".repeat(40);
    mem.push_exit(0, format!("{sha_good}\trefs/heads/main\n"), b"");
    assert_eq!(sys.main_head(&cfg).unwrap(), sha_good);
    mem.push_exit(0, b"line1\nline2\n", b"");
    assert!(sys.main_head(&cfg).is_err());
    mem.push_exit(0, b"notsha refs/heads/other\n", b"");
    assert!(sys.main_head(&cfg).is_err());

    // ensure_entry_bridge() inactive->start, active, bad state, bad unit
    mem.push_exit(
        0,
        b"{ path=/lib/systemd/systemd-socket-proxyd ; argv[]=/lib/systemd/systemd-socket-proxyd 127.0.0.1:8788 ; ignore_errors=no }\n",
        b"",
    );
    mem.push_exit(0, b"127.0.0.1:8090 (Stream)\n", b"");
    mem.push_exit(0, b"bitwave-portal-cloudflare.service\n", b"");
    mem.push_exit(0, b"active\n", b"");
    mem.push_exit(0, b"inactive\n", b"");
    mem.push_exit(0, b"", b"");
    sys.ensure_entry_bridge().unwrap();

    mem.push_exit(
        0,
        b"{ path=/usr/lib/systemd/systemd-socket-proxyd ; argv[]=/usr/lib/systemd/systemd-socket-proxyd 127.0.0.1:8788 ; ignore_errors=no }\n",
        b"",
    );
    mem.push_exit(0, b"127.0.0.1:8090 (Stream)\n", b"");
    mem.push_exit(0, b"bitwave-portal-cloudflare.service\n", b"");
    mem.push_exit(0, b"active\n", b"");
    mem.push_exit(0, b"deactivating\n", b"");
    assert!(sys.ensure_entry_bridge().is_err());

    mem.push_exit(0, b"not-a-bridge", b"");
    assert!(sys.ensure_entry_bridge().is_err());

    // candidate_start() + candidate_stop() direct ok, fallback ok, fallback err
    mem.push_exit(0, b"", b"");
    sys.candidate_start(
        &cfg,
        "rel-1",
        Path::new("/opt/bin"),
        Path::new("/etc/c.json"),
    )
    .unwrap();
    mem.push_exit(0, b"", b"");
    sys.candidate_stop("rel-1").unwrap();
    mem.push_exit(1, b"", b"not loaded");
    mem.push_exit(0, b"LoadState=not-found\nMainPID=0\n", b"");
    sys.candidate_stop("rel-2").unwrap();
    mem.push_exit(1, b"", b"fail");
    mem.push_exit(0, b"LoadState=loaded\nMainPID=99\n", b"");
    assert!(sys.candidate_stop("rel-3").is_err());

    // Timeout mapping
    mem.push_timeout(Duration::from_secs(30), true);
    assert_eq!(sys.reload().unwrap_err(), "Command timed out");
}

#[test]
fn portal_actor_config_validators_and_cli_cover_edge_cases() {
    let mut cfg = valid_actor_config_json();
    assert!(ActorConfig::parse(&cfg).is_ok());

    cfg.as_object_mut()
        .unwrap()
        .insert("mcp_presence".into(), json!({"endpoint": "127.0.0.1:9999"}));
    assert!(ActorConfig::parse(&cfg).is_err());

    let mut bad_proj = valid_actor_config_json();
    bad_proj
        .as_object_mut()
        .unwrap()
        .insert("project_alias".into(), json!("other"));
    assert!(ActorConfig::parse(&bad_proj).is_err());

    let mut bad_path = valid_actor_config_json();
    bad_path
        .as_object_mut()
        .unwrap()
        .insert("releases_root".into(), json!("relative/path"));
    assert!(ActorConfig::parse(&bad_path).is_err());

    let empty_obj = json!({});
    assert!(ActorConfig::parse(&empty_obj).is_err());

    assert!(decode(br#"{"a\"":"quoted","b":[1,2]}"#).is_ok());
    assert!(decode(br#"{"k":1,"k":2}"#).is_err());
    assert!(read_root(Path::new("relative/file"), 0).is_err());
    assert!(read_root(Path::new("/tmp/../etc/passwd"), 1024).is_err());
    assert!(write_root(Path::new("/"), b"x", 0o600, 0).is_err());

    assert!(!v3_main_checks().is_empty());
    assert_eq!(artifact_commands_for_profile("unknown").len(), 2);
    assert_eq!(
        artifact_commands_for_profile(forge_ci_common::native_policy::NATIVE_PROFILE)[1],
        json!({"argv": ["/usr/bin/make", "release-assets"], "returncode": 0})
    );
    assert!(is_sha40(&"0".repeat(40)));
    assert!(!is_sha40(&"A".repeat(40)));
    assert!(is_sha64(&"f".repeat(64)));
    assert!(!is_sha64("short"));
    assert!(is_gate_ref(&"a".repeat(64)));
    assert!(is_gate_ref("forge-sdlc-jenkins-v4:main"));
    assert!(is_gate_ref("forge-sdlc-jenkins-v3:branch/feature_ok-1.2"));
    assert!(!is_gate_ref("forge-sdlc-jenkins-v4:branch/-bad"));
    assert!(!is_gate_ref("unknown:main"));

    assert_eq!(
        shell_split(r#"a 'b c' "d" e\ f"#).unwrap(),
        vec!["a", "b c", "d", "e f"]
    );
    assert!(shell_split("'unclosed").is_err());

    // CLI binary invocation preserving LLVM_PROFILE_FILE
    let bin = env!("CARGO_BIN_EXE_forge-portal-release-actor");
    for args in [vec![], vec!["invalid", "rel-1"], vec!["plan"]] {
        let mut cmd = Command::new(bin);
        cmd.stdin(Stdio::null()).env_clear().args(&args);
        if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", p);
        }
        let out = cmd.output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("unavailable"));
    }
}

#[test]
fn q17_slice4_subprocess_system_fail_closed_without_privileged_host() {
    use forge_host::portal_release_actor::system::SubprocessSystem;

    let sys = SubprocessSystem;
    let echo = sys
        .call(&["/bin/echo".into(), "ok".into()], 5.0, None)
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&echo).trim(), "ok");
    assert!(sys.call(&["/bin/false".into()], 5.0, None).is_err());

    assert!(sys.show("MainPID").is_err());
    assert!(sys.current().is_err());
    assert!(sys.reload().is_err());
    assert!(sys.restart().is_err());
    assert!(sys.restart_pending().is_err());
    assert!(sys.ensure_entry_bridge().is_err());
    assert!(sys.candidate_stop("rel-1").is_err());
    assert!(sys
        .authorize(&json!({"release_id": "r1"}), &json!({}), true, None)
        .is_err());

    let cfg = ActorConfig::parse(&valid_actor_config_json()).unwrap();
    assert!(sys.main_head(&cfg).is_err());
    assert!(sys
        .candidate_start(
            &cfg,
            "rel-1",
            Path::new("/nonexistent/bin"),
            Path::new("/nonexistent/cfg")
        )
        .is_err());
}
