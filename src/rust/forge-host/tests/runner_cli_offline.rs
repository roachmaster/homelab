use std::process::{Command, Stdio};

fn cleared_cmd(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null()).env_clear();
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

#[test]
fn forge_runner_cli_validates_env_and_exits_cleanly_on_missing_config() {
    let bin = env!("CARGO_BIN_EXE_forge-runner");
    let no_env = cleared_cmd(bin).output().unwrap();
    assert!(!no_env.status.success());

    let bad_port = cleared_cmd(bin)
        .env("FORGE_RUNNER_PORT", "not-a-port")
        .output()
        .unwrap();
    assert!(!bad_port.status.success());

    let bad_api_only = cleared_cmd(bin)
        .env("FORGE_RUNNER_PORT", "18080")
        .env("FORGE_RUNNER_API_ONLY", "2")
        .output()
        .unwrap();
    assert!(!bad_api_only.status.success());

    let missing_token = cleared_cmd(bin)
        .env("FORGE_RUNNER_PORT", "18080")
        .output()
        .unwrap();
    assert!(!missing_token.status.success());

    let bad_work = cleared_cmd(bin)
        .env("FORGE_RUNNER_PORT", "18080")
        .env("FORGE_RUNNER_TOKEN", "0123456789abcdef0123456789abcdef")
        .env("FORGE_WORK_CONFIG", "/nonexistent-work-config.json")
        .output()
        .unwrap();
    assert!(!bad_work.status.success());
}
