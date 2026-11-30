//! Layer 2 component, spy, and boot-conformance tests for all 19 `forge-clients` tool families.

use forge_clients::apt::{self, AptPolicy, AptUpdateOptions};
use forge_clients::boot::{
    register, AptConfig, CargoConfig, FacadeConfig, FacadeError, FifoConfig, GhConfig, GpgConfig,
    IpConfig, KillConfig, MakeConfig, NodeJsConfig, PgConfig, ProcpsConfig, PythonConfig,
    RcloneConfig, RustcConfig, SsConfig, SshConfig, SystemdConfig, TrunkConfig, UnameConfig,
    APT_BINDING, CARGO_BINDING, FACADE_BINDING, FIFO_BINDING, GH_BINDING, GPG_BINDING, GROUP_ID,
    IP_BINDING, KILL_BINDING, MAKE_BINDING, NODEJS_BINDING, PG_BINDING, PROCPS_BINDING,
    PYTHON_BINDING, RCLONE_BINDING, RUSTC_BINDING, SSH_BINDING, SS_BINDING, SYSTEMD_BINDING,
    TRUNK_BINDING, UNAME_BINDING,
};
use forge_clients::cargo::{self, CargoOptions, CargoPackageSelection, CargoPolicy};
use forge_clients::fifo::{self, FifoCreateOptions, FifoPolicy};
use forge_clients::gh::{self, GhPolicy};
use forge_clients::gpg::{self, GpgPolicy};
use forge_clients::ip::{self, IpInterfaceFilter, IpPolicy};
use forge_clients::kill::{self, KillPolicy, Signal};
use forge_clients::make::{self, MakePolicy, MakeRunOptions, MakeVar};
use forge_clients::nodejs::{self, NodeJsPolicy, NodeScriptOptions};
use forge_clients::pg::{self, PgConnection, PgPolicy, PsqlOptions};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{
    Config as ProcessConfig, ExitStatus, ProcessResponse, ProcessSpyRecorder, StdinPolicy,
    StdioPolicy, TimeoutPolicy,
};
use forge_clients::procps::{self, PgrepOptions, ProcpsPolicy};
use forge_clients::python::{self, PythonModuleOptions, PythonPolicy};
use forge_clients::rclone::{
    self, RcloneCommonOptions, RcloneLocation, RclonePolicy, RcloneTargetOptions,
};
use forge_clients::rustc::{self, RustEdition, RustcCompileOptions, RustcPolicy};
use forge_clients::ss::{self, SsListOptions, SsPolicy};
use forge_clients::ssh::{self, SshExecOptions, SshPolicy, SshTransportOptions};
use forge_clients::systemd::{self, JournalctlOptions, SystemctlOptions, SystemdPolicy};
use forge_clients::tool::{DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT};
use forge_clients::trunk::{self, TrunkBuildOptions, TrunkPolicy};
use forge_clients::uname::{self, UnamePolicy, UnameQueryOptions};
use forge_core::bootstrap::{PreparedGroup, Registry, ValidationError};
use forge_core::provider::Factory;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn conformance_register_is_effect_free_and_publishes_all_enabled_tool_bindings() {
    let invalid_cfg = FacadeConfig::empty().with_cargo(CargoConfig::production(
        ProcessConfig::default(),
        CargoPolicy::default().with_program("   "),
    ));
    assert!(matches!(
        register(invalid_cfg),
        Err(FacadeError::Configuration(_))
    ));

    let invalid_bounds = FacadeConfig::empty().with_pg(PgConfig::production(
        ProcessConfig {
            allow_unbounded: false,
            max_capture_bytes: Some(1024),
            max_timeout: None,
        },
        PgPolicy::default(),
    ));
    assert!(matches!(
        register(invalid_bounds),
        Err(FacadeError::Configuration(_))
    ));

    let cargo_mem = MemoryProcessClient::new();
    let make_mem = MemoryProcessClient::new();
    let nodejs_mem = MemoryProcessClient::new();
    let pg_mem = MemoryProcessClient::new();
    let systemd_mem = MemoryProcessClient::new();
    let ssh_mem = MemoryProcessClient::new();
    let rclone_mem = MemoryProcessClient::new();
    let trunk_mem = MemoryProcessClient::new();
    let python_mem = MemoryProcessClient::new();
    let rustc_mem = MemoryProcessClient::new();
    let ip_mem = MemoryProcessClient::new();
    let fifo_mem = MemoryProcessClient::new();
    let kill_mem = MemoryProcessClient::new();
    let gh_mem = MemoryProcessClient::new();
    let procps_mem = MemoryProcessClient::new();
    let ss_mem = MemoryProcessClient::new();
    let gpg_mem = MemoryProcessClient::new();
    let apt_mem = MemoryProcessClient::new();
    let uname_mem = MemoryProcessClient::new();

    let cfg = FacadeConfig::empty()
        .with_cargo(CargoConfig::memory(
            cargo_mem.clone(),
            CargoPolicy::default(),
        ))
        .with_make(MakeConfig::memory(make_mem.clone(), MakePolicy::default()))
        .with_nodejs(NodeJsConfig::memory(
            nodejs_mem.clone(),
            NodeJsPolicy::default(),
        ))
        .with_pg(PgConfig::memory(pg_mem.clone(), PgPolicy::default()))
        .with_systemd(SystemdConfig::memory(
            systemd_mem.clone(),
            SystemdPolicy::default(),
        ))
        .with_ssh(SshConfig::memory(ssh_mem.clone(), SshPolicy::default()))
        .with_rclone(RcloneConfig::memory(
            rclone_mem.clone(),
            RclonePolicy::default(),
        ))
        .with_trunk(TrunkConfig::memory(
            trunk_mem.clone(),
            TrunkPolicy::default(),
        ))
        .with_python(PythonConfig::memory(
            python_mem.clone(),
            PythonPolicy::default(),
        ))
        .with_rustc(RustcConfig::memory(
            rustc_mem.clone(),
            RustcPolicy::default(),
        ))
        .with_ip(IpConfig::memory(ip_mem.clone(), IpPolicy::default()))
        .with_fifo(FifoConfig::memory(fifo_mem.clone(), FifoPolicy::default()))
        .with_kill(KillConfig::memory(kill_mem.clone(), KillPolicy::default()))
        .with_gh(GhConfig::memory(gh_mem.clone(), GhPolicy::default()))
        .with_procps(ProcpsConfig::memory(
            procps_mem.clone(),
            ProcpsPolicy::default(),
        ))
        .with_ss(SsConfig::memory(ss_mem.clone(), SsPolicy::default()))
        .with_gpg(GpgConfig::memory(gpg_mem.clone(), GpgPolicy::default()))
        .with_apt(AptConfig::memory(apt_mem.clone(), AptPolicy::default()))
        .with_uname(UnameConfig::memory(
            uname_mem.clone(),
            UnamePolicy::default(),
        ));

    let prepared = register(cfg).unwrap();
    assert_eq!(prepared.info().id(), GROUP_ID);
    assert_eq!(
        prepared.info().provides(),
        &[
            FACADE_BINDING,
            CARGO_BINDING,
            MAKE_BINDING,
            NODEJS_BINDING,
            PG_BINDING,
            SYSTEMD_BINDING,
            SSH_BINDING,
            RCLONE_BINDING,
            TRUNK_BINDING,
            PYTHON_BINDING,
            RUSTC_BINDING,
            IP_BINDING,
            FIFO_BINDING,
            KILL_BINDING,
            GH_BINDING,
            PROCPS_BINDING,
            SS_BINDING,
            GPG_BINDING,
            APT_BINDING,
            UNAME_BINDING,
        ]
    );
    assert!(prepared.info().requires().is_empty());

    for mem in [
        &cargo_mem,
        &make_mem,
        &nodejs_mem,
        &pg_mem,
        &systemd_mem,
        &ssh_mem,
        &rclone_mem,
        &trunk_mem,
        &python_mem,
        &rustc_mem,
        &ip_mem,
        &fifo_mem,
        &kill_mem,
        &gh_mem,
        &procps_mem,
        &ss_mem,
        &gpg_mem,
        &apt_mem,
        &uname_mem,
    ] {
        assert!(mem.recorded_requests().is_empty());
    }
}

#[test]
fn conformance_each_omitted_tool_family_fails_freeze_and_returns_disabled_client() {
    let bindings = [
        ("cargo", CARGO_BINDING),
        ("make", MAKE_BINDING),
        ("nodejs", NODEJS_BINDING),
        ("pg", PG_BINDING),
        ("systemd", SYSTEMD_BINDING),
        ("ssh", SSH_BINDING),
        ("rclone", RCLONE_BINDING),
        ("trunk", TRUNK_BINDING),
        ("python", PYTHON_BINDING),
        ("rustc", RUSTC_BINDING),
        ("ip", IP_BINDING),
        ("fifo", FIFO_BINDING),
        ("kill", KILL_BINDING),
        ("gh", GH_BINDING),
        ("procps", PROCPS_BINDING),
        ("ss", SS_BINDING),
        ("gpg", GPG_BINDING),
        ("apt", APT_BINDING),
        ("uname", UNAME_BINDING),
    ];

    for (name, binding) in bindings {
        let consumer = PreparedGroup::new(
            "forge.clients.test_tool_consumer",
            &["forge.clients.test_tool_consumer.svc"],
            &[FACADE_BINDING, binding],
            (),
        )
        .unwrap();

        let err = Registry::new()
            .register(register(FacadeConfig::empty()).unwrap())
            .unwrap()
            .register(consumer)
            .unwrap()
            .freeze()
            .expect_err("omitted tool family binding must fail Registry::freeze()");

        assert_eq!(
            err.reason(),
            &ValidationError::MissingRequirement {
                group: "forge.clients.test_tool_consumer".into(),
                binding: binding.into(),
            },
            "expected MissingRequirement for {name}"
        );
    }

    let (_, factory) = Registry::new()
        .register(register(FacadeConfig::empty()).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let provider = factory.create().unwrap();

    assert!(matches!(
        provider.cargo(),
        Err(FacadeError::DisabledClient {
            client: "cargo",
            binding: CARGO_BINDING
        })
    ));
    assert!(matches!(
        provider.make(),
        Err(FacadeError::DisabledClient {
            client: "make",
            binding: MAKE_BINDING
        })
    ));
    assert!(matches!(
        provider.nodejs(),
        Err(FacadeError::DisabledClient {
            client: "nodejs",
            binding: NODEJS_BINDING
        })
    ));
    assert!(matches!(
        provider.pg(),
        Err(FacadeError::DisabledClient {
            client: "pg",
            binding: PG_BINDING
        })
    ));
    assert!(matches!(
        provider.systemd(),
        Err(FacadeError::DisabledClient {
            client: "systemd",
            binding: SYSTEMD_BINDING
        })
    ));
    assert!(matches!(
        provider.ssh(),
        Err(FacadeError::DisabledClient {
            client: "ssh",
            binding: SSH_BINDING
        })
    ));
    assert!(matches!(
        provider.rclone(),
        Err(FacadeError::DisabledClient {
            client: "rclone",
            binding: RCLONE_BINDING
        })
    ));
    assert!(matches!(
        provider.trunk(),
        Err(FacadeError::DisabledClient {
            client: "trunk",
            binding: TRUNK_BINDING
        })
    ));
    assert!(matches!(
        provider.python(),
        Err(FacadeError::DisabledClient {
            client: "python",
            binding: PYTHON_BINDING
        })
    ));
    assert!(matches!(
        provider.rustc(),
        Err(FacadeError::DisabledClient {
            client: "rustc",
            binding: RUSTC_BINDING
        })
    ));
    assert!(matches!(
        provider.ip(),
        Err(FacadeError::DisabledClient {
            client: "ip",
            binding: IP_BINDING
        })
    ));
    assert!(matches!(
        provider.fifo(),
        Err(FacadeError::DisabledClient {
            client: "fifo",
            binding: FIFO_BINDING
        })
    ));
    assert!(matches!(
        provider.kill(),
        Err(FacadeError::DisabledClient {
            client: "kill",
            binding: KILL_BINDING
        })
    ));
    assert!(matches!(
        provider.gh(),
        Err(FacadeError::DisabledClient {
            client: "gh",
            binding: GH_BINDING
        })
    ));
    assert!(matches!(
        provider.procps(),
        Err(FacadeError::DisabledClient {
            client: "procps",
            binding: PROCPS_BINDING
        })
    ));
    assert!(matches!(
        provider.ss(),
        Err(FacadeError::DisabledClient {
            client: "ss",
            binding: SS_BINDING
        })
    ));
    assert!(matches!(
        provider.gpg(),
        Err(FacadeError::DisabledClient {
            client: "gpg",
            binding: GPG_BINDING
        })
    ));
    assert!(matches!(
        provider.apt(),
        Err(FacadeError::DisabledClient {
            client: "apt",
            binding: APT_BINDING
        })
    ));
    assert!(matches!(
        provider.uname(),
        Err(FacadeError::DisabledClient {
            client: "uname",
            binding: UNAME_BINDING
        })
    ));
}

#[test]
fn conformance_facade_provider_executes_all_tool_families_over_spy_and_memory() {
    let cargo_mem = MemoryProcessClient::new();
    cargo_mem.push_exit(0, b"cargo-ok\n", b"");
    let cargo_rec = ProcessSpyRecorder::new();

    let make_mem = MemoryProcessClient::new();
    make_mem.push_exit(0, b"make-ok\n", b"");
    let make_rec = ProcessSpyRecorder::new();

    let nodejs_mem = MemoryProcessClient::new();
    nodejs_mem.push_exit(0, b"nodejs-ok\n", b"");
    let nodejs_rec = ProcessSpyRecorder::new();

    let pg_mem = MemoryProcessClient::new();
    pg_mem.push_exit(0, b"1\n", b"");
    let pg_rec = ProcessSpyRecorder::new();

    let systemd_mem = MemoryProcessClient::new();
    systemd_mem.push_exit(0, b"line1\nline2\n", b"");
    let systemd_rec = ProcessSpyRecorder::new();

    let ssh_mem = MemoryProcessClient::new();
    ssh_mem.push_exit(0, b"remote-ok\n", b"");
    let ssh_rec = ProcessSpyRecorder::new();

    let rclone_mem = MemoryProcessClient::new();
    rclone_mem.push_exit(0, b"128 file.bin\n", b"");
    let rclone_rec = ProcessSpyRecorder::new();

    let trunk_mem = MemoryProcessClient::new();
    trunk_mem.push_exit(0, b"trunk-ok\n", b"");
    let trunk_rec = ProcessSpyRecorder::new();

    let python_mem = MemoryProcessClient::new();
    python_mem.push_exit(0, b"python-ok\n", b"");
    let python_rec = ProcessSpyRecorder::new();

    let rustc_mem = MemoryProcessClient::new();
    rustc_mem.push_exit(0, b"", b"");
    let rustc_rec = ProcessSpyRecorder::new();

    let ip_mem = MemoryProcessClient::new();
    ip_mem.push_exit(0, b"lo\n", b"");
    let ip_rec = ProcessSpyRecorder::new();

    let fifo_mem = MemoryProcessClient::new();
    fifo_mem.push_exit(0, b"", b"");
    let fifo_rec = ProcessSpyRecorder::new();

    let kill_mem = MemoryProcessClient::new();
    kill_mem.push_exit(0, b"", b"");
    let kill_rec = ProcessSpyRecorder::new();

    let gh_mem = MemoryProcessClient::new();
    gh_mem.push_exit(0, b"gh version 2.65\n", b"");
    let gh_rec = ProcessSpyRecorder::new();

    let procps_mem = MemoryProcessClient::new();
    procps_mem.push_exit(0, b"4242\n", b"");
    let procps_rec = ProcessSpyRecorder::new();

    let ss_mem = MemoryProcessClient::new();
    ss_mem.push_exit(0, b"127.0.0.1:18084\n", b"");
    let ss_rec = ProcessSpyRecorder::new();

    let gpg_mem = MemoryProcessClient::new();
    gpg_mem.push_exit(0, b"gpg 2.4\n", b"");
    let gpg_rec = ProcessSpyRecorder::new();

    let apt_mem = MemoryProcessClient::new();
    apt_mem.push_exit(0, b"", b"");
    let apt_rec = ProcessSpyRecorder::new();

    let uname_mem = MemoryProcessClient::new();
    uname_mem.push_exit(0, b"Linux\n", b"");
    let uname_rec = ProcessSpyRecorder::new();

    let facade_group = register(
        FacadeConfig::empty()
            .with_cargo(CargoConfig::spy_memory(
                cargo_mem,
                cargo_rec.clone(),
                CargoPolicy::default(),
            ))
            .with_make(MakeConfig::spy_memory(
                make_mem,
                make_rec.clone(),
                MakePolicy::default(),
            ))
            .with_nodejs(NodeJsConfig::spy_memory(
                nodejs_mem,
                nodejs_rec.clone(),
                NodeJsPolicy::default(),
            ))
            .with_pg(PgConfig::spy_memory(
                pg_mem,
                pg_rec.clone(),
                PgPolicy::default(),
            ))
            .with_systemd(SystemdConfig::spy_memory(
                systemd_mem,
                systemd_rec.clone(),
                SystemdPolicy::default(),
            ))
            .with_ssh(SshConfig::spy_memory(
                ssh_mem,
                ssh_rec.clone(),
                SshPolicy::default(),
            ))
            .with_rclone(RcloneConfig::spy_memory(
                rclone_mem,
                rclone_rec.clone(),
                RclonePolicy::default(),
            ))
            .with_trunk(TrunkConfig::spy_memory(
                trunk_mem,
                trunk_rec.clone(),
                TrunkPolicy::default(),
            ))
            .with_python(PythonConfig::spy_memory(
                python_mem,
                python_rec.clone(),
                PythonPolicy::default(),
            ))
            .with_rustc(RustcConfig::spy_memory(
                rustc_mem,
                rustc_rec.clone(),
                RustcPolicy::default(),
            ))
            .with_ip(IpConfig::spy_memory(
                ip_mem,
                ip_rec.clone(),
                IpPolicy::default(),
            ))
            .with_fifo(FifoConfig::spy_memory(
                fifo_mem,
                fifo_rec.clone(),
                FifoPolicy::default(),
            ))
            .with_kill(KillConfig::spy_memory(
                kill_mem,
                kill_rec.clone(),
                KillPolicy::default(),
            ))
            .with_gh(GhConfig::spy_memory(
                gh_mem,
                gh_rec.clone(),
                GhPolicy::default(),
            ))
            .with_procps(ProcpsConfig::spy_memory(
                procps_mem,
                procps_rec.clone(),
                ProcpsPolicy::default(),
            ))
            .with_ss(SsConfig::spy_memory(
                ss_mem,
                ss_rec.clone(),
                SsPolicy::default(),
            ))
            .with_gpg(GpgConfig::spy_memory(
                gpg_mem,
                gpg_rec.clone(),
                GpgPolicy::default(),
            ))
            .with_apt(AptConfig::spy_memory(
                apt_mem,
                apt_rec.clone(),
                AptPolicy::default(),
            ))
            .with_uname(UnameConfig::spy_memory(
                uname_mem,
                uname_rec.clone(),
                UnamePolicy::default(),
            )),
    )
    .unwrap();

    let (_, factory) = Registry::new()
        .register(facade_group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let provider = factory.create().unwrap();
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(15));

    // 1. cargo
    let resp = provider
        .cargo()
        .unwrap()
        .test(
            &CargoOptions {
                package: CargoPackageSelection::Packages(vec!["forge-clients".into()]),
                ..CargoOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(resp.status, ExitStatus::Exited(0));
    assert_eq!(
        cargo_rec.entries()[0].request.argv,
        vec!["cargo", "test", "-p", "forge-clients"]
    );

    // 2. make
    provider
        .make()
        .unwrap()
        .run(
            &MakeRunOptions {
                targets: vec!["ci".into()],
                vars: vec![MakeVar::new("JOBS", "4")],
                ..MakeRunOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        make_rec.entries()[0].request.argv,
        vec!["make", "ci", "JOBS=4"]
    );

    // 3. nodejs
    provider
        .nodejs()
        .unwrap()
        .run_script(
            &NodeScriptOptions {
                script: PathBuf::from("index.mjs"),
                args: vec!["--port".into(), "3000".into()],
                ..NodeScriptOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        nodejs_rec.entries()[0].request.argv,
        vec!["node", "index.mjs", "--port", "3000"]
    );

    // 4. pg
    let pg_out = provider
        .pg()
        .unwrap()
        .psql(
            &PsqlOptions::sql(
                PgConnection {
                    dbname: Some("postgres".into()),
                    ..PgConnection::default()
                },
                "SELECT 1",
            ),
            timeout,
        )
        .unwrap();
    assert_eq!(pg_out.stdout, "1\n");
    assert_eq!(
        pg_rec.entries()[0].request.argv,
        vec![
            "psql",
            "-d",
            "postgres",
            "-X",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            "SELECT 1",
        ]
    );

    // 5. systemd
    let logs = provider
        .systemd()
        .unwrap()
        .journalctl(&JournalctlOptions::new("forge.service", 50), timeout)
        .unwrap();
    assert_eq!(logs.stdout, "line1\nline2\n");
    assert_eq!(
        systemd_rec.entries()[0].request.argv,
        vec![
            "journalctl",
            "--unit",
            "forge.service",
            "-n",
            "50",
            "--no-pager",
        ]
    );

    // 6. ssh
    provider
        .ssh()
        .unwrap()
        .exec(
            &SshExecOptions {
                host: "build-node".into(),
                user: Some("forge".into()),
                transport: SshTransportOptions::default(),
                extra_ssh_options: Vec::new(),
                argv: vec!["uname".into(), "-a".into()],
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        ssh_rec.entries()[0].request.argv,
        vec![
            "ssh",
            "-o",
            "BatchMode=yes",
            "-l",
            "forge",
            "build-node",
            "uname",
            "-a",
        ]
    );

    // 7. rclone
    let listed = provider
        .rclone()
        .unwrap()
        .ls(
            &RcloneTargetOptions {
                target: RcloneLocation::remote("gdrive", "releases"),
                common: RcloneCommonOptions::default(),
            },
            timeout,
        )
        .unwrap();
    assert_eq!(listed.stdout, "128 file.bin\n");
    assert_eq!(
        rclone_rec.entries()[0].request.argv,
        vec!["rclone", "ls", "gdrive:releases"]
    );

    // 8. trunk
    provider
        .trunk()
        .unwrap()
        .build(
            &TrunkBuildOptions {
                release: true,
                ..TrunkBuildOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        trunk_rec.entries()[0].request.argv,
        vec!["trunk", "build", "--release"]
    );

    // 9. python
    provider
        .python()
        .unwrap()
        .run_module(
            &PythonModuleOptions {
                module: "pytest".into(),
                args: vec!["-q".into()],
                ..PythonModuleOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        python_rec.entries()[0].request.argv,
        vec!["python3", "-m", "pytest", "-q"]
    );

    // 10. rustc
    provider
        .rustc()
        .unwrap()
        .compile(
            &RustcCompileOptions {
                source: PathBuf::from("src/probe.rs"),
                edition: Some(RustEdition::Edition2024),
                ..RustcCompileOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        rustc_rec.entries()[0].request.argv,
        vec!["rustc", "--edition", "2024", "src/probe.rs"]
    );

    // 11. ip
    provider
        .ip()
        .unwrap()
        .addr_show(
            &IpInterfaceFilter {
                interface: Some("lo".into()),
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        ip_rec.entries()[0].request.argv,
        vec!["ip", "addr", "show", "dev", "lo"]
    );

    // 12. fifo
    provider
        .fifo()
        .unwrap()
        .create(
            &FifoCreateOptions {
                path: PathBuf::from("/tmp/forge.pipe"),
                mode: Some(0o600),
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        fifo_rec.entries()[0].request.argv,
        vec!["mkfifo", "-m", "0600", "--", "/tmp/forge.pipe"]
    );

    // 13. kill
    assert!(provider.kill().unwrap().probe(4242, timeout).unwrap());
    assert_eq!(
        kill_rec.entries()[0].request.argv,
        vec!["kill", "-0", "--", "4242"]
    );

    // 14. gh
    provider.gh().unwrap().version(timeout).unwrap();
    assert_eq!(gh_rec.entries()[0].request.argv, vec!["gh", "--version"]);

    // 15. procps
    provider
        .procps()
        .unwrap()
        .pgrep(
            &PgrepOptions {
                uid: Some(1000),
                ..PgrepOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(
        procps_rec.entries()[0].request.argv,
        vec!["pgrep", "-u", "1000"]
    );

    // 16. ss
    provider
        .ss()
        .unwrap()
        .list(
            &SsListOptions {
                listening: true,
                tcp: true,
                ..SsListOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(ss_rec.entries()[0].request.argv, vec!["ss", "-l", "-t"]);

    // 17. gpg
    provider.gpg().unwrap().version(timeout).unwrap();
    assert_eq!(gpg_rec.entries()[0].request.argv, vec!["gpg", "--version"]);

    // 18. apt
    provider
        .apt()
        .unwrap()
        .update(&AptUpdateOptions::default(), timeout)
        .unwrap();
    assert_eq!(apt_rec.entries()[0].request.argv, vec!["apt-get", "update"]);

    // 19. uname
    provider
        .uname()
        .unwrap()
        .query(
            UnameQueryOptions {
                kernel_name: true,
                ..UnameQueryOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(uname_rec.entries()[0].request.argv, vec!["uname", "-s"]);

    for entries in [
        cargo_rec.entries(),
        make_rec.entries(),
        nodejs_rec.entries(),
        pg_rec.entries(),
        systemd_rec.entries(),
        ssh_rec.entries(),
        rclone_rec.entries(),
        trunk_rec.entries(),
        python_rec.entries(),
        rustc_rec.entries(),
        ip_rec.entries(),
        fifo_rec.entries(),
        kill_rec.entries(),
        gh_rec.entries(),
        procps_rec.entries(),
        ss_rec.entries(),
        gpg_rec.entries(),
        apt_rec.entries(),
        uname_rec.entries(),
    ] {
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].seq, 1);
        assert_eq!(entries[0].request.stdin, StdinPolicy::Null);
        assert_eq!(
            entries[0].request.stdio,
            StdioPolicy::Capture {
                max_stdout: Some(DEFAULT_TOOL_MAX_STDOUT),
                max_stderr: Some(DEFAULT_TOOL_MAX_STDERR),
                discard_stderr: false,
            }
        );
        assert_eq!(entries[0].request.timeout, timeout);
        assert!(matches!(
            entries[0].outcome,
            Ok(ProcessResponse {
                status: ExitStatus::Exited(0),
                ..
            })
        ));
    }
}

#[test]
fn conformance_standalone_register_spy_and_memory_helpers_work_for_all_tool_families() {
    let cfg = ProcessConfig::default();
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    // Effect-free standalone registers + Spy/Memory helpers
    let cargo_reg = cargo::register(cfg.clone(), CargoPolicy::default()).unwrap();
    assert_eq!(cargo_reg.info().provides(), &[CARGO_BINDING]);
    let _ = cargo::memory_cargo(MemoryProcessClient::new(), CargoPolicy::default());
    let _ = cargo::spy_cargo(
        MemoryProcessClient::new(),
        ProcessSpyRecorder::new(),
        CargoPolicy::default(),
    );

    let rustc_reg = rustc::register(cfg.clone(), RustcPolicy::default()).unwrap();
    assert_eq!(rustc_reg.info().provides(), &[RUSTC_BINDING]);
    let rustc_mem = MemoryProcessClient::new();
    rustc_mem.push_exit(0, b"rustc 1.97.1\n", b"");
    let rustc_rec = ProcessSpyRecorder::new();
    rustc::spy_rustc(rustc_mem, rustc_rec.clone(), RustcPolicy::default())
        .version(timeout)
        .unwrap();
    assert_eq!(
        rustc_rec.entries()[0].request.argv,
        vec!["rustc", "--version"]
    );
    let _ = rustc::memory_rustc(MemoryProcessClient::new(), RustcPolicy::default());

    let ip_reg = ip::register(cfg.clone(), IpPolicy::default()).unwrap();
    assert_eq!(ip_reg.info().provides(), &[IP_BINDING]);
    let ip_mem = MemoryProcessClient::new();
    ip_mem.push_exit(0, b"", b"");
    let ip_rec = ProcessSpyRecorder::new();
    ip::spy_ip(ip_mem, ip_rec.clone(), IpPolicy::default())
        .route_show(&IpInterfaceFilter::default(), timeout)
        .unwrap();
    assert_eq!(ip_rec.len(), 1);
    let _ = ip::memory_ip(MemoryProcessClient::new(), IpPolicy::default());

    let fifo_reg = fifo::register(cfg.clone(), FifoPolicy::default()).unwrap();
    assert_eq!(fifo_reg.info().provides(), &[FIFO_BINDING]);
    let fifo_mem = MemoryProcessClient::new();
    fifo_mem.push_exit(0, b"", b"");
    let fifo_rec = ProcessSpyRecorder::new();
    fifo::spy_fifo(fifo_mem, fifo_rec.clone(), FifoPolicy::default())
        .create(
            &FifoCreateOptions {
                path: PathBuf::from("/tmp/p"),
                mode: None,
            },
            timeout,
        )
        .unwrap();
    assert_eq!(fifo_rec.len(), 1);
    let _ = fifo::memory_fifo(MemoryProcessClient::new(), FifoPolicy::default());

    let kill_reg = kill::register(cfg.clone(), KillPolicy::default()).unwrap();
    assert_eq!(kill_reg.info().provides(), &[KILL_BINDING]);
    let kill_mem = MemoryProcessClient::new();
    kill_mem.push_exit(0, b"", b"");
    let kill_rec = ProcessSpyRecorder::new();
    kill::spy_kill(kill_mem, kill_rec.clone(), KillPolicy::default())
        .send(1234, Signal::Term, timeout)
        .unwrap();
    assert_eq!(kill_rec.len(), 1);
    let _ = kill::memory_kill(MemoryProcessClient::new(), KillPolicy::default());

    let gh_reg = gh::register(cfg.clone(), GhPolicy::default()).unwrap();
    assert_eq!(gh_reg.info().provides(), &[GH_BINDING]);
    let gh_mem = MemoryProcessClient::new();
    gh_mem.push_exit(0, b"ok\n", b"");
    let gh_rec = ProcessSpyRecorder::new();
    gh::spy_gh(gh_mem, gh_rec.clone(), GhPolicy::default())
        .auth_status(timeout)
        .unwrap();
    assert_eq!(gh_rec.len(), 1);
    let _ = gh::memory_gh(MemoryProcessClient::new(), GhPolicy::default());

    let procps_reg = procps::register(cfg.clone(), ProcpsPolicy::default()).unwrap();
    assert_eq!(procps_reg.info().provides(), &[PROCPS_BINDING]);
    let procps_mem = MemoryProcessClient::new();
    procps_mem.push_exit(0, b"123\n", b"");
    let procps_rec = ProcessSpyRecorder::new();
    procps::spy_procps(procps_mem, procps_rec.clone(), ProcpsPolicy::default())
        .pgrep(
            &PgrepOptions {
                uid: Some(1000),
                ..PgrepOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(procps_rec.len(), 1);
    let _ = procps::memory_procps(MemoryProcessClient::new(), ProcpsPolicy::default());

    let ss_reg = ss::register(cfg.clone(), SsPolicy::default()).unwrap();
    assert_eq!(ss_reg.info().provides(), &[SS_BINDING]);
    let ss_mem = MemoryProcessClient::new();
    ss_mem.push_exit(0, b"LISTEN\n", b"");
    let ss_rec = ProcessSpyRecorder::new();
    ss::spy_ss(ss_mem, ss_rec.clone(), SsPolicy::default())
        .list(&SsListOptions::default(), timeout)
        .unwrap();
    assert_eq!(ss_rec.len(), 1);
    let _ = ss::memory_ss(MemoryProcessClient::new(), SsPolicy::default());

    let gpg_reg = gpg::register(cfg.clone(), GpgPolicy::default()).unwrap();
    assert_eq!(gpg_reg.info().provides(), &[GPG_BINDING]);
    let gpg_mem = MemoryProcessClient::new();
    gpg_mem.push_exit(0, b"gpg 2.4\n", b"");
    let gpg_rec = ProcessSpyRecorder::new();
    gpg::spy_gpg(gpg_mem, gpg_rec.clone(), GpgPolicy::default())
        .version(timeout)
        .unwrap();
    assert_eq!(gpg_rec.len(), 1);
    let _ = gpg::memory_gpg(MemoryProcessClient::new(), GpgPolicy::default());

    let apt_reg = apt::register(cfg.clone(), AptPolicy::default()).unwrap();
    assert_eq!(apt_reg.info().provides(), &[APT_BINDING]);
    let apt_mem = MemoryProcessClient::new();
    apt_mem.push_exit(0, b"", b"");
    let apt_rec = ProcessSpyRecorder::new();
    apt::spy_apt(apt_mem, apt_rec.clone(), AptPolicy::default())
        .update(&AptUpdateOptions::default(), timeout)
        .unwrap();
    assert_eq!(apt_rec.len(), 1);
    let _ = apt::memory_apt(MemoryProcessClient::new(), AptPolicy::default());

    let uname_reg = uname::register(cfg.clone(), UnamePolicy::default()).unwrap();
    assert_eq!(uname_reg.info().provides(), &[UNAME_BINDING]);
    let uname_mem = MemoryProcessClient::new();
    uname_mem.push_exit(0, b"Linux\n", b"");
    let uname_rec = ProcessSpyRecorder::new();
    uname::spy_uname(uname_mem, uname_rec.clone(), UnamePolicy::default())
        .query(
            UnameQueryOptions {
                all: true,
                ..UnameQueryOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(uname_rec.len(), 1);
    let _ = uname::memory_uname(MemoryProcessClient::new(), UnamePolicy::default());
    let _ = cargo::memory_cargo(MemoryProcessClient::new(), CargoPolicy::default());
    let _ = cargo::spy_cargo(
        MemoryProcessClient::new(),
        ProcessSpyRecorder::new(),
        CargoPolicy::default(),
    );

    let make_reg = make::register(cfg.clone(), MakePolicy::default()).unwrap();
    assert_eq!(make_reg.info().provides(), &[MAKE_BINDING]);
    let make_mem = MemoryProcessClient::new();
    make_mem.push_exit(0, b"", b"");
    let make_rec = ProcessSpyRecorder::new();
    let make_spy = make::spy_make(make_mem, make_rec.clone(), MakePolicy::default());
    make_spy
        .run(
            &MakeRunOptions {
                targets: vec!["all".into()],
                ..MakeRunOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(make_rec.len(), 1);
    let _ = make::memory_make(MemoryProcessClient::new(), MakePolicy::default());

    let nodejs_reg = nodejs::register(cfg.clone(), NodeJsPolicy::default()).unwrap();
    assert_eq!(nodejs_reg.info().provides(), &[NODEJS_BINDING]);
    let nodejs_mem = MemoryProcessClient::new();
    nodejs_mem.push_exit(0, b"v22.0.0\n", b"");
    let nodejs_rec = ProcessSpyRecorder::new();
    nodejs::spy_nodejs(nodejs_mem, nodejs_rec.clone(), NodeJsPolicy::default())
        .version(timeout)
        .unwrap();
    assert_eq!(
        nodejs_rec.entries()[0].request.argv,
        vec!["node", "--version"]
    );
    let _ = nodejs::memory_nodejs(MemoryProcessClient::new(), NodeJsPolicy::default());

    let pg_reg = pg::register(cfg.clone(), PgPolicy::default()).unwrap();
    assert_eq!(pg_reg.info().provides(), &[PG_BINDING]);
    let pg_mem = MemoryProcessClient::new();
    pg_mem.push_exit(0, b"1\n", b"");
    let pg_rec = ProcessSpyRecorder::new();
    pg::spy_pg(pg_mem, pg_rec.clone(), PgPolicy::default())
        .psql(
            &PsqlOptions::sql(PgConnection::default(), "SELECT 1"),
            timeout,
        )
        .unwrap();
    assert_eq!(pg_rec.len(), 1);
    let _ = pg::memory_pg(MemoryProcessClient::new(), PgPolicy::default());

    let sys_reg = systemd::register(cfg.clone(), SystemdPolicy::default()).unwrap();
    assert_eq!(sys_reg.info().provides(), &[SYSTEMD_BINDING]);
    let sys_mem = MemoryProcessClient::new();
    sys_mem.push_exit(0, b"active\n", b"");
    let sys_rec = ProcessSpyRecorder::new();
    systemd::spy_systemd(sys_mem, sys_rec.clone(), SystemdPolicy::default())
        .is_active(&SystemctlOptions::system("forge.service"), timeout)
        .unwrap();
    assert_eq!(sys_rec.len(), 1);
    let _ = systemd::memory_systemd(MemoryProcessClient::new(), SystemdPolicy::default());

    let ssh_reg = ssh::register(cfg.clone(), SshPolicy::default()).unwrap();
    assert_eq!(ssh_reg.info().provides(), &[SSH_BINDING]);
    let ssh_mem = MemoryProcessClient::new();
    ssh_mem.push_exit(0, b"ok\n", b"");
    let ssh_rec = ProcessSpyRecorder::new();
    ssh::spy_ssh(ssh_mem, ssh_rec.clone(), SshPolicy::default())
        .exec(
            &SshExecOptions {
                host: "h".into(),
                argv: vec!["true".into()],
                ..SshExecOptions::default()
            },
            timeout,
        )
        .unwrap();
    assert_eq!(ssh_rec.len(), 1);
    let _ = ssh::memory_ssh(MemoryProcessClient::new(), SshPolicy::default());

    let rclone_reg = rclone::register(cfg.clone(), RclonePolicy::default()).unwrap();
    assert_eq!(rclone_reg.info().provides(), &[RCLONE_BINDING]);
    let rclone_mem = MemoryProcessClient::new();
    rclone_mem.push_exit(0, b"", b"");
    let rclone_rec = ProcessSpyRecorder::new();
    rclone::spy_rclone(rclone_mem, rclone_rec.clone(), RclonePolicy::default())
        .size(
            &RcloneTargetOptions {
                target: RcloneLocation::remote("gdrive", "box"),
                common: RcloneCommonOptions::default(),
            },
            timeout,
        )
        .unwrap();
    assert_eq!(rclone_rec.len(), 1);
    let _ = rclone::memory_rclone(MemoryProcessClient::new(), RclonePolicy::default());

    let trunk_reg = trunk::register(cfg.clone(), TrunkPolicy::default()).unwrap();
    assert_eq!(trunk_reg.info().provides(), &[TRUNK_BINDING]);
    let trunk_mem = MemoryProcessClient::new();
    trunk_mem.push_exit(0, b"trunk 0.21\n", b"");
    let trunk_rec = ProcessSpyRecorder::new();
    trunk::spy_trunk(trunk_mem, trunk_rec.clone(), TrunkPolicy::default())
        .version(timeout)
        .unwrap();
    assert_eq!(trunk_rec.len(), 1);
    let _ = trunk::memory_trunk(MemoryProcessClient::new(), TrunkPolicy::default());

    let py_reg = python::register(cfg.clone(), PythonPolicy::default()).unwrap();
    assert_eq!(py_reg.info().provides(), &[PYTHON_BINDING]);
    let py_mem = MemoryProcessClient::new();
    py_mem.push_exit(0, b"Python 3.12\n", b"");
    let py_rec = ProcessSpyRecorder::new();
    python::spy_python(py_mem, py_rec.clone(), PythonPolicy::default())
        .version(timeout)
        .unwrap();
    assert_eq!(py_rec.len(), 1);
    let _ = python::memory_python(MemoryProcessClient::new(), PythonPolicy::default());

    // register_with + Registry freeze + Factory::create works cleanly
    let pg_double = MemoryProcessClient::new();
    pg_double.push_exit(0, b"pong\n", b"");
    let (_, pg_factory) = Registry::new()
        .register(pg::register_with(cfg, pg_double, PgPolicy::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let standalone_pg = pg_factory.create().unwrap();
    let res = standalone_pg
        .psql(
            &PsqlOptions::sql(PgConnection::default(), "SELECT 1"),
            timeout,
        )
        .unwrap();
    assert_eq!(res.stdout, "pong\n");
}
