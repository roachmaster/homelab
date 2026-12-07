//! PostgreSQL error categories and their stable display text.

use super::*;

#[test]
fn test_categorize() {
    assert!(matches!(
        categorize(Some("42501"), "Access denied"),
        AdapterError::AccessDenied(_)
    ));
    assert!(matches!(
        categorize(
            Some("40001"),
            "Duplicate key value violates unique constraint"
        ),
        AdapterError::OutcomeConflict(_)
    ));
    assert!(matches!(
        categorize(
            Some("23505"),
            "could not serialize access due to concurrent update"
        ),
        AdapterError::OutcomeConflict(_)
    ));
    assert!(matches!(
        categorize(Some("42501"), "result_mismatch"),
        AdapterError::ResultMismatch(_)
    ));
    assert!(matches!(
        categorize(Some("42501"), "lease expired"),
        AdapterError::LeaseExpired(_)
    ));
    assert!(matches!(
        categorize(Some("42501"), "lease lost"),
        AdapterError::LeaseExpired(_)
    ));
    assert!(matches!(
        categorize(None, "unknown error"),
        AdapterError::Sql {
            state: None,
            message: _
        }
    ));
}
