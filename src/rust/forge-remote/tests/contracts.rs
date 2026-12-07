use forge_remote::{NodeInfo, RemoteError, Target};

fn info() -> NodeInfo {
    NodeInfo {
        node: "node-a".into(),
        target_os: "test".into(),
        target_arch: "fixture".into(),
    }
}

#[test]
fn bounded_address_and_projection_tokens() {
    for id in ["", "has space", "a/b", &"a".repeat(129)] {
        assert_eq!(Target::new(id, "one"), Err(RemoteError::InvalidRequest));
    }
    assert!(Target::new("node-a_1.example", "boot-1").is_ok());
}

#[test]
fn node_info_validate_checks_each_projection_field() {
    assert_eq!(info().validate(), Ok(()));
    for invalid in [
        NodeInfo {
            node: "".into(),
            ..info()
        },
        NodeInfo {
            target_os: "has space".into(),
            ..info()
        },
        NodeInfo {
            target_arch: "a/b".into(),
            ..info()
        },
    ] {
        assert_eq!(invalid.validate(), Err(RemoteError::InvalidResponse));
    }
}

#[test]
fn error_display_names_each_failure_exactly() {
    let cases = [
        (RemoteError::InvalidRequest, "invalid remote request"),
        (RemoteError::InvalidResponse, "invalid remote response"),
        (RemoteError::Unauthenticated, "peer authentication failed"),
        (RemoteError::Forbidden, "operation forbidden"),
        (RemoteError::WrongTarget, "wrong target node or incarnation"),
        (RemoteError::UnknownRoute, "unregistered remote route"),
        (RemoteError::Limit, "remote limit exceeded"),
        (RemoteError::Unavailable, "node observation unavailable"),
        (
            RemoteError::Deadline {
                may_have_executed: false,
            },
            "deadline expired before dispatch",
        ),
        (
            RemoteError::Deadline {
                may_have_executed: true,
            },
            "deadline expired; remote execution may have occurred",
        ),
        (
            RemoteError::Transport {
                may_have_executed: false,
            },
            "transport failed before request send",
        ),
        (
            RemoteError::Transport {
                may_have_executed: true,
            },
            "transport failed; remote execution may have occurred",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message);
    }
}
