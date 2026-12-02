use super::pass_proof::{is_hex, is_int};
use super::*;

#[test]
fn config_validation() {
    assert!(NativeCiProofConfig::new(PathBuf::from("/srv/state"), 1000).is_ok());
    assert!(NativeCiProofConfig::new(PathBuf::from("relative"), 1000).is_err());
    assert!(NativeCiProofConfig::new(PathBuf::from("/srv/../state"), 1000).is_err());
    assert!(NativePostfixProofConfig::new(
        PathBuf::from("/etc/pub.json"),
        PathBuf::from("/srv/state"),
        1000,
        PathBuf::from("/srv/results"),
    )
    .is_ok());
    assert!(NativePostfixProofConfig::new(
        PathBuf::from("pub.json"),
        PathBuf::from("/srv/state"),
        1000,
        PathBuf::from("/srv/results"),
    )
    .is_err());
    assert!(NativePostfixPassConfig::new(
        PathBuf::from("/srv/state"),
        PathBuf::from("/srv/spool"),
        PathBuf::from("/srv/results"),
        1000,
    )
    .is_ok());
    assert!(NativePostfixPassConfig::new(
        PathBuf::from("/srv/state"),
        PathBuf::from("/srv/../spool"),
        PathBuf::from("/srv/results"),
        1000,
    )
    .is_err());
}

#[test]
fn scalar_helpers() {
    assert!(is_int(&json!(3)));
    assert!(!is_int(&json!(true)));
    assert!(!is_int(&json!(1.5)));
    assert!(is_hex(&"a".repeat(40), 40));
    assert!(!is_hex(&"A".repeat(40), 40));
    assert!(!is_hex(&"a".repeat(39), 40));
    assert!(present(&json!({"finish_token": "x"}), "finish_token"));
    assert!(!present(&json!({"finish_token": null}), "finish_token"));
    assert!(!present(&json!({}), "finish_token"));
}
