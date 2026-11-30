use super::*;
use serde_json::json;

#[test]
fn utc_stamps_and_admission() {
    assert!(utc_stamp("2026-11-27T10:00:00Z").is_ok());
    assert!(utc_stamp("2026-11-27T10:00:00+00:00").is_ok());
    assert!(utc_stamp("2026-11-27T10:00:00+01:00").is_err());
    assert!(utc_stamp("2026-11-27T10:00:00").is_err());
    assert!(utc_stamp("not a stamp").is_err());
    let epoch = utc_stamp("1970-01-01T00:00:00Z").unwrap();
    assert_eq!(epoch, 0.0);
    let job = json!({"hosted_deadline_at": "2026-11-28T10:00:00Z"});
    assert!(admitted_after(&job, "2026-11-27T10:00:00Z").unwrap());
    assert!(!admitted_after(&job, "2026-11-27T10:00:01Z").unwrap());
    assert!(admitted_after(&json!({}), "2026-11-27T10:00:00Z").is_err());
}

#[test]
fn config_selection_rules() {
    let root = PathBuf::from("/srv/state");
    assert!(NativeIdentityConfig::new(root.clone(), LEGACY, None).is_ok());
    assert!(
        NativeIdentityConfig::new(root.clone(), LEGACY, Some("2026-11-27T00:00:00Z".into()))
            .is_err()
    );
    assert!(NativeIdentityConfig::new(root.clone(), PROTOCOL, None).is_err());
    assert!(
        NativeIdentityConfig::new(root.clone(), PROTOCOL, Some("2026-11-27T00:00:00Z".into()))
            .is_ok()
    );
    assert!(NativeIdentityConfig::new(PathBuf::from("relative"), LEGACY, None).is_err());
}
