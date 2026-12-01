use super::*;

#[test]
fn store_families_match_python() {
    assert_eq!(
        WorkerError::lease_expired(),
        WorkerError::store(409, "lease_expired", "Attempt lease is not active")
    );
    assert_eq!(
        WorkerError::access_denied(),
        WorkerError::store(
            403,
            "denied",
            "Worker role lacks required grant or attempt ownership"
        )
    );
}
