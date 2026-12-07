//! Candidate observations enter through the registered source observer and its scoped Git port.
use super::{valid_merge, DeliveryFixture, BASE, CANDIDATE, TREE};
use crate::publication::boot::memory::FakeStore;
use crate::publication::delivery_ops::create_source_observer;
use crate::publication::trusted_delivery_provider::release_ref::RELEASE_TIP;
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
fn protected_observer_records_exact_source_before_the_independent_release_lane() {
    for outcome in [
        "ancestor",
        "promoted",
        "absent",
        "unrelated",
        "bad-ref",
        "transport",
        "pending",
    ] {
        let mut f = DeliveryFixture::new();
        let mut config = crate::publication::publication::tests::config();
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
            let oid = if outcome == "promoted" {
                CANDIDATE
            } else {
                BASE
            };
            let name = if outcome == "bad-ref" {
                "release-other"
            } else {
                "release"
            };
            let reference=(outcome!="absent").then(||json!({"name":name,"prefix":"refs/heads/","target":{"__typename":"Commit","oid":oid}}));
            let result = if outcome == "transport" {
                json!({"errors":[{"message":"unavailable"}]})
            } else {
                json!({"data":{"repository":{"nameWithOwner":repo,"ref":reference}}})
            };
            f.api(
                "POST",
                "graphql",
                Some(json!({"query":RELEASE_TIP,"variables":{"owner":"lrocha","repo":"homelab"}})),
                result,
            );
        }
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
        let replacement = super::port_with_head(BASE, Default::default());
        let port = std::mem::replace(&mut f.port, replacement);
        let mut observer = create_source_observer(&config, Box::new(store.clone()), port).unwrap();
        assert_eq!(
            observer.run_once().is_ok(),
            matches!(
                outcome,
                "ancestor" | "promoted" | "absent" | "unrelated" | "pending"
            ),
            "{outcome}"
        );
        let candidate = store.release_candidate(id);
        if matches!(outcome, "ancestor" | "promoted" | "absent" | "unrelated") {
            assert_eq!(
                candidate,
                Some(
                    json!({"project":"homelab","repository":repo,"commit":CANDIDATE,"tree":TREE,"release":match outcome {"promoted"=>Some(CANDIDATE),"ancestor"|"unrelated"=>Some(BASE),_=>None}})
                )
            );
        } else {
            assert_eq!(candidate, None, "{outcome}");
        }
        assert_eq!(
            store.promoted_builds(),
            if outcome == "promoted" {
                vec![CANDIDATE]
            } else {
                vec![]
            },
            "{outcome}"
        );
        f.assert_finished();
    }
}
