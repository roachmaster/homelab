//! Only validated identifiers may be quoted into a generated statement.

use crate::util::{is_service_dns, quote_identifier, valid_fields};

#[test]
fn validates_metadata_and_bounds_text_fields() {
    assert_eq!(
        quote_identifier("owner_id").as_deref(),
        Some("\"owner_id\"")
    );
    for invalid in ["", "agent.labels", "Owner", "_x\";"] {
        assert!(quote_identifier(invalid).is_none());
    }
    assert!(is_service_dns("postgres.database.svc.cluster.local"));
    assert!(!is_service_dns("postgres.example.com"));
    assert!(valid_fields(
        &[("label".into(), "x".repeat(1024))].into(),
        &["label".into()]
    ));
    assert!(!valid_fields(
        &[("label".into(), "x".repeat(1025))].into(),
        &["label".into()]
    ));
}
