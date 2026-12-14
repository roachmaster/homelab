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

#[test]
fn installed_runner_requires_and_registers_both_defect_routes() {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    struct Credentials(std::path::PathBuf);
    impl Drop for Credentials {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    struct Runner(std::process::Child);
    impl Drop for Runner {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let credentials = Credentials(std::env::temp_dir().join(format!(
        "forge-installed-runner-{}-{}",
        std::process::id(),
        forge_work::branch_guardian::dlq::Uuid::new_v4(),
    )));
    std::fs::create_dir(&credentials.0).unwrap();
    let unit = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../resources/deploy/mission-control/agent-runner/forge-agent-runner-dispatch.service"
    ));
    for (index, entry) in unit
        .lines()
        .filter_map(|line| line.strip_prefix("LoadCredential="))
        .enumerate()
    {
        let (name, _) = entry.split_once(':').unwrap();
        if name != "coding-worker.token" {
            std::fs::write(credentials.0.join(name), format!("{:064x}", index + 1)).unwrap();
        }
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let command = || {
        let mut cmd = cleared_cmd(env!("CARGO_BIN_EXE_forge-runner"));
        cmd.env("FORGE_RUNNER_PORT", address.port().to_string())
            .env("FORGE_RUNNER_API_ONLY", "1")
            .env("PGUSER", "forge_agent")
            .env("CREDENTIALS_DIRECTORY", &credentials.0);
        cmd
    };
    // Keep the address occupied to prove credential rejection precedes listener acquisition.
    let missing = command().output().unwrap();
    assert!(!missing.status.success());
    let stderr = String::from_utf8(missing.stderr).unwrap();
    for expected in [
        "defect.dlq.claim@1",
        "defect.dlq.settle@1",
        "coding-worker.token",
    ] {
        assert!(stderr.contains(expected), "{stderr}");
    }

    let worker = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    std::fs::write(credentials.0.join("coding-worker.token"), worker).unwrap();
    drop(listener);
    let Some(endpoint) = std::env::var_os("FORGE_TEST_RELEASE_RECOVERY_URL") else {
        let no_broker = command().output().unwrap();
        assert!(!no_broker.status.success());
        assert!(String::from_utf8_lossy(&no_broker.stderr)
            .contains("missing release recovery broker URL"));
        return;
    };
    let password_file = std::env::var_os("FORGE_TEST_RELEASE_RECOVERY_CREDENTIAL_FILE")
        .expect("the scoped broker fixture supplies its responder credential");
    std::fs::copy(
        password_file,
        credentials
            .0
            .join("jetstream-release-recovery-responder.password"),
    )
    .unwrap();
    let mut runner = Runner(
        command()
            .env("FORGE_RELEASE_RECOVERY_NATS_URL", endpoint)
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    for destination in ["defect.dlq.claim", "defect.dlq.settle"] {
        let mut stream = loop {
            if let Ok(stream) = TcpStream::connect(address) {
                break stream;
            }
            assert!(
                runner.0.try_wait().unwrap().is_none(),
                "runner exited before admission"
            );
            assert!(Instant::now() < deadline, "runner did not open admission");
            std::thread::sleep(Duration::from_millis(10));
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(stream,
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {worker}\r\nForge-Destination: {destination}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Request-Id: fixture\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        // Each installed route reaches its request decoder without needing a database.
        assert!(
            response.starts_with("HTTP/1.1 400"),
            "{destination}: {response}"
        );
        assert!(
            response.contains("invalid_request"),
            "{destination}: {response}"
        );
    }
}
