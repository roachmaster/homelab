use super::*;

#[test]
fn preparation_rejects_author_tree_drift_and_unrelated_ancestry_before_writing_the_binding() {
    for drift_tree in [true, false] {
        let mut fixture = DeliveryFixture::new();
        let repo = fixture.preparation_fetch(BASE);
        let observed = if drift_tree { ADVANCED } else { TREE };
        fixture.git(
            Some(&repo),
            &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
            None,
            Ok(observed.as_bytes().to_vec()),
        );
        if !drift_tree {
            fixture.git(
                Some(&repo),
                &["merge-base", "--all", BASE, CANDIDATE],
                None,
                Ok(ADVANCED.as_bytes().to_vec()),
            );
        }
        let error = fixture
            .port
            .prepare_candidate(&preparation_request(), &lease_ok)
            .unwrap_err();
        let expected = if drift_tree {
            "Author candidate tree mismatch"
        } else {
            "Author candidate and trusted main must descend from the supplied base"
        };
        assert_eq!(error.to_string(), expected);
        assert!(!fixture.action_path("integration.json").exists());
        assert!(!fixture.action_path("candidate.bundle").exists());
        fixture.assert_finished();
    }
}

#[test]
fn preparation_distinguishes_a_merge_conflict_from_bad_or_unavailable_observation() {
    for (reply, expected_error) in [
        (Ok(format!("0\0{TREE}\0").into_bytes()), None),
        (
            Ok(b"partial".to_vec()),
            Some("Malformed trusted merge observation"),
        ),
        (
            Ok(format!("1\0{TREE}\0unresolved\0").into_bytes()),
            Some("Ambiguous trusted merge observation"),
        ),
        (
            Err(PublicationError::new("fixture_git_unavailable")),
            Some("fixture_git_unavailable"),
        ),
    ] {
        let mut fixture = DeliveryFixture::new();
        let repo = fixture.preparation_fetch(ADVANCED);
        fixture.preparation_ancestry(&repo, ADVANCED);
        fixture.git(
            Some(&repo),
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "merge-tree",
                "--write-tree",
                "--stdin",
                "--no-messages",
            ],
            Some(format!("{ADVANCED} {CANDIDATE}\n").as_bytes()),
            reply,
        );
        let result = fixture
            .port
            .prepare_candidate(&preparation_request(), &lease_ok);
        if let Some(expected) = expected_error {
            assert_eq!(result.unwrap_err().to_string(), expected);
        } else {
            let conflict = result.unwrap();
            assert_eq!(conflict["status"], "main_changed");
            assert_eq!(conflict["reason"], "source_conflict");
            assert_eq!(conflict["expected_main"], ADVANCED);
        }
        assert!(!fixture.action_path("integration.json").exists());
        assert!(!fixture.action_path("prepared.json").exists());
        fixture.assert_finished();
    }
}
