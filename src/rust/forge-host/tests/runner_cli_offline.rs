use std::process::Command;

#[test]
fn forge_runner_cli_validates_env_and_exits_cleanly_on_missing_config() {
    let bin = env!("CARGO_BIN_EXE_forge-runner");
    let no_env = Command::new(bin).env_clear().output().unwrap();
    assert!(!no_env.status.success());

    let bad_port = Command::new(bin)
        .env_clear()
        .env("FORGE_RUNNER_PORT", "not-a-port")
        .output()
        .unwrap();
    assert!(!bad_port.status.success());

    let missing_token = Command::new(bin)
        .env_clear()
        .env("FORGE_RUNNER_PORT", "18080")
        .output()
        .unwrap();
    assert!(!missing_token.status.success());

    let bad_work = Command::new(bin)
        .env_clear()
        .env("FORGE_RUNNER_PORT", "18080")
        .env("FORGE_RUNNER_TOKEN", "0123456789abcdef0123456789abcdef")
        .env("FORGE_WORK_CONFIG", "/nonexistent-work-config.json")
        .output()
        .unwrap();
    assert!(!bad_work.status.success());
}
