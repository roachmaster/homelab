use forge_clients::gpg::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_gpg_argv_for_show_keys_and_version() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"fpr:::::::::ABCD:\n", b"");
    mem.push_exit(0, b"gpg (GnuPG) 2.4.4\n", b"");
    let client = GpgClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(15));

    let keys = client
        .show_keys(
            &GpgShowKeysOptions {
                key_path: PathBuf::from("/etc/apt/keyrings/jenkins-keyring.asc"),
                with_colons: true,
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    assert!(keys.stdout.contains("fpr:"));
    client.version(timeout).unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[0].argv,
        vec![
            "gpg",
            "--batch",
            "--show-keys",
            "--with-colons",
            "/etc/apt/keyrings/jenkins-keyring.asc",
        ]
    );
    assert_eq!(reqs[1].argv, vec!["gpg", "--version"]);
}

#[test]
fn rejects_empty_key_path_purely() {
    let mem = MemoryProcessClient::new();
    let client = GpgClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.show_keys(&GpgShowKeysOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
