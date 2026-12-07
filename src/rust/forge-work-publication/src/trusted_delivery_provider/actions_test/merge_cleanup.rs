use super::*;

#[test]
fn merge_rejects_unconfirmed_cleanup_with_zero_pushes() {
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let gate = "e".repeat(64);
    for cleanup in [None, Some(false)] {
        let commands = Arc::new(Mutex::new(Vec::new()));
        let mut port = port_with_head(&commit, Arc::clone(&commands));
        let mut verification = json!({
            "result": "SUCCESS",
            "candidate_commit": commit,
            "candidate_tree": tree,
            "gate_manifest_sha256": gate,
        });
        if let Some(flag) = cleanup {
            verification["cleanup_confirmed"] = json!(flag);
        }
        let err = port
            .merge(&merge_request(&commit, &tree, verification), &lease_ok)
            .expect_err("merge must reject verification lacking cleanup_confirmed: true");
        assert!(
            err.to_string()
                .contains("Merge lacks an exact-source successful verification"),
            "unexpected error: {err}"
        );
        assert!(
            commands
                .lock()
                .unwrap()
                .iter()
                .all(|argv| !argv.iter().any(|arg| arg == "push")),
            "no git push may run when cleanup_confirmed != true"
        );
    }
}

#[test]
fn merge_accepts_confirmed_cleanup() {
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let gate = "e".repeat(64);
    let commands = Arc::new(Mutex::new(Vec::new()));
    let mut port = port_with_head(&commit, Arc::clone(&commands));
    let verification = json!({
        "result": "SUCCESS",
        "candidate_commit": commit,
        "candidate_tree": tree,
        "gate_manifest_sha256": gate,
        "cleanup_confirmed": true,
    });
    let outcome = port
        .merge(&merge_request(&commit, &tree, verification), &lease_ok)
        .expect("merge accepts verified cleanup_confirmed: true");
    assert_eq!(outcome["status"], json!("merged"));
}
