//! Candidate observations enter through the registered source observer and its scoped Git port.
use super::{valid_merge, DeliveryFixture, BASE, CANDIDATE, REMOTE, TREE};
use crate::boot::memory::FakeStore;
use crate::delivery_ops::create_source_observer;
use crate::publication_clients::PublicationError;
use serde_json::json;

#[test]
fn resumed_external_merge_cannot_write_against_the_original_base() {
    let mut f = DeliveryFixture::new();
    f.main(BASE);
    let mut request = valid_merge();
    request["observation_only"] = json!(true);
    request["observation_generation"] = json!(2);
    let result = f.port.merge(&request, &|| Ok(())).unwrap();
    assert_eq!(result["status"], "pending");
    assert_eq!(result["receipt"]["observed_unchanged_main"], BASE);
    assert_eq!(result["receipt"]["expected_main"], BASE);
    f.assert_finished();
}

#[test]
fn protected_observer_records_only_an_exact_reachable_release_or_confirmed_initial_absence() {
    for outcome in [
        "ancestor",
        "absent",
        "unrelated",
        "bad-ref",
        "transport",
        "pending",
    ] {
        let mut f = DeliveryFixture::new();
        let mut config = crate::publication::tests::config();
        config.source_observation_enabled = true;
        config.source_observation_interval_seconds = 60;
        let repo = f.port.config.projects["homelab"].repository.clone();
        config.repositories.insert("homelab".into(), repo.clone());
        let id = uuid::Uuid::new_v4();
        let store = FakeStore::new();
        store.seed_observed_head(
            "homelab",
            json!({"repository":repo,"commit_sha":CANDIDATE,"tree_sha":TREE,
            "verification_id":(outcome!="pending").then_some(id),"due":true}),
        );
        f.main(CANDIDATE);
        f.git(
            Some(f.canonical()),
            &["rev-parse", "--verify", &format!("{CANDIDATE}^{{tree}}")],
            None,
            Ok(TREE.as_bytes().to_vec()),
        );
        if outcome != "pending" {
            let remote = match outcome {
                "absent" => Ok(vec![]),
                "bad-ref" => Ok(format!("{BASE}\trefs/heads/release-other\n").into_bytes()),
                "transport" => Err(PublicationError::new("fixture_ref_unavailable").into()),
                _ => Ok(format!("{BASE}\trefs/heads/release\n").into_bytes()),
            };
            f.git(
                Some(f.canonical()),
                &[
                    "-c",
                    "credential.helper=!/usr/bin/gh auth git-credential",
                    "ls-remote",
                    "--refs",
                    "--",
                    REMOTE,
                    "refs/heads/release",
                ],
                None,
                remote,
            );
            if matches!(outcome, "ancestor" | "unrelated") {
                f.git(
                    Some(f.canonical()),
                    &[
                        "rev-list",
                        "--max-count=1",
                        "--count",
                        BASE,
                        "--not",
                        CANDIDATE,
                    ],
                    None,
                    Ok(if outcome == "ancestor" {
                        b"0\n"
                    } else {
                        b"1\n"
                    }
                    .to_vec()),
                );
            }
        }
        let replacement = super::port_with_head(BASE, Default::default());
        let port = std::mem::replace(&mut f.port, replacement);
        let mut observer = create_source_observer(&config, Box::new(store.clone()), port).unwrap();
        assert_eq!(
            observer.run_once().is_ok(),
            matches!(outcome, "ancestor" | "absent" | "pending"),
            "{outcome}"
        );
        let candidate = store.release_candidate(id);
        if matches!(outcome, "ancestor" | "absent") {
            assert_eq!(
                candidate,
                Some(
                    json!({"commit":CANDIDATE,"tree":TREE,"release":(outcome=="ancestor").then_some(BASE)})
                )
            );
        } else {
            assert_eq!(candidate, None, "{outcome}");
        }
        f.assert_finished();
    }
}
