use forge_clients::pg::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ExitStatus, ProcessError, TimeoutPolicy};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[test]
fn builds_exact_argv_for_psql_initdb_and_pg_ctl_lifecycle() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"1\n", b"");
    mem.push_exit(0, b"file-ok\n", b"");
    mem.push_exit(0, b"init ok\n", b"");
    mem.push_exit(0, b"started\n", b"");
    mem.push_exit(0, b"running\n", b"");
    mem.push_exit(0, b"stopped\n", b"");

    let policy = PgPolicy::default().with_bin_dir(Path::new("/usr/lib/postgresql/16/bin"));
    let client = PgClient::new(mem.clone(), policy);
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(40));

    let conn = PgConnection {
        host: Some("/tmp/pg_sock".into()),
        port: Some(5433),
        user: Some("postgres".into()),
        dbname: Some("forge_agent".into()),
    };

    let text = client
        .psql(
            &PsqlOptions {
                connection: conn.clone(),
                input: PsqlInput::Sql("SELECT 1".into()),
                no_psqlrc: true,
                on_error_stop: true,
                tuples_only: true,
                unaligned: true,
                extra_args: vec!["--quiet".into()],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(text.status, ExitStatus::Exited(0));
    assert_eq!(text.stdout, "1\n");

    client
        .psql(&PsqlOptions::file(conn, "sql/provision.sql"), timeout)
        .unwrap();

    client
        .initdb(
            &InitDbOptions {
                data_dir: PathBuf::from("/tmp/pgdata"),
                username: Some("postgres".into()),
                auth: Some("trust".into()),
                encoding: Some("UTF8".into()),
                no_locale: true,
                extra_args: vec!["--data-checksums".into()],
            },
            timeout,
        )
        .unwrap();

    client
        .pg_ctl_start(
            &PgCtlStartOptions {
                data_dir: PathBuf::from("/tmp/pgdata"),
                log_file: Some(PathBuf::from("/tmp/postgres.log")),
                server_options: vec!["-k /tmp/pg_sock -c listen_addresses=".into()],
                wait: true,
                extra_args: vec!["-t".into(), "30".into()],
            },
            timeout,
        )
        .unwrap();

    client
        .pg_ctl_status(
            &PgCtlStatusOptions {
                data_dir: PathBuf::from("/tmp/pgdata"),
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();

    client
        .pg_ctl_stop(
            &PgCtlStopOptions {
                data_dir: PathBuf::from("/tmp/pgdata"),
                mode: Some(PgCtlStopMode::Immediate),
                wait: true,
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 6);
    assert_eq!(
        reqs[0].argv,
        vec![
            "/usr/lib/postgresql/16/bin/psql",
            "-h",
            "/tmp/pg_sock",
            "-p",
            "5433",
            "-U",
            "postgres",
            "-d",
            "forge_agent",
            "-X",
            "-v",
            "ON_ERROR_STOP=1",
            "-t",
            "-A",
            "-c",
            "SELECT 1",
            "--quiet",
        ]
    );
    assert_eq!(
        reqs[1].argv,
        vec![
            "/usr/lib/postgresql/16/bin/psql",
            "-h",
            "/tmp/pg_sock",
            "-p",
            "5433",
            "-U",
            "postgres",
            "-d",
            "forge_agent",
            "-X",
            "-v",
            "ON_ERROR_STOP=1",
            "-f",
            "sql/provision.sql",
        ]
    );
    assert_eq!(
        reqs[2].argv,
        vec![
            "/usr/lib/postgresql/16/bin/initdb",
            "-D",
            "/tmp/pgdata",
            "--username",
            "postgres",
            "--auth",
            "trust",
            "--encoding",
            "UTF8",
            "--no-locale",
            "--data-checksums",
        ]
    );
    assert_eq!(
        reqs[3].argv,
        vec![
            "/usr/lib/postgresql/16/bin/pg_ctl",
            "-D",
            "/tmp/pgdata",
            "-l",
            "/tmp/postgres.log",
            "-o",
            "-k /tmp/pg_sock -c listen_addresses=",
            "-w",
            "start",
            "-t",
            "30",
        ]
    );
    assert_eq!(
        reqs[4].argv,
        vec![
            "/usr/lib/postgresql/16/bin/pg_ctl",
            "-D",
            "/tmp/pgdata",
            "status"
        ]
    );
    assert_eq!(
        reqs[5].argv,
        vec![
            "/usr/lib/postgresql/16/bin/pg_ctl",
            "-D",
            "/tmp/pgdata",
            "-m",
            "immediate",
            "-w",
            "stop",
        ]
    );
}

#[test]
fn rejects_zero_port_and_empty_sql_or_data_dir_purely() {
    let mem = MemoryProcessClient::new();
    let client = PgClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.psql(
            &PsqlOptions::sql(
                PgConnection {
                    port: Some(0),
                    ..PgConnection::default()
                },
                "SELECT 1",
            ),
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.psql(&PsqlOptions::sql(PgConnection::default(), "   "), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.initdb(
            &InitDbOptions {
                data_dir: PathBuf::new(),
                username: None,
                auth: None,
                encoding: None,
                no_locale: false,
                extra_args: Vec::new(),
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
