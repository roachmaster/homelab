use super::*;

fn human_edit(author: &str, subject: &str) -> HumanEditEvidence {
    HumanEditEvidence {
        commit: "b".repeat(40),
        author: author.to_string(),
        email: format!(
            "{}@example.com",
            author.to_ascii_lowercase().replace(' ', ".")
        ),
        subject: subject.to_string(),
    }
}

#[test]
fn clean_scan_returns_clean_verdict() {
    let input = ConflictScanInput::new("main", "feature/task-1").unwrap();
    let facts = ConflictFacts {
        merge_base: "a".repeat(40),
        conflicted_paths: Vec::new(),
        base_side_edits: BTreeMap::new(),
        semantic_collisions: BTreeSet::new(),
    };
    let ctx = classify_conflicts(&input, &facts).unwrap();
    assert_eq!(ctx.verdict, ScanVerdict::Clean);
    assert!(ctx.conflicts.is_empty());
}

#[test]
fn classifies_generated_as_regenerate_never_hand_merge() {
    let input = ConflictScanInput::new("main", "feature/ui").unwrap();
    let facts = ConflictFacts {
        merge_base: "a".repeat(40),
        conflicted_paths: vec![
            "src/rust/forge-ide-web/assets/app.js".into(),
            "docs/ast-graph.yaml".into(),
            "src/rust/authoring/forge-scene/out.generated.rs".into(),
        ],
        base_side_edits: BTreeMap::new(),
        semantic_collisions: BTreeSet::new(),
    };
    let ctx = classify_conflicts(&input, &facts).unwrap();
    assert_eq!(ctx.verdict, ScanVerdict::MechanicallyResolvable);
    assert_eq!(ctx.conflicts.len(), 3);
    for c in &ctx.conflicts {
        assert_eq!(c.class, ConflictClass::Generated);
        assert_eq!(c.action, ConflictAction::RegenerateNeverHandMerge);
        assert_eq!(c.action.as_str(), "regenerate-never-hand-merge");
        assert!(c.evidence.generator.is_some());
    }
}

#[test]
fn classifies_manual_human_edit_as_preserve() {
    let input = ConflictScanInput::new("main", "feature/agy").unwrap();
    let mut edits = BTreeMap::new();
    edits.insert(
        "src/rust/runtime/forge-work/src/policy.rs".into(),
        human_edit("Leonardo Rocha", "Tune live timeout threshold"),
    );
    let facts = ConflictFacts {
        merge_base: "a".repeat(40),
        conflicted_paths: vec!["src/rust/runtime/forge-work/src/policy.rs".into()],
        base_side_edits: edits,
        semantic_collisions: BTreeSet::new(),
    };
    let ctx = classify_conflicts(&input, &facts).unwrap();
    assert_eq!(ctx.verdict, ScanVerdict::MechanicallyResolvable);
    assert_eq!(ctx.conflicts.len(), 1);
    let c = &ctx.conflicts[0];
    assert_eq!(c.class, ConflictClass::ManualChange);
    assert_eq!(c.class.as_str(), "manual-change");
    assert_eq!(c.action, ConflictAction::Preserve);
    assert_eq!(c.action.as_str(), "preserve");
    assert_eq!(
        c.evidence
            .last_human_edit
            .as_ref()
            .map(|e| e.author.as_str()),
        Some("Leonardo Rocha")
    );
}

#[test]
fn classifies_task_owned_without_human_edit_as_replay_task() {
    let mut input = ConflictScanInput::new("main", "feature/agy").unwrap();
    input.task_id = Some("task-42".into());
    input.task_owned_paths = vec!["src/rust/runtime/forge-work/src/new_feature.rs".into()];
    let mut edits = BTreeMap::new();
    edits.insert(
        "src/rust/runtime/forge-work/src/new_feature.rs".into(),
        HumanEditEvidence {
            commit: "c".repeat(40),
            author: "codex-worker".into(),
            email: "codex@forge.local".into(),
            subject: "Automated formatting pass".into(),
        },
    );
    let facts = ConflictFacts {
        merge_base: "a".repeat(40),
        conflicted_paths: vec!["src/rust/runtime/forge-work/src/new_feature.rs".into()],
        base_side_edits: edits,
        semantic_collisions: BTreeSet::new(),
    };
    let ctx = classify_conflicts(&input, &facts).unwrap();
    assert_eq!(ctx.verdict, ScanVerdict::MechanicallyResolvable);
    let c = &ctx.conflicts[0];
    assert_eq!(c.class, ConflictClass::TaskOwned);
    assert_eq!(c.class.as_str(), "task-owned");
    assert_eq!(c.action, ConflictAction::ReplayTask);
    assert_eq!(c.evidence.owning_task.as_deref(), Some("task-42"));
}

#[test]
fn classifies_shared_semantic_and_marks_needs_judgment() {
    let mut input = ConflictScanInput::new("main", "feature/agy").unwrap();
    input.task_id = Some("task-99".into());
    input.task_owned_paths = vec!["src/rust/runtime/forge-work/src/router.rs".into()];
    let mut edits = BTreeMap::new();
    edits.insert(
        "src/rust/runtime/forge-work/src/router.rs".into(),
        human_edit("Leonardo Rocha", "Refactor dispatch priority"),
    );
    edits.insert(
        "src/rust/runtime/forge-work/src/shared.rs".into(),
        HumanEditEvidence {
            commit: "d".repeat(40),
            author: "forge-bot".into(),
            email: "bot@forge.local".into(),
            subject: "Reconcile shared state".into(),
        },
    );
    let mut collisions = BTreeSet::new();
    collisions.insert("src/rust/runtime/forge-work/src/router.rs".into());
    let facts = ConflictFacts {
        merge_base: "a".repeat(40),
        conflicted_paths: vec![
            "src/rust/runtime/forge-work/src/router.rs".into(),
            "src/rust/runtime/forge-work/src/shared.rs".into(),
        ],
        base_side_edits: edits,
        semantic_collisions: collisions,
    };
    let ctx = classify_conflicts(&input, &facts).unwrap();
    assert_eq!(ctx.verdict, ScanVerdict::NeedsJudgment);
    assert_eq!(ctx.conflicts.len(), 2);
    for c in &ctx.conflicts {
        assert_eq!(c.class, ConflictClass::SharedSemantic);
        assert_eq!(c.class.as_str(), "shared-semantic");
        assert_eq!(c.action, ConflictAction::EscalateAsDecision);
    }
}

#[test]
fn rejects_invalid_conflict_scan_input_purely() {
    assert!(matches!(
        ConflictScanInput::new("", "HEAD"),
        Err(RepoToolError::Config(_))
    ));
    assert!(matches!(
        ConflictScanInput::new("main", "--exec=evil"),
        Err(RepoToolError::Config(_))
    ));
    let mut bad_path = ConflictScanInput::new("main", "feature/x").unwrap();
    bad_path.task_owned_paths = vec!["../outside".into()];
    assert!(matches!(bad_path.validate(), Err(RepoToolError::Config(_))));

    let mut bad_rule = ConflictScanInput::new("main", "feature/x").unwrap();
    bad_rule.generated_rules = vec![GeneratorRule::new("", "forge-repo ui build")];
    assert!(matches!(bad_rule.validate(), Err(RepoToolError::Config(_))));
}

#[test]
fn parses_merge_tree_and_git_log_records() {
    assert_eq!(
        parse_merge_tree_conflicts(0, "deadbeef\n", "").unwrap(),
        Vec::<String>::new()
    );
    let out = "deadbeef\nsrc/b.rs\nsrc/a.rs\n\nAuto-merging src/a.rs\n";
    assert_eq!(
        parse_merge_tree_conflicts(1, out, "").unwrap(),
        vec!["src/a.rs".to_string(), "src/b.rs".to_string()]
    );
    assert!(matches!(
        parse_merge_tree_conflicts(128, "", "fatal: not a valid object name"),
        Err(RepoToolError::Process(_))
    ));
    let rec = parse_git_log_record("0123456789abcdef0123456789abcdef01234567\x1fLeonardo Rocha\x1fleo@homelab\x1fFix pin check\n").unwrap();
    assert_eq!(rec.author, "Leonardo Rocha");
    assert_eq!(rec.subject, "Fix pin check");
}
