use super::*;

fn observe_merge(fixture: &DeliveryFixture, repo: &Path, response: Vec<u8>) {
    fixture.git(
        Some(repo),
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "merge-tree",
            "--write-tree",
            "--stdin",
            "--no-messages",
        ],
        Some(format!("{ADVANCED} {CANDIDATE}\n").as_bytes()),
        Ok(response),
    );
}

#[test]
fn interrupted_inventory_reuses_its_frozen_main_when_the_same_preparation_retries() {
    let mut fixture = DeliveryFixture::new();
    let repo = fixture.preparation_fetch(ADVANCED);
    fixture.preparation_ancestry(&repo, ADVANCED);
    observe_merge(&fixture, &repo, format!("1\0{TREE}\0\0").into_bytes());
    fixture.git(
        Some(&repo),
        &["ls-tree", "-r", "-z", "--full-tree", TREE],
        None,
        Err(PublicationError::new("fixture_inventory_unavailable")),
    );
    let request = preparation_request();

    let error = fixture
        .port
        .prepare_candidate(&request, &lease_ok)
        .unwrap_err();
    assert_eq!(error.to_string(), "fixture_inventory_unavailable");
    let path = fixture.action_path("integration.json");
    let frozen_bytes = std::fs::read(&path).unwrap();
    let record: Value = serde_json::from_slice(&frozen_bytes).unwrap();
    assert_eq!(record["integration"]["integration_base"], ADVANCED);
    assert_eq!(record["integration"]["source_candidate_commit"], CANDIDATE);
    assert_eq!(record["integration"]["candidate_tree"], TREE);
    assert!(!fixture.action_path("prepared.json").exists());
    fixture.assert_finished();

    // The executor fixture models the bare repository produced by the first init.
    // There is deliberately no scripted GitHub main lookup for the retry.
    std::fs::create_dir(&repo).unwrap();
    fixture.git(
        Some(&repo),
        &[
            "-c",
            "credential.helper=!/usr/bin/gh auth git-credential",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--",
            REMOTE,
            ADVANCED,
            CANDIDATE,
            BASE,
        ],
        None,
        Ok(vec![]),
    );
    fixture.preparation_ancestry(&repo, ADVANCED);
    observe_merge(&fixture, &repo, format!("0\0{TREE}\0").into_bytes());
    let error = fixture
        .port
        .prepare_candidate(&request, &lease_ok)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Frozen clean integration can no longer be reproduced"
    );
    assert_eq!(std::fs::read(&path).unwrap(), frozen_bytes);
    assert!(!fixture.action_path("candidate.bundle").exists());
    fixture.assert_finished();

    let mut retargeted = request;
    retargeted["source_branch"] = json!("feature/other");
    let error = fixture
        .port
        .prepare_candidate(&retargeted, &lease_ok)
        .unwrap_err();
    assert_eq!(error.to_string(), "Prepared integration replay conflict");
    assert_eq!(std::fs::read(&path).unwrap(), frozen_bytes);
    fixture.assert_finished();
}

#[test]
fn candidate_inventory_rejects_link_modes_and_unconfined_paths_before_reading_blobs() {
    for record in [
        format!("120000 blob {CANDIDATE}\tignored-link\0"),
        format!("160000 commit {CANDIDATE}\tvendor/project\0"),
        format!("100644 blob {CANDIDATE}\t../not-confined.txt\0"),
    ] {
        let mut fixture = DeliveryFixture::new();
        let repo = fixture.preparation_fetch(BASE);
        fixture.preparation_ancestry(&repo, BASE);
        fixture.git(
            Some(&repo),
            &["ls-tree", "-r", "-z", "--full-tree", TREE],
            None,
            Ok(record.into_bytes()),
        );
        let error = fixture
            .port
            .prepare_candidate(&preparation_request(), &lease_ok)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Links and submodules are outside external delivery scope"
        );
        assert!(!fixture.action_path("candidate.bundle").exists());
        assert!(!fixture.action_path("prepared.json").exists());
        fixture.assert_finished();
    }
}

#[test]
fn candidate_inventory_preserves_typed_artifact_rejections_without_exporting_bytes() {
    let mut fixture = DeliveryFixture::new();
    let repo = fixture.preparation_fetch(BASE);
    fixture.preparation_ancestry(&repo, BASE);
    fixture.git(
        Some(&repo),
        &["ls-tree", "-r", "-z", "--full-tree", TREE],
        None,
        Ok(format!(
            "100644 blob {BASE}\tsettings/.env\0\
            100644 blob {ADVANCED}\tsrc/main.rs\0\
            100644 blob {CANDIDATE}\ttarget/generated.txt\0"
        )
        .into_bytes()),
    );
    for (blob, bytes) in [
        (BASE, b"fixture env contents".as_slice()),
        (ADVANCED, b"fn main() {}".as_slice()),
        (CANDIDATE, b"synthetic generated output".as_slice()),
    ] {
        fixture.git(
            Some(&repo),
            &["cat-file", "blob", blob],
            None,
            Ok(bytes.to_vec()),
        );
    }

    let error = fixture
        .port
        .prepare_candidate(&preparation_request(), &lease_ok)
        .unwrap_err();
    let DeliveryError::Artifacts(rejection) = error else {
        panic!("expected a typed rejection, got {error:?}");
    };
    assert_eq!(rejection.rejected_count, 2);
    assert_eq!(rejection.candidate_commit, CANDIDATE);
    assert_eq!(rejection.candidate_tree, TREE);
    assert_eq!(rejection.prepared_tree, TREE);
    assert_eq!(
        rejection.rejections,
        [
            (
                "settings/.env".into(),
                "private_or_generated_artifact".into()
            ),
            (
                "target/generated.txt".into(),
                "private_or_generated_artifact".into()
            ),
        ]
    );
    assert!(!fixture.action_path("prepared.json").exists());
    assert!(!fixture.action_path("candidate.bundle").exists());
    fixture.assert_finished();
}
