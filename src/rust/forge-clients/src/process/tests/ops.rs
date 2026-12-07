use crate::process::boot::memory::MemoryProcessClient;
use crate::process::{
    EnvPolicy, ProcessOps, ProcessRequest, ProcessService, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy, UnixCredentials,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn fluent_process_call_produces_byte_identical_request_to_raw_struct() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"ok\n", b"");
    let svc = ProcessService::from_io(double.clone());
    let ops: &dyn ProcessOps = &svc;

    let expected = ProcessRequest {
        argv: vec!["/usr/bin/env".into(), "-0".into(), "FOO".into()],
        cwd: Some(PathBuf::from("/workspace")),
        env: EnvPolicy::Cleared {
            retain: vec!["PATH".into()],
            set: BTreeMap::from([("LANG".into(), "C".into())]),
        },
        stdin: StdinPolicy::Bytes(b"payload".to_vec()),
        stdio: StdioPolicy::Capture {
            max_stdout: Some(1024),
            max_stderr: Some(256),
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(12)),
        teardown: TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(1),
        },
        credentials: Some(UnixCredentials::uid_gid_only(1000, 1000)),
    };

    let call = ops
        .call("/usr/bin/env")
        .arg("-0")
        .args(["FOO"])
        .cwd("/workspace")
        .env(EnvPolicy::Cleared {
            retain: vec!["PATH".into()],
            set: BTreeMap::from([("LANG".into(), "C".into())]),
        })
        .stdin_bytes(b"payload".to_vec())
        .stdio(StdioPolicy::Capture {
            max_stdout: Some(1024),
            max_stderr: Some(256),
            discard_stderr: false,
        })
        .bounded_timeout(Duration::from_secs(12))
        .teardown(TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(1),
        })
        .credentials(UnixCredentials::uid_gid_only(1000, 1000));

    assert_eq!(call.build(), &expected);
    let resp = call.execute().unwrap();
    assert_eq!(resp.stdout, b"ok\n");
    assert_eq!(double.recorded_requests(), vec![expected]);
}
