use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::ssh::*;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_ssh_scp_and_keygen_lookup_argv_with_typed_transport_options() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"uname-ok\n", b"");
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"github.com ssh-ed25519 AAAA\n", b"");
    let client = SshClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));

    let transport = SshTransportOptions {
        port: Some(2222),
        identity_file: Some(PathBuf::from("/etc/forge/id_ed25519")),
        known_hosts_file: Some(PathBuf::from("/etc/forge/known_hosts")),
        batch_mode: true,
        strict_host_key_checking: Some(StrictHostKeyChecking::Yes),
        connect_timeout_secs: Some(10),
    };

    client
        .exec(
            &SshExecOptions {
                host: "gpu-host.internal".into(),
                user: Some("forge".into()),
                transport: transport.clone(),
                extra_ssh_options: vec!["-T".into()],
                argv: vec![
                    "systemctl".into(),
                    "is-active".into(),
                    "forge.service".into(),
                ],
            },
            timeout,
        )
        .unwrap();

    client
        .scp_copy_to(
            &ScpCopyToOptions {
                source: PathBuf::from("/tmp/artifact.tar.gz"),
                destination: ScpRemote {
                    host: "gpu-host.internal".into(),
                    user: Some("forge".into()),
                    path: PathBuf::from("/srv/forge/artifact.tar.gz"),
                },
                transport: transport.clone(),
                recursive: false,
            },
            timeout,
        )
        .unwrap();

    client
        .scp_copy_from(
            &ScpCopyFromOptions {
                source: ScpRemote {
                    host: "gpu-host.internal".into(),
                    user: None,
                    path: PathBuf::from("/var/log/forge"),
                },
                destination: PathBuf::from("/tmp/logs"),
                transport,
                recursive: true,
            },
            timeout,
        )
        .unwrap();

    let keygen = client
        .keygen_lookup(
            &SshKeygenLookupOptions {
                host: "github.com".into(),
                known_hosts_file: PathBuf::from("/etc/ssh/known_hosts"),
            },
            timeout,
        )
        .unwrap();
    assert_eq!(keygen.stdout, "github.com ssh-ed25519 AAAA\n");

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 4);
    assert_eq!(
        reqs[0].argv,
        vec![
            "ssh",
            "-p",
            "2222",
            "-i",
            "/etc/forge/id_ed25519",
            "-o",
            "BatchMode=yes",
            "-o",
            "UserKnownHostsFile=/etc/forge/known_hosts",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ConnectTimeout=10",
            "-l",
            "forge",
            "-T",
            "gpu-host.internal",
            "systemctl",
            "is-active",
            "forge.service",
        ]
    );
    assert_eq!(
        reqs[1].argv,
        vec![
            "scp",
            "-P",
            "2222",
            "-i",
            "/etc/forge/id_ed25519",
            "-o",
            "BatchMode=yes",
            "-o",
            "UserKnownHostsFile=/etc/forge/known_hosts",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ConnectTimeout=10",
            "--",
            "/tmp/artifact.tar.gz",
            "forge@gpu-host.internal:/srv/forge/artifact.tar.gz",
        ]
    );
    assert_eq!(
        reqs[2].argv,
        vec![
            "scp",
            "-P",
            "2222",
            "-i",
            "/etc/forge/id_ed25519",
            "-o",
            "BatchMode=yes",
            "-o",
            "UserKnownHostsFile=/etc/forge/known_hosts",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ConnectTimeout=10",
            "-r",
            "--",
            "gpu-host.internal:/var/log/forge",
            "/tmp/logs",
        ]
    );
    assert_eq!(
        reqs[3].argv,
        vec![
            "ssh-keygen",
            "-F",
            "github.com",
            "-f",
            "/etc/ssh/known_hosts",
        ]
    );
}

#[test]
fn rejects_empty_remote_argv_and_flag_like_host_purely() {
    let mem = MemoryProcessClient::new();
    let client = SshClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.exec(
            &SshExecOptions {
                host: "good-host".into(),
                argv: Vec::new(),
                ..SshExecOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.exec(
            &SshExecOptions {
                host: "-oProxyCommand=bad".into(),
                argv: vec!["true".into()],
                ..SshExecOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
