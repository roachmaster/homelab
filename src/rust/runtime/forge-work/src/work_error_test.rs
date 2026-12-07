use super::*;

#[test]
fn test_rejected() {
    let error = WorkError::rejected(400, "invalid_request");
    match &error {
        WorkError::Rejected { status, code } => {
            assert_eq!(*status, 400);
            assert_eq!(code, "invalid_request");
        }
        other => panic!("wrong variant: {other:?}"),
    }
    assert_eq!(error.to_string(), "rejected 400: invalid_request");
}

#[test]
fn test_not_found() {
    let error = WorkError::not_found("task");
    match &error {
        WorkError::NotFound { what } => assert_eq!(what, "task"),
        other => panic!("wrong variant: {other:?}"),
    }
    assert_eq!(error.to_string(), "not found: task");
}

#[test]
fn test_store() {
    let error = WorkError::store("database connection failed");
    match &error {
        WorkError::Store { message } => {
            assert_eq!(message, "database connection failed")
        }
        other => panic!("wrong variant: {other:?}"),
    }
    assert_eq!(
        error.to_string(),
        "store failure: database connection failed"
    );
}
