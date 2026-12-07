//! Facade runtime creation and provider acquisition tests.

#[cfg(any(feature = "process", feature = "disk", feature = "node"))]
use crate::boot::CoreMode;
use crate::boot::FacadeConfig;
#[cfg(any(
    feature = "process",
    feature = "git",
    feature = "disk",
    feature = "node"
))]
use crate::boot::FacadeError;
#[cfg(feature = "git")]
use crate::boot::GitConfig;

#[test]
fn facade_config_validate_rejects_invalid_enabled_configs_purely() {
    assert!(FacadeConfig::empty().validate().is_ok());

    #[cfg(feature = "process")]
    {
        let bad_process =
            FacadeConfig::empty().with_process(CoreMode::production(crate::process::Config {
                allow_unbounded: false,
                max_capture_bytes: Some(0),
                max_timeout: None,
            }));
        assert!(matches!(
            bad_process.validate(),
            Err(FacadeError::Configuration(_))
        ));
    }

    #[cfg(feature = "git")]
    {
        let bad_git = FacadeConfig::empty().with_git(GitConfig::production(
            crate::process::Config {
                allow_unbounded: false,
                max_capture_bytes: None,
                max_timeout: Some(std::time::Duration::from_secs(5)),
            },
            crate::git::GitPolicy::default().with_timeout(std::time::Duration::from_secs(30)),
        ));
        assert!(matches!(
            bad_git.validate(),
            Err(FacadeError::Configuration(_))
        ));
    }

    #[cfg(feature = "disk")]
    {
        let bad_disk = FacadeConfig::empty().with_disk(CoreMode::production(
            crate::disk::DiskConfig::Native {
                initial_directory: std::path::PathBuf::from("relative/path"),
            },
        ));
        assert!(matches!(
            bad_disk.validate(),
            Err(FacadeError::Configuration(_))
        ));
    }

    #[cfg(feature = "node")]
    {
        let bad_node =
            FacadeConfig::empty().with_node(CoreMode::production(crate::node::NodeConfig::Local {
                id: "bad/id".into(),
            }));
        assert!(matches!(
            bad_node.validate(),
            Err(FacadeError::Configuration(_))
        ));
    }
}
