use crate::process::{
    Config, EnvPolicy, ProcessError, ProcessRequest, StdinPolicy, StdioPolicy, TeardownPolicy,
    TimeoutPolicy, UnixCredentials,
};
use std::collections::BTreeMap;
use std::time::Duration;

fn valid_request() -> ProcessRequest {
    ProcessRequest {
        argv: vec!["/bin/true".into()],
        cwd: None,
        env: EnvPolicy::Inherit,
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: None,
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

#[test]
fn rejects_empty_or_whitespace_argv() {
    let cfg = Config::default();
    let mut req = valid_request();
    req.argv.clear();
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    req.argv = vec!["   ".into()];
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    req.argv = vec!["/bin/echo".into(), "bad\0arg".into()];
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));
}

#[test]
fn enforces_timeout_policies_and_config_bounds() {
    let mut req = valid_request();
    req.timeout = TimeoutPolicy::Bounded(Duration::ZERO);
    assert!(matches!(
        req.validate(&Config::default()),
        Err(ProcessError::InvalidRequest(_))
    ));

    req.timeout = TimeoutPolicy::Unbounded;
    assert!(matches!(
        req.validate(&Config::default()),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(req.validate(&Config::allow_unbounded()).is_ok());

    req.timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));
    let capped = Config {
        allow_unbounded: false,
        max_capture_bytes: None,
        max_timeout: Some(Duration::from_secs(10)),
    };
    assert!(matches!(
        req.validate(&capped),
        Err(ProcessError::InvalidRequest(_))
    ));
}

#[test]
fn rejects_zero_capture_caps_and_conflicting_group_policies() {
    let cfg = Config::default();

    let mut req = valid_request();
    req.stdio = StdioPolicy::Capture {
        max_stdout: Some(0),
        max_stderr: None,
        discard_stderr: false,
    };
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    let mut req = valid_request();
    req.stdio = StdioPolicy::Capture {
        max_stdout: None,
        max_stderr: Some(0),
        discard_stderr: false,
    };
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    let mut req = valid_request();
    req.teardown = TeardownPolicy::ProcessGroup {
        grace: Duration::ZERO,
        kill_wait: Duration::ZERO,
    };
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    let mut req = valid_request();
    req.stdin = StdinPolicy::Inherit;
    req.teardown = TeardownPolicy::ProcessGroup {
        grace: Duration::from_secs(2),
        kill_wait: Duration::from_secs(2),
    };
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));
}

#[test]
fn rejects_invalid_env_entries_and_unacknowledged_supplementary_groups() {
    let cfg = Config::default();

    let mut req = valid_request();
    req.env = EnvPolicy::Cleared {
        retain: vec!["".into()],
        set: BTreeMap::new(),
    };
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    let mut set = BTreeMap::new();
    set.insert("KEY".into(), "val\0ue".into());
    req.env = EnvPolicy::Cleared {
        retain: vec!["PATH".into()],
        set,
    };
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    let mut req = valid_request();
    req.credentials = Some(UnixCredentials {
        uid: 1000,
        gid: 1000,
        clear_supplementary_groups: true,
    });
    assert!(matches!(
        req.validate(&cfg),
        Err(ProcessError::InvalidRequest(_))
    ));

    req.credentials = Some(UnixCredentials::uid_gid_only(1000, 1000));
    assert!(req.validate(&cfg).is_ok());
}
