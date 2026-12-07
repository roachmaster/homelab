use crate::process::session::{
    MemoryProcessSession, ProcessSessionConfig, ProcessSessionOps, ProcessSessionService,
    StreamEvent, StreamKind, StreamSpawnRequest, SystemProcessSession,
};
use crate::process::types::{EnvPolicy, ExitStatus, UnixCredentials};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn offline_process_session_validates_and_runs_memory_and_system() {
    assert!(StreamSpawnRequest {
        argv: vec![],
        cwd: None,
        env: EnvPolicy::Inherit,
        piped_stdin: false,
        credentials: None,
    }
    .validate()
    .is_err());

    let mut bad_env = BTreeMap::new();
    bad_env.insert("BAD=KEY".into(), "val".into());
    assert!(StreamSpawnRequest {
        argv: vec!["/bin/true".into()],
        cwd: None,
        env: EnvPolicy::Cleared {
            retain: vec![],
            set: bad_env,
        },
        piped_stdin: false,
        credentials: None,
    }
    .validate()
    .is_err());

    assert!(StreamSpawnRequest {
        argv: vec!["/bin/true".into()],
        cwd: None,
        env: EnvPolicy::Inherit,
        piped_stdin: false,
        credentials: Some(UnixCredentials {
            uid: 1000,
            gid: 1000,
            clear_supplementary_groups: true,
        }),
    }
    .validate()
    .is_err());

    let mem = MemoryProcessSession::new();
    mem.push_session(
        vec![
            (StreamKind::Stdout, StreamEvent::Chunk(b"out\n".to_vec())),
            (StreamKind::Stderr, StreamEvent::Chunk(b"err\n".to_vec())),
            (StreamKind::Stdout, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );
    let svc = ProcessSessionService::new(Arc::new(mem));
    assert!(!format!("{svc:?}").is_empty());
    let mut handle = svc
        .spawn(StreamSpawnRequest {
            argv: vec!["/bin/true".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            piped_stdin: true,
            credentials: None,
        })
        .unwrap();
    handle.write_stdin(b"ping").unwrap();
    let _ = handle.try_recv();
    let _ = handle.recv_timeout(Duration::from_millis(5));
    let _ = handle.try_wait().unwrap();
    assert_eq!(
        handle
            .wait_timeout(Duration::from_millis(5))
            .unwrap()
            .code(),
        Some(0)
    );
    handle.close_stdin();
    let _ = handle.terminate_and_reap(Duration::from_millis(5), Duration::from_millis(5));

    // Real SystemProcessSession spawning current test binary with --list
    let sys = SystemProcessSession::new(ProcessSessionConfig);
    let _ = sys.config();
    let exe = std::env::current_exe().unwrap();
    let mut real = sys
        .spawn(StreamSpawnRequest {
            argv: vec![exe.display().to_string(), "--list".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            piped_stdin: false,
            credentials: None,
        })
        .unwrap();
    assert!(real.pid() > 0);
    let status = real.wait_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(status.code(), Some(0));
    while real.try_recv().is_some() {}
}
