use forge_clients::gh::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, StdinPolicy, TimeoutPolicy};
use std::time::Duration;

#[test]
fn builds_exact_gh_argv_and_stdin_for_api_auth_and_version() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"{\"id\":1}\n", b"");
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"Logged in\n", b"");
    mem.push_exit(0, b"gh version 2.65.0\n", b"");

    let client = GhClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));

    client
        .api(
            &GhApiOptions {
                endpoint: "repos/roachmaster/homelab/pulls".into(),
                hostname: Some("github.com".into()),
                method: Some(GhHttpMethod::Post),
                headers: vec!["Accept: application/vnd.github+json".into()],
                jq: Some(".id".into()),
                stdin_body: Some(b"{\"title\":\"test\"}".to_vec()),
                extra_args: vec!["--silent".into()],
            },
            timeout,
        )
        .unwrap();
    client.auth_setup_git(timeout).unwrap();
    client.auth_status(timeout).unwrap();
    client.version(timeout).unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 4);
    assert_eq!(
        reqs[0].argv,
        vec![
            "gh",
            "api",
            "--hostname",
            "github.com",
            "--method",
            "POST",
            "--header",
            "Accept: application/vnd.github+json",
            "--jq",
            ".id",
            "repos/roachmaster/homelab/pulls",
            "--input",
            "-",
            "--silent",
        ]
    );
    assert_eq!(
        reqs[0].stdin,
        StdinPolicy::Bytes(b"{\"title\":\"test\"}".to_vec())
    );
    assert_eq!(reqs[1].argv, vec!["gh", "auth", "setup-git"]);
    assert_eq!(reqs[2].argv, vec!["gh", "auth", "status"]);
    assert_eq!(reqs[3].argv, vec!["gh", "--version"]);
}

#[test]
fn rejects_empty_endpoint_or_header_purely() {
    let mem = MemoryProcessClient::new();
    let client = GhClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.api(&GhApiOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.api(
            &GhApiOptions {
                endpoint: "user".into(),
                headers: vec!["   ".into()],
                ..GhApiOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
