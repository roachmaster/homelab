use crate::process::{
    EnvPolicy, ExitStatus, MemoryProcessSession, ProcessSessionOps, SessionSpyRecorder,
    SpyProcessSession, StreamEvent, StreamKind, StreamSpawnRequest, SystemProcessSession,
};
use std::sync::Arc;
use std::time::Duration;

#[test]
fn system_session_streams_stdout_writes_stdin_and_reaps() {
    let session = SystemProcessSession::default();
    let mut handle = session
        .spawn(StreamSpawnRequest {
            argv: vec!["/bin/sh".into(), "-c".into(), "cat".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            piped_stdin: true,
            credentials: None,
        })
        .unwrap();
    handle.write_stdin(b"hello-stream\n").unwrap();
    handle.close_stdin();

    let mut out = Vec::new();
    let (mut got_out_eof, mut got_err_eof) = (false, false);
    while !(got_out_eof && got_err_eof) {
        let Some((kind, ev)) = handle.recv_timeout(Duration::from_secs(2)) else {
            break;
        };
        match (kind, ev) {
            (StreamKind::Stdout, StreamEvent::Chunk(bytes)) => out.extend_from_slice(&bytes),
            (StreamKind::Stdout, StreamEvent::Eof) => got_out_eof = true,
            (StreamKind::Stderr, StreamEvent::Eof) => got_err_eof = true,
            _ => {}
        }
    }
    assert_eq!(out, b"hello-stream\n");
    assert_eq!(
        handle.wait_timeout(Duration::from_secs(2)).unwrap(),
        ExitStatus::Exited(0)
    );
    assert!(handle
        .terminate_and_reap(Duration::from_secs(1), Duration::from_secs(1))
        .unwrap());
}

#[test]
fn memory_and_spy_sessions_record_spawns_and_replay_events() {
    let mem = MemoryProcessSession::new();
    mem.push_session(
        vec![
            (StreamKind::Stdout, StreamEvent::Chunk(b"line1\n".to_vec())),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );
    let rec = SessionSpyRecorder::new();
    let spy = SpyProcessSession::new(Arc::new(mem.clone()), rec.clone());

    let mut handle = spy
        .spawn(StreamSpawnRequest {
            argv: vec!["/bin/echo".into(), "line1".into()],
            cwd: None,
            env: EnvPolicy::Inherit,
            piped_stdin: true,
            credentials: None,
        })
        .unwrap();
    handle.write_stdin(b"in").unwrap();
    assert_eq!(
        handle.recv_timeout(Duration::from_millis(10)),
        Some((StreamKind::Stdout, StreamEvent::Chunk(b"line1\n".to_vec())))
    );
    assert_eq!(
        handle.wait_timeout(Duration::from_millis(10)).unwrap(),
        ExitStatus::Exited(0)
    );
    assert_eq!(mem.recorded_stdin(), vec![b"in".to_vec()]);
    assert_eq!(rec.entries().len(), 1);
    assert!(rec.entries()[0].outcome.is_ok());
}
