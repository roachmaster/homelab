//! Layer 2 component boot-conformance tests for `forge-clients`.

use forge_clients::boot::{
    register, CoreMode, FacadeConfig, FacadeError, GitConfig, DISK_BINDING, FACADE_BINDING,
    FS_BINDING, GIT_BINDING, GROUP_ID, NODE_BINDING, PROCESS_BINDING, PROCESS_STREAMING_BINDING,
};
use forge_clients::disk::{
    DiskConfig, DiskError, DiskOperation, DiskRequest, DiskResponse, DiskSpyRecorder,
    MemoryDiskClient, RecordedDiskError,
};
use forge_clients::fs::{FsRequest, FsSpyRecorder, MemoryFsClient};
use forge_clients::git::{GitError, GitPolicy};
use forge_clients::node::{
    MemoryNodeClient, NodeConfig, NodeError, NodeInfo, NodeRequest, NodeResponse, NodeSpyRecorder,
};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{
    self, Config as ProcessConfig, EnvPolicy, ExitStatus, MemoryProcessSession, ProcessError,
    ProcessRequest, ProcessResponse, ProcessSpyRecorder, SessionSpyRecorder, StdinPolicy,
    StdioPolicy, StreamEvent, StreamKind, StreamSpawnRequest, TeardownPolicy, TimeoutPolicy,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[test]
fn standalone_bounded_process_boot_executes_a_local_probe() {
    let group = process::register(ProcessConfig::default()).unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    let provider = Singleton::new(factories.bounded.create().unwrap());
    let test_binary = std::env::current_exe().unwrap();
    let receipt = provider
        .acquire()
        .unwrap()
        .execute(ProcessRequest {
            argv: vec![test_binary.display().to_string(), "--list".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(16 * 1024),
                max_stderr: Some(4096),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .unwrap();
    assert_eq!(receipt.status, ExitStatus::Exited(0));
    assert!(receipt.cleanup_confirmed);
    assert!(String::from_utf8_lossy(&receipt.stdout)
        .contains("standalone_bounded_process_boot_executes_a_local_probe: test"));
}

// Conformance Test 1: effect-free register and dynamic enabled-client bindings
#[test]
fn conformance_register_is_effect_free_and_publishes_only_enabled_bindings() {
    let invalid = FacadeConfig::empty().with_disk(CoreMode::production(DiskConfig::Native {
        initial_directory: PathBuf::from("not-absolute"),
    }));
    assert!(matches!(
        register(invalid),
        Err(FacadeError::Configuration(_))
    ));

    let proc_mem = MemoryProcessClient::new();
    let git_mem = MemoryProcessClient::new();
    let cfg = FacadeConfig::empty()
        .with_process(CoreMode::memory(proc_mem.clone()))
        .with_git(GitConfig::memory(git_mem.clone(), GitPolicy::default()));
    let prepared = register(cfg).unwrap();

    assert_eq!(prepared.info().id(), GROUP_ID);
    assert_eq!(
        prepared.info().provides(),
        &[FACADE_BINDING, PROCESS_BINDING, GIT_BINDING]
    );
    assert!(prepared.info().requires().is_empty());
    assert!(proc_mem.recorded_requests().is_empty());
    assert!(git_mem.recorded_requests().is_empty());
}

// Conformance Test 2: duplicate group and conflicting binding rejection preserve Registry
#[test]
fn conformance_duplicate_and_conflict_rejection_preserve_registry() {
    let reg = Registry::new()
        .register(register(FacadeConfig::empty()).unwrap())
        .unwrap();

    let dup = reg
        .register(register(FacadeConfig::empty()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(PreparedGroup::new("forge.clients.conflict", &[FACADE_BINDING], &[], ()).unwrap())
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: FACADE_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );

    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved after rejection");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: omitted client fails consumer requires at Registry::freeze()
#[test]
fn conformance_disabled_client_fails_downstream_requires_at_freeze() {
    let git_consumer = || {
        PreparedGroup::new(
            "forge.clients.test_git_consumer",
            &["forge.clients.test_git_consumer.svc"],
            &[FACADE_BINDING, GIT_BINDING],
            (),
        )
        .unwrap()
    };

    // Facade registered with process only (git omitted).
    let facade_without_git =
        register(FacadeConfig::empty().with_process(CoreMode::memory(MemoryProcessClient::new())))
            .unwrap();

    let missing = Registry::new()
        .register(facade_without_git)
        .unwrap()
        .register(git_consumer())
        .unwrap()
        .freeze()
        .expect_err("omitted git client must fail Registry::freeze()");
    assert_eq!(
        missing.reason(),
        &ValidationError::MissingRequirement {
            group: "forge.clients.test_git_consumer".into(),
            binding: GIT_BINDING.into(),
        }
    );

    let misordered = Registry::new()
        .register(git_consumer())
        .unwrap()
        .register(
            register(FacadeConfig::empty().with_git(GitConfig::memory(
                MemoryProcessClient::new(),
                GitPolicy::default(),
            )))
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .expect_err("consumer registered before forge.clients fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over Memory & Spy cores
#[test]
fn conformance_facade_provider_executes_all_clients_over_memory_and_spy_cores() {
    let proc_mem = MemoryProcessClient::new();
    proc_mem.push_exit(0, b"proc-ok\n", b"");

    let git_mem = MemoryProcessClient::new();
    git_mem.push_exit(0, b"deadbeef\n", b"");
    let git_spy_recorder = ProcessSpyRecorder::new();

    let disk_mem = MemoryDiskClient::new();
    disk_mem.push_response(DiskResponse::WorkingDirectory(PathBuf::from("/workspace")));
    disk_mem.push_error(DiskError::InvalidPath {
        operation: DiskOperation::List,
        path: PathBuf::new(),
    });
    let disk_spy_recorder = DiskSpyRecorder::new();

    let node_mem = MemoryNodeClient::new();
    node_mem.push_response(NodeResponse::Info(NodeInfo {
        id: "worker-1".into(),
        target_os: "linux",
        target_arch: "x86_64",
    }));
    let node_spy_recorder = NodeSpyRecorder::new();

    let facade_group = register(
        FacadeConfig::empty()
            .with_process(CoreMode::memory(proc_mem.clone()))
            .with_git(GitConfig::spy_memory(
                git_mem.clone(),
                git_spy_recorder.clone(),
                GitPolicy::default().with_no_optional_locks(true),
            ))
            .with_disk(CoreMode::spy_memory(
                disk_mem.clone(),
                disk_spy_recorder.clone(),
            ))
            .with_node(CoreMode::spy_memory(
                node_mem.clone(),
                node_spy_recorder.clone(),
            )),
    )
    .unwrap();
    assert_eq!(
        facade_group.info().provides(),
        &[
            FACADE_BINDING,
            PROCESS_BINDING,
            GIT_BINDING,
            DISK_BINDING,
            NODE_BINDING,
        ]
    );

    let consumer_group = PreparedGroup::new(
        "forge.clients.conformance_consumer",
        &["forge.clients.conformance_consumer.svc"],
        &[
            FACADE_BINDING,
            PROCESS_BINDING,
            GIT_BINDING,
            DISK_BINDING,
            NODE_BINDING,
        ],
        (),
    )
    .unwrap();

    let frozen = Registry::new()
        .register(facade_group)
        .unwrap()
        .register(consumer_group)
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), ()) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    // InstanceProvider<Arc<Clients>> lease works directly.
    let leased: &Arc<_> = facade.acquire().unwrap();
    assert!(leased.process().is_ok());

    // 1. ProcessOps + fluent ProcessCall
    let proc_resp = facade
        .process_call("/bin/echo")
        .unwrap()
        .arg("hello")
        .env(EnvPolicy::Inherit)
        .stdin(StdinPolicy::Null)
        .bounded_timeout(Duration::from_secs(5))
        .execute()
        .unwrap();
    assert_eq!(proc_resp.status, ExitStatus::Exited(0));
    assert_eq!(proc_resp.stdout, b"proc-ok\n");
    assert_eq!(proc_mem.recorded_requests().len(), 1);

    // 2. GitOps + fluent GitRepo over SpyIoClient wrapping MemoryProcessClient
    let sha = facade
        .git_repo(Path::new("/repo"))
        .unwrap()
        .timeout(Duration::from_secs(9))
        .run_bytes(&["rev-parse", "HEAD"])
        .unwrap();
    assert_eq!(sha, b"deadbeef\n");
    let git_entries = git_spy_recorder.entries();
    assert_eq!(git_entries.len(), 1);
    assert_eq!(git_entries[0].seq, 1);
    assert_eq!(
        git_entries[0].request.timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(9))
    );
    assert!(git_entries[0]
        .request
        .argv
        .contains(&"--no-optional-locks".to_string()));
    assert!(matches!(
        &git_entries[0].outcome,
        Ok(ProcessResponse {
            status: ExitStatus::Exited(0),
            ..
        })
    ));

    // 3. DiskOps over SpyIoClient capturing both Ok and Err outcomes
    assert_eq!(
        facade.disk().unwrap().pwd().unwrap(),
        PathBuf::from("/workspace")
    );
    assert!(matches!(
        facade.disk().unwrap().list(PathBuf::new()),
        Err(DiskError::InvalidPath {
            operation: DiskOperation::List,
            ..
        })
    ));
    let disk_entries = disk_spy_recorder.entries();
    assert_eq!(disk_entries.len(), 2);
    assert_eq!(disk_entries[0].request, DiskRequest::Pwd);
    assert_eq!(
        disk_entries[0].outcome,
        Ok(DiskResponse::WorkingDirectory(PathBuf::from("/workspace")))
    );
    assert_eq!(
        disk_entries[1].outcome,
        Err(RecordedDiskError::InvalidPath {
            operation: DiskOperation::List,
            path: PathBuf::new(),
        })
    );

    // 4. NodeOps over SpyIoClient
    let node_info = facade.node().unwrap().info().unwrap();
    assert_eq!(node_info.id, "worker-1");
    let node_entries = node_spy_recorder.entries();
    assert_eq!(node_entries.len(), 1);
    assert_eq!(node_entries[0].request, NodeRequest::Info);
    assert_eq!(
        node_entries[0].outcome,
        Ok(NodeResponse::Info(NodeInfo {
            id: "worker-1".into(),
            target_os: "linux",
            target_arch: "x86_64",
        }))
    );

    // 5. Direct manual construction with omitted client still fails cleanly on call
    let process_only = register(
        FacadeConfig::empty().with_process(CoreMode::production(ProcessConfig::default())),
    )
    .unwrap();
    let (_, f) = Registry::new()
        .register(process_only)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let partial = f.create().unwrap();
    assert!(matches!(
        partial.git(),
        Err(FacadeError::DisabledClient {
            client: "git",
            binding: GIT_BINDING,
        })
    ));
    assert!(!matches!(partial.git(), Err(FacadeError::Configuration(_))));
    let _ = GitError::CleanupUnconfirmed;
    let _ = ProcessError::Io(String::new());
    let _ = NodeError::UnexpectedResponse;
    let _ = NodeConfig::Local { id: "x".into() };
}

#[test]
fn conformance_fs_facade_enforces_binding_and_executes_through_spy_memory() {
    let fs_consumer = || {
        PreparedGroup::new(
            "forge.clients.test_fs_consumer",
            &["forge.clients.test_fs_consumer.svc"],
            &[FACADE_BINDING, FS_BINDING],
            (),
        )
        .unwrap()
    };

    let missing = Registry::new()
        .register(register(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(fs_consumer())
        .unwrap()
        .freeze()
        .expect_err("omitted fs client must fail freeze");
    assert_eq!(
        missing.reason(),
        &ValidationError::MissingRequirement {
            group: "forge.clients.test_fs_consumer".into(),
            binding: FS_BINDING.into(),
        }
    );

    let mem = MemoryFsClient::new();
    mem.seed_file("/cfg/policy.yaml", b"v: 1\n");
    let rec = FsSpyRecorder::new();
    let cfg = FacadeConfig::empty().with_fs(CoreMode::spy_memory(mem, rec.clone()));
    let frozen = Registry::new()
        .register(register(cfg).unwrap())
        .unwrap()
        .register(fs_consumer())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), f), ()) = frozen.into_factories();
    let facade = f.create().unwrap();

    assert_eq!(
        facade
            .fs()
            .unwrap()
            .read_bytes(PathBuf::from("/cfg/policy.yaml"))
            .unwrap(),
        b"v: 1\n"
    );
    facade
        .fs()
        .unwrap()
        .write_bytes(PathBuf::from("/cfg/out.txt"), b"ok".to_vec())
        .unwrap();
    let entries = rec.entries();
    assert_eq!(entries.len(), 2);
    assert!(matches!(entries[0].request, FsRequest::ReadBytes(_)));
    assert!(matches!(entries[1].request, FsRequest::WriteBytes { .. }));
}

#[test]
fn conformance_process_streaming_facade_enforces_binding_and_runs_over_spy_memory() {
    let consumer = || {
        PreparedGroup::new(
            "forge.clients.test_streaming_consumer",
            &["forge.clients.test_streaming_consumer.svc"],
            &[FACADE_BINDING, PROCESS_STREAMING_BINDING],
            (),
        )
        .unwrap()
    };

    let missing = Registry::new()
        .register(register(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("omitted process-streaming client must fail freeze");
    assert_eq!(
        missing.reason(),
        &ValidationError::MissingRequirement {
            group: "forge.clients.test_streaming_consumer".into(),
            binding: PROCESS_STREAMING_BINDING.into(),
        }
    );

    let mem = MemoryProcessSession::new();
    mem.push_session(
        vec![
            (
                StreamKind::Stdout,
                StreamEvent::Chunk(b"chunk-1\n".to_vec()),
            ),
            (StreamKind::Stdout, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );
    let rec = SessionSpyRecorder::new();
    let cfg = FacadeConfig::empty().with_process_session(CoreMode::spy_memory(mem, rec.clone()));
    let frozen = Registry::new()
        .register(register(cfg).unwrap())
        .unwrap()
        .register(consumer())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), f), ()) = frozen.into_factories();
    let facade = f.create().unwrap();

    let mut handle = facade
        .process_session()
        .unwrap()
        .spawn(StreamSpawnRequest {
            argv: vec!["worker-step".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            piped_stdin: true,
            credentials: None,
        })
        .unwrap();
    handle.write_stdin(b"ping\n").unwrap();
    handle.close_stdin();
    assert_eq!(
        handle.recv_timeout(Duration::from_millis(10)),
        Some((
            StreamKind::Stdout,
            StreamEvent::Chunk(b"chunk-1\n".to_vec())
        ))
    );
    assert_eq!(
        handle.recv_timeout(Duration::from_millis(10)),
        Some((StreamKind::Stdout, StreamEvent::Eof))
    );
    assert_eq!(
        handle.wait_timeout(Duration::from_millis(10)).unwrap(),
        ExitStatus::Exited(0)
    );
    let entries = rec.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].request.argv, vec!["worker-step"]);
    assert!(entries[0].outcome.is_ok());
}
