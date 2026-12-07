use super::*;

#[test]
fn merge_rejects_gate_identity_mismatches_before_any_publication_command() {
    for field in [
        "candidate_commit",
        "candidate_tree",
        "gate_manifest_sha256",
        "result",
    ] {
        let mut fixture = DeliveryFixture::new();
        fixture.main(BASE);
        let mut request = valid_merge();
        request["verification"][field] = json!("mismatch");
        let error = fixture.port.merge(&request, &lease_ok).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Merge lacks an exact-source successful verification"
        );
        fixture.assert_finished();
    }
}

#[test]
fn merge_reobserves_advanced_main_before_deciding_replay_or_new_review() {
    for already_merged in [false, true] {
        let mut fixture = DeliveryFixture::new();
        fixture.main(ADVANCED);
        fixture.fetch_main(ADVANCED);
        fixture.git(
            Some(fixture.canonical()),
            &[
                "rev-list",
                "--max-count=1",
                "--count",
                CANDIDATE,
                "--not",
                ADVANCED,
            ],
            None,
            Ok(if already_merged {
                b"0\n".to_vec()
            } else {
                b"1\n".to_vec()
            }),
        );
        let outcome = fixture.port.merge(&valid_merge(), &lease_ok).unwrap();
        assert_eq!(
            outcome["status"],
            if already_merged {
                "merged"
            } else {
                "main_changed"
            }
        );
        assert_eq!(outcome["receipt"]["observed_main"], ADVANCED);
        assert_eq!(outcome["receipt"]["candidate_commit"], CANDIDATE);
        fixture.assert_finished();
    }
}

#[test]
fn merge_checks_remote_candidate_and_reobserves_main_after_publishing_the_reviewed_ref() {
    for outcome in [
        "remote_changed",
        "main_changed",
        "pending",
        "merged",
        "invalid_readback",
    ] {
        let mut fixture = DeliveryFixture::new();
        fixture.main(BASE);
        fixture.git(
            Some(fixture.canonical()),
            &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
            None,
            Ok(TREE.as_bytes().to_vec()),
        );
        fixture.git(
            Some(fixture.canonical()),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "push",
                "--porcelain",
                "--no-verify",
                "--",
                REMOTE,
                &format!("{CANDIDATE}:refs/heads/forge/external-candidate-{PREPARE}"),
            ],
            None,
            Ok(vec![]),
        );
        let remote_tree = if outcome == "remote_changed" {
            ADVANCED
        } else {
            TREE
        };
        fixture.api(
            "GET",
            &format!("git/commits/{CANDIDATE}"),
            None,
            json!({"sha": CANDIDATE, "tree":{"sha":remote_tree}}),
        );
        if outcome != "remote_changed" {
            fixture.main(if outcome == "main_changed" {
                ADVANCED
            } else {
                BASE
            });
        }
        if matches!(outcome, "pending" | "merged" | "invalid_readback") {
            fixture.update_main();
            if outcome == "invalid_readback" {
                fixture.api("GET", "git/ref/heads/main", None, json!({"ref":"wrong"}));
            } else {
                fixture.main(if outcome == "merged" { CANDIDATE } else { BASE });
            }
        }
        let result = fixture.port.merge(&valid_merge(), &lease_ok);
        if outcome == "remote_changed" {
            assert_eq!(
                result.unwrap_err().to_string(),
                "Remote candidate identity changed"
            );
        } else {
            assert_eq!(
                result.unwrap()["status"],
                if outcome == "invalid_readback" {
                    "pending"
                } else {
                    outcome
                }
            );
        }
        fixture.assert_finished();
    }
}
