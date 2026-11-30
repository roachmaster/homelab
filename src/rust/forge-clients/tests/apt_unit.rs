use forge_clients::apt::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use std::time::Duration;

#[test]
fn builds_exact_apt_get_and_dpkg_query_argv() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"2.492", b"");
    let client = AptClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(120));

    client
        .update(&AptUpdateOptions::default(), timeout)
        .unwrap();
    client
        .install(
            &AptInstallOptions {
                packages: vec!["fontconfig".into(), "jenkins".into()],
                assume_yes: true,
                no_install_recommends: true,
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    let pkg = client
        .dpkg_query(
            &DpkgQueryOptions {
                package: "jenkins".into(),
                format: Some("${Version}".into()),
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    assert_eq!(pkg.stdout, "2.492");

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].argv, vec!["apt-get", "update"]);
    assert_eq!(
        reqs[1].argv,
        vec![
            "apt-get",
            "install",
            "-y",
            "--no-install-recommends",
            "fontconfig",
            "jenkins",
        ]
    );
    assert_eq!(
        reqs[2].argv,
        vec!["dpkg-query", "-W", "-f", "${Version}", "jenkins"]
    );
}

#[test]
fn rejects_empty_install_packages_or_empty_dpkg_package_purely() {
    let mem = MemoryProcessClient::new();
    let client = AptClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.install(&AptInstallOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.dpkg_query(&DpkgQueryOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
