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

#[test]
fn prepare_candidate_covers_replay_errors_validation_and_clean_bundle_export() {
    // 1. Unknown identity protocol & missing content identity provider & symlink quarantine.
    let mut fixture = DeliveryFixture::new();
    let mut bad_proto = preparation_request();
    bad_proto["identity_protocol"] = json!("weird-v9");
    assert!(fixture
        .port
        .prepare_candidate(&bad_proto, &lease_ok)
        .is_err());

    let mut no_identities = preparation_request();
    no_identities["identity_protocol"] = json!("content-v2");
    assert!(fixture
        .port
        .prepare_candidate(&no_identities, &lease_ok)
        .is_err());

    let quarantine = fixture.action_path("quarantine");
    std::fs::create_dir_all(quarantine.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(quarantine.parent().unwrap(), &quarantine).unwrap();
    assert!(fixture
        .port
        .prepare_candidate(&preparation_request(), &lease_ok)
        .is_err());

    // 2. Existing prepared.json replay hit and replay conflict.
    let mut fixture2 = DeliveryFixture::new();
    let mut same_req = preparation_request();
    same_req["source_branch"] = Value::Null;
    let intended = json!({
        "workflow_id": same_req["workflow_id"],
        "project_alias": same_req["project_alias"],
        "source_task_id": same_req["source_task_id"],
        "source_assignment_id": same_req["source_assignment_id"],
        "source_sha256": same_req["source_sha256"],
        "base_revision": same_req["base_revision"],
        "candidate_commit": same_req["candidate_commit"],
        "candidate_tree": same_req["candidate_tree"],
        "source_branch": Value::Null,
    });
    let intent_sha = sha256_hex(&canonical_bytes(&intended));
    durable_json(
        &fixture2.action_path("prepared.json"),
        &json!({
            "intent_sha256": intent_sha,
            "candidate": {"prepared_tree": TREE, "ok": true}
        }),
        0o600,
    )
    .unwrap();
    let replayed = fixture2
        .port
        .prepare_candidate(&same_req, &lease_ok)
        .unwrap();
    assert_eq!(replayed["ok"], true);
    let mut conflict_req = same_req.clone();
    conflict_req["source_branch"] = json!("feature/other");
    assert!(fixture2
        .port
        .prepare_candidate(&conflict_req, &lease_ok)
        .is_err());

    // 3. Tree mismatch and non-ancestor failure.
    let mut fixture3 = DeliveryFixture::new();
    let repo3 = fixture3.preparation_fetch(BASE);
    let tree_arg = format!("{CANDIDATE}^{{tree}}");
    fixture3.git(
        Some(&repo3),
        &["rev-parse", &tree_arg],
        None,
        Ok(format!("{ADVANCED}\n").into_bytes()),
    );
    assert!(fixture3
        .port
        .prepare_candidate(&preparation_request(), &lease_ok)
        .is_err());

    let mut fixture4 = DeliveryFixture::new();
    let repo4 = fixture4.preparation_fetch(BASE);
    let tree_arg4 = format!("{CANDIDATE}^{{tree}}");
    fixture4.git(
        Some(&repo4),
        &["rev-parse", &tree_arg4],
        None,
        Ok(format!("{TREE}\n").into_bytes()),
    );
    fixture4.git(
        Some(&repo4),
        &["merge-base", "--all", BASE, CANDIDATE],
        None,
        Ok(format!("{ADVANCED}\n").into_bytes()),
    );
    assert!(fixture4
        .port
        .prepare_candidate(&preparation_request(), &lease_ok)
        .is_err());

    // 4. Clean preparation scripts full bundle export and prepared.json persistence.
    let mut fixture5 = DeliveryFixture::new();
    fixture5.port.config.verifier = PathBuf::from("/etc/hosts");
    let repo5 = fixture5.preparation_fetch(BASE);
    fixture5.preparation_ancestry(&repo5, BASE);
    fixture5.git(
        Some(&repo5),
        &["ls-tree", "-r", "-z", "--full-tree", TREE],
        None,
        Ok(format!("100644 blob {ADVANCED}\tsrc/lib.rs\0").into_bytes()),
    );
    fixture5.git(
        Some(&repo5),
        &["cat-file", "blob", ADVANCED],
        None,
        Ok(b"pub fn clean() {}\n".to_vec()),
    );
    fixture5.git(
        Some(&repo5),
        &["rev-parse", &format!("{BASE}^{{tree}}")],
        None,
        Ok(format!("{ADVANCED}\n").into_bytes()),
    );
    fixture5.git(
        Some(&repo5),
        &["show", "-s", "--format=%ct", BASE],
        None,
        Ok(b"1700000000\n".to_vec()),
    );
    fixture5.git(
        Some(&repo5),
        &["commit-tree", TREE, "-p", BASE],
        Some(format!("Verified Forge workflow {PREPARE}\n").as_bytes()),
        Ok(format!("{CANDIDATE}\n").into_bytes()),
    );
    fixture5.branch_heads(&repo5, &format!("{CANDIDATE}\trefs/heads/feature/fix\n"));
    let ref_name = format!("refs/forge/external-candidates/{ACTION}");
    fixture5.git(
        Some(&repo5),
        &["update-ref", &ref_name, CANDIDATE],
        None,
        Ok(vec![]),
    );
    let bundle_path = fixture5.action_path("candidate.bundle");
    std::fs::create_dir_all(bundle_path.parent().unwrap()).unwrap();
    std::fs::write(&bundle_path, b"synthetic-bundle-bytes").unwrap();
    fixture5.git(
        Some(&repo5),
        &[
            "bundle",
            "create",
            &bundle_path.to_string_lossy(),
            &ref_name,
        ],
        None,
        Ok(vec![]),
    );
    let canon_repo5 = fixture5.canonical().to_path_buf();
    let fetch_spec = format!("{ref_name}:{ref_name}");
    fixture5.git(
        Some(&canon_repo5),
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--",
            &bundle_path.to_string_lossy(),
            &fetch_spec,
        ],
        None,
        Ok(vec![]),
    );
    let mut diff_args: Vec<&str> = vec!["diff"];
    diff_args.extend(
        forge_work::external_review::EXTERNAL_DIFF_FLAGS
            .iter()
            .copied(),
    );
    diff_args.push(BASE);
    diff_args.push(CANDIDATE);
    fixture5.git(
        Some(&repo5),
        &diff_args,
        None,
        Ok(b"diff --git a/src/lib.rs b/src/lib.rs\n".to_vec()),
    );
    fixture5.git(
        Some(&repo5),
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            BASE,
            CANDIDATE,
        ],
        None,
        Ok(b"src/lib.rs\0Makefile\0".to_vec()),
    );
    let prepared = fixture5
        .port
        .prepare_candidate(&preparation_request(), &lease_ok)
        .unwrap();
    assert_eq!(prepared["candidate_commit"], CANDIDATE);
    assert!(fixture5.action_path("prepared.json").exists());
    fixture5.assert_finished();
}
