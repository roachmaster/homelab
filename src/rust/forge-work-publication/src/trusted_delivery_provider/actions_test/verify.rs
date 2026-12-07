use super::*;

#[test]
fn verify_rejects_branch_scope_and_profile_mismatches_before_spool_creation() {
    for (extra, value, expected) in [
        (
            "branch_scope",
            Value::Null,
            "CI submission requires a trusted branch_scope or source_branch",
        ),
        (
            "source_branch",
            json!("feature/codex"),
            "CI submission branch_scope does not match source_branch",
        ),
        (
            "verification_profile",
            json!("forge-sdlc-jenkins-v2"),
            "CI verification profile changed",
        ),
    ] {
        let mut fixture = DeliveryFixture::new();
        let mut request = verify_request();
        request["branch_scope"] = json!("detached");
        request[extra] = value;
        assert_eq!(
            fixture
                .port
                .verify(&request, &lease_ok)
                .unwrap_err()
                .to_string(),
            expected
        );
        assert!(!fixture.port.config.spool_root.exists());
        assert!(!fixture.action_path("jenkins.json").exists());
        fixture.assert_finished();
    }
}
