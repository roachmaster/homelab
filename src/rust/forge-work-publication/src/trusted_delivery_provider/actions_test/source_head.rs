use super::*;

#[test]
fn source_head_fetches_only_the_observed_object_and_rechecks_local_identity() {
    for verified in [BASE, ADVANCED] {
        let mut fixture = DeliveryFixture::new();
        fixture.main_ref(BASE);
        let argument = format!("{BASE}^{{commit}}");
        fixture.git(
            Some(fixture.canonical()),
            &["rev-parse", "--verify", &argument],
            None,
            Err(PublicationError::new("fixture_object_missing")),
        );
        fixture.fetch_main(BASE);
        fixture.git(
            Some(fixture.canonical()),
            &["rev-parse", "--verify", &argument],
            None,
            Ok(verified.as_bytes().to_vec()),
        );
        let result = fixture.port.source_head("homelab");
        if verified == BASE {
            assert_eq!(result.unwrap(), BASE);
        } else {
            assert_eq!(
                result.unwrap_err().to_string(),
                "Configured source object identity changed"
            );
        }
        fixture.assert_finished();
    }
}

#[test]
fn source_head_rejects_a_noncommit_or_wrong_remote_ref_before_git() {
    for (reference, kind) in [("refs/heads/main", "tag"), ("refs/heads/side", "commit")] {
        let mut fixture = DeliveryFixture::new();
        fixture.api(
            "GET",
            "git/ref/heads/main",
            None,
            json!({"ref":reference, "object":{"type":kind,"sha":BASE}}),
        );
        assert_eq!(
            fixture.port.source_head("homelab").unwrap_err().to_string(),
            "Invalid source ref"
        );
        fixture.assert_finished();
    }
    let mut fixture = DeliveryFixture::new();
    assert_eq!(
        fixture.port.source_head("foreign").unwrap_err().to_string(),
        "Unconfigured source project"
    );
    fixture.assert_finished();
}
