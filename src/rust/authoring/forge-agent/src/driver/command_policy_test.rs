use super::*;

fn files() -> Vec<String> {
    vec!["notes.txt".to_string(), "names.txt".to_string()]
}

#[test]
fn grammar_translations() {
    assert_eq!(
        parse_command("wc -l notes.txt", &files()).unwrap(),
        vec![vec!["/usr/bin/wc", "-l", "--", "notes.txt"]]
    );
    assert_eq!(
        parse_command("sort -u names.txt | uniq", &files()).unwrap(),
        vec![
            vec!["/usr/bin/sort", "-u", "--", "names.txt"],
            vec!["/usr/bin/uniq"]
        ]
    );
    assert_eq!(
        parse_command("grep -n 'beta: 1' names.txt", &files()).unwrap(),
        vec![vec!["/usr/bin/grep", "-n", "--", "beta: 1", "names.txt"]]
    );
    assert_eq!(
        parse_command("cut -d, -f2 names.txt", &files()).unwrap(),
        vec![vec![
            "/usr/bin/cut",
            "-d",
            ",",
            "-f",
            "2",
            "--",
            "names.txt"
        ]]
    );
    assert_eq!(
        parse_command("head -n 12 notes.txt", &files()).unwrap(),
        vec![vec!["/usr/bin/head", "-n", "12", "--", "notes.txt"]]
    );
}

#[test]
fn grammar_rejections() {
    assert!(parse_command("wc -l notes.txt; rm x", &files()).is_err());
    assert!(parse_command("wc -l $HOME", &files()).is_err());
    assert!(parse_command("wc -l other.txt", &files()).is_err());
    assert!(parse_command("sort names.txt | sort", &files()).is_err());
    assert!(parse_command("head -n 0 notes.txt", &files()).is_err());
    assert!(parse_command("grep -x beta names.txt", &files()).is_err());
}

#[test]
fn execute_runs_pipeline() {
    let directory = std::env::temp_dir().join(format!("forge-driver-test-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("names.txt"), "beta\nalpha\nbeta\n").unwrap();
    let commands = parse_command("sort names.txt | uniq", &files()).unwrap();
    let (code, stdout, _) = execute(
        &commands,
        &directory,
        driver_nix::unistd::geteuid().as_raw(),
        driver_nix::unistd::getegid().as_raw(),
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(stdout, "alpha\nbeta\n");
    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn execute_with_translates_pipeline_and_credentials_over_memory_client() {
    let double = forge_clients::process::boot::memory::MemoryProcessClient::new();
    double.push_exit(0, b"alpha\nbeta\nbeta\n", b"");
    double.push_exit(0, b"alpha\nbeta\n", b"");
    double.push_timeout(Duration::from_secs(5), true);

    let cmds = parse_command("sort names.txt | uniq", &files()).unwrap();
    let (code, stdout, stderr) =
        execute_with(&double, &cmds, Path::new("/tmp/fixture"), 1000, 1000).unwrap();
    assert_eq!(code, 0);
    assert_eq!(stdout, "alpha\nbeta\n");
    assert!(stderr.is_empty());

    let err = execute_with(&double, &cmds[..1], Path::new("/tmp/fixture"), 1000, 1000);
    assert!(matches!(err, Err(ExecuteError::Timeout)));

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[0].argv, vec!["/usr/bin/sort", "--", "names.txt"]);
    assert_eq!(recorded[0].stdin, StdinPolicy::Bytes(Vec::new()));
    assert_eq!(
        recorded[0].credentials,
        Some(UnixCredentials {
            uid: 1000,
            gid: 1000,
            clear_supplementary_groups: false,
        })
    );
    assert_eq!(
        recorded[1].stdin,
        StdinPolicy::Bytes(b"alpha\nbeta\nbeta\n".to_vec())
    );
    assert_eq!(
        recorded[1].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(5))
    );
}
