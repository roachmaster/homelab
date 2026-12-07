use super::*;

#[test]
fn branch_resolution_checks_remote_ancestry_and_leaves_ambiguous_candidates_detached() {
    let mut fixture = DeliveryFixture::new();
    let repo = fixture.root.join("quarantine");
    let heads = format!("{CANDIDATE}\trefs/heads/feature/codex\n{CANDIDATE}\trefs/heads/forge/external-candidate-ephemeral\n");
    fixture.branch_heads(&repo, &heads);
    let scoped = fixture
        .port
        .resolve_branch_scope(&repo, REMOTE, BASE, CANDIDATE, CANDIDATE, None, &lease_ok)
        .unwrap();
    assert_eq!(
        scoped,
        (
            Some("feature/codex".into()),
            format!("branch/{}", canonical_branch_slug("feature/codex").unwrap()),
        )
    );
    fixture.branch_heads(
        &repo,
        &format!("{heads}{CANDIDATE}\trefs/heads/feature/agy\n"),
    );
    assert_eq!(
        fixture
            .port
            .resolve_branch_scope(&repo, REMOTE, BASE, CANDIDATE, CANDIDATE, None, &lease_ok)
            .unwrap(),
        (None, "detached".into())
    );
    fixture.branch_heads(&repo, &format!("{ADVANCED}\trefs/heads/feature/codex\n"));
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
        ],
        None,
        Ok(vec![]),
    );
    fixture.git(
        Some(&repo),
        &["merge-base", "--is-ancestor", CANDIDATE, ADVANCED],
        None,
        Err(PublicationError::new("fixture_no_ancestry")),
    );
    let error = fixture
        .port
        .resolve_branch_scope(
            &repo,
            REMOTE,
            BASE,
            CANDIDATE,
            CANDIDATE,
            Some("feature/codex"),
            &lease_ok,
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Candidate commit is not on requested source branch"
    );
    fixture.assert_finished();
}
