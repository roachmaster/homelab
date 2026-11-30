use forge_clients::kill::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use std::time::Duration;

#[test]
fn builds_exact_kill_argv_for_all_signals_and_liveness_probe() {
    let mem = MemoryProcessClient::new();
    for _ in 0..6 {
        mem.push_exit(0, b"", b"");
    }
    mem.push_exit(0, b"", b"");
    mem.push_exit(1, b"", b"No such process\n");

    let client = KillClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    let signals = [
        Signal::Term,
        Signal::Kill,
        Signal::Int,
        Signal::Hup,
        Signal::Usr1,
        Signal::Usr2,
    ];
    for sig in signals {
        client.send(4242, sig, timeout).unwrap();
    }
    assert!(client.probe(4242, timeout).unwrap());
    assert!(!client.probe(9999, timeout).unwrap());

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 8);
    assert_eq!(reqs[0].argv, vec!["kill", "-s", "TERM", "--", "4242"]);
    assert_eq!(reqs[1].argv, vec!["kill", "-s", "KILL", "--", "4242"]);
    assert_eq!(reqs[2].argv, vec!["kill", "-s", "INT", "--", "4242"]);
    assert_eq!(reqs[3].argv, vec!["kill", "-s", "HUP", "--", "4242"]);
    assert_eq!(reqs[4].argv, vec!["kill", "-s", "USR1", "--", "4242"]);
    assert_eq!(reqs[5].argv, vec!["kill", "-s", "USR2", "--", "4242"]);
    assert_eq!(reqs[6].argv, vec!["kill", "-0", "--", "4242"]);
    assert_eq!(reqs[7].argv, vec!["kill", "-0", "--", "9999"]);
}

#[test]
fn rejects_zero_pid_purely_without_consuming_queue() {
    let mem = MemoryProcessClient::new();
    let client = KillClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.send(0, Signal::Term, timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.probe(0, timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
