//! Pure conflict-set classification and read-only merge conflict scanner
//! (`forge-repo conflict-scan`).
//!
//! Expresses `ConflictScanInput` and `ConflictContext` as validated data values
//! before any runtime Git or filesystem port is touched. Uses read-only Git
//! inspection (`git merge-base`, `git merge-tree --write-tree --name-only`,
//! `git log`) so the working tree, refs, and index are never mutated.

use crate::error::RepoToolError;
use crate::pin_check::validate_git_ref;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Classification of one conflicting file path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictClass {
    TaskOwned,
    Generated,
    ManualChange,
    SharedSemantic,
}

impl ConflictClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TaskOwned => "task-owned",
            Self::Generated => "generated",
            Self::ManualChange => "manual-change",
            Self::SharedSemantic => "shared-semantic",
        }
    }
}

/// Prescribed action paired with each conflict class.
/// Generated files are marked `regenerate-never-hand-merge`; manual changes are
/// marked `preserve`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictAction {
    ReplayTask,
    RegenerateNeverHandMerge,
    Preserve,
    EscalateAsDecision,
}

impl ConflictAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReplayTask => "replay-task",
            Self::RegenerateNeverHandMerge => "regenerate-never-hand-merge",
            Self::Preserve => "preserve",
            Self::EscalateAsDecision => "escalate-as-decision",
        }
    }
}

/// High-level scan outcome for the conflict set as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScanVerdict {
    Clean,
    MechanicallyResolvable,
    NeedsJudgment,
}

/// Rule identifying a generated file path and the generator command that owns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratorRule {
    /// Path prefix (e.g. `src/rust/forge-ide-web/assets/`), exact path, or
    /// suffix glob (`*.generated.rs`, `*.generated.json`).
    pub pattern: String,
    /// Authoritative command that regenerates matching files.
    pub command: String,
}

impl GeneratorRule {
    pub fn new(pattern: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            command: command.into(),
        }
    }

    pub fn validate(&self) -> Result<(), RepoToolError> {
        if self.pattern.trim().is_empty() || self.command.trim().is_empty() {
            return Err(RepoToolError::Config(
                "generator rule pattern and command must be non-empty".into(),
            ));
        }
        Ok(())
    }

    pub fn matches(&self, path: &str) -> bool {
        let pat = self.pattern.trim();
        if let Some(suffix) = pat.strip_prefix('*') {
            path.ends_with(suffix)
        } else if pat.ends_with('/') {
            path.starts_with(pat)
        } else {
            path == pat || path.starts_with(&format!("{pat}/"))
        }
    }
}

/// Built-in Forge generated-asset rules matching the repository's generators.
pub fn default_generated_rules() -> Vec<GeneratorRule> {
    vec![
        GeneratorRule::new("src/rust/forge-ide-web/assets/", "forge-repo ui build"),
        GeneratorRule::new("docs/ast-graph.yaml", "forge-repo ast-yaml"),
        GeneratorRule::new("*.generated.rs", "forge-scene"),
        GeneratorRule::new("*.generated.js", "forge-repo ui build"),
        GeneratorRule::new("*.generated.css", "forge-repo ui build"),
        GeneratorRule::new("*.generated.html", "forge-repo ui build"),
        GeneratorRule::new("*.generated.json", "forge-scene"),
    ]
}

/// Known automated/agent author identifiers (case-insensitive substring match on
/// author name or email). Any author outside this set is treated as a human edit
/// so preservation is the safe default branch.
const AUTOMATED_AUTHOR_TOKENS: [&str; 9] = [
    "forge-bot",
    "forge-worker",
    "codex",
    "antigravity",
    "agy",
    "muse",
    "grok",
    "jenkins",
    "dependabot",
];

/// Evidence of a base-side human edit on a conflicting file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditEvidence {
    pub commit: String,
    pub author: String,
    pub email: String,
    pub subject: String,
}

/// Classification evidence attached to one `ClassifiedConflict`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owning_task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_human_edit: Option<HumanEditEvidence>,
    pub reason: String,
}

/// One classified conflict entry in `ConflictContext`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifiedConflict {
    pub path: String,
    pub class: ConflictClass,
    pub action: ConflictAction,
    pub evidence: ConflictEvidence,
}

/// Expressed, validated input context for `forge-repo conflict-scan`.
/// Validated purely BEFORE any git or filesystem port call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictScanInput {
    pub base: String,
    pub candidate: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_owned_paths: Vec<String>,
    #[serde(default)]
    pub generated_rules: Vec<GeneratorRule>,
    #[serde(default)]
    pub human_authors: Vec<String>,
}

impl ConflictScanInput {
    pub fn new(
        base: impl Into<String>,
        candidate: impl Into<String>,
    ) -> Result<Self, RepoToolError> {
        let input = Self {
            base: base.into(),
            candidate: candidate.into(),
            task_id: None,
            task_owned_paths: Vec::new(),
            generated_rules: Vec::new(),
            human_authors: Vec::new(),
        };
        input.validate()?;
        Ok(input)
    }

    pub fn validate(&self) -> Result<(), RepoToolError> {
        validate_git_ref("base", &self.base)?;
        validate_git_ref("candidate", &self.candidate)?;
        if let Some(task) = &self.task_id {
            if task.trim().is_empty() {
                return Err(RepoToolError::Config(
                    "task_id must be non-empty when provided".into(),
                ));
            }
        }
        for path in &self.task_owned_paths {
            validate_repo_relative_path("task_owned_paths", path)?;
        }
        for rule in &self.generated_rules {
            rule.validate()?;
        }
        for author in &self.human_authors {
            if author.trim().is_empty() {
                return Err(RepoToolError::Config(
                    "human_authors entries must be non-empty".into(),
                ));
            }
        }
        Ok(())
    }

    fn effective_generated_rules(&self) -> Vec<GeneratorRule> {
        let mut rules = self.generated_rules.clone();
        rules.extend(default_generated_rules());
        rules
    }
}

fn validate_repo_relative_path(field: &str, path: &str) -> Result<(), RepoToolError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\0')
        || path.split('/').any(|seg| seg == "..")
    {
        return Err(RepoToolError::Config(format!(
            "{field} entry must be a safe repo-relative path, got {path:?}"
        )));
    }
    Ok(())
}

/// Raw read-only facts gathered from Git for pure classification.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConflictFacts {
    pub merge_base: String,
    pub conflicted_paths: Vec<String>,
    pub base_side_edits: BTreeMap<String, HumanEditEvidence>,
    pub semantic_collisions: BTreeSet<String>,
}

/// Expressed, validated conflict set emitted as JSON by `forge-repo conflict-scan`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictContext {
    pub base: String,
    pub candidate: String,
    pub merge_base: String,
    pub verdict: ScanVerdict,
    pub conflicts: Vec<ClassifiedConflict>,
}

impl ConflictContext {
    /// Enforce structural invariants on the emitted `ConflictContext`.
    pub fn validate(&self) -> Result<(), RepoToolError> {
        validate_git_ref("base", &self.base)?;
        validate_git_ref("candidate", &self.candidate)?;
        validate_git_ref("merge_base", &self.merge_base)?;
        for entry in &self.conflicts {
            validate_repo_relative_path("conflict.path", &entry.path)?;
            match entry.class {
                ConflictClass::Generated => {
                    if entry.action != ConflictAction::RegenerateNeverHandMerge
                        || entry.evidence.generator.is_none()
                    {
                        return Err(RepoToolError::Violation(format!(
                            "generated conflict `{}` must carry regenerate-never-hand-merge and generator evidence",
                            entry.path
                        )));
                    }
                }
                ConflictClass::ManualChange => {
                    if entry.action != ConflictAction::Preserve
                        || entry.evidence.last_human_edit.is_none()
                    {
                        return Err(RepoToolError::Violation(format!(
                            "manual-change conflict `{}` must carry preserve and last_human_edit evidence",
                            entry.path
                        )));
                    }
                }
                ConflictClass::TaskOwned => {
                    if entry.action != ConflictAction::ReplayTask {
                        return Err(RepoToolError::Violation(format!(
                            "task-owned conflict `{}` must carry replay-task action",
                            entry.path
                        )));
                    }
                }
                ConflictClass::SharedSemantic => {
                    if entry.action != ConflictAction::EscalateAsDecision {
                        return Err(RepoToolError::Violation(format!(
                            "shared-semantic conflict `{}` must carry escalate-as-decision action",
                            entry.path
                        )));
                    }
                }
            }
        }
        let expected_verdict = derive_verdict(&self.conflicts);
        if self.verdict != expected_verdict {
            return Err(RepoToolError::Violation(format!(
                "verdict {:?} disagrees with classified conflicts (expected {:?})",
                self.verdict, expected_verdict
            )));
        }
        Ok(())
    }
}

fn derive_verdict(conflicts: &[ClassifiedConflict]) -> ScanVerdict {
    if conflicts.is_empty() {
        ScanVerdict::Clean
    } else if conflicts
        .iter()
        .any(|c| c.class == ConflictClass::SharedSemantic)
    {
        ScanVerdict::NeedsJudgment
    } else {
        ScanVerdict::MechanicallyResolvable
    }
}

fn is_human_edit(edit: &HumanEditEvidence, explicit_humans: &[String]) -> bool {
    let author_lc = edit.author.to_ascii_lowercase();
    let email_lc = edit.email.to_ascii_lowercase();
    if explicit_humans.iter().any(|h| {
        let h_lc = h.to_ascii_lowercase();
        author_lc == h_lc
            || email_lc == h_lc
            || author_lc.contains(&h_lc)
            || email_lc.contains(&h_lc)
    }) {
        return true;
    }
    !AUTOMATED_AUTHOR_TOKENS
        .iter()
        .any(|tok| author_lc.contains(tok) || email_lc.contains(tok))
}

/// Pure, I/O-free classification of a conflict set into a validated `ConflictContext`.
pub fn classify_conflicts(
    input: &ConflictScanInput,
    facts: &ConflictFacts,
) -> Result<ConflictContext, RepoToolError> {
    input.validate()?;
    validate_git_ref("merge_base", &facts.merge_base)?;

    let rules = input.effective_generated_rules();
    let owned_set: BTreeSet<&str> = input.task_owned_paths.iter().map(String::as_str).collect();
    let mut paths: Vec<&str> = facts.conflicted_paths.iter().map(String::as_str).collect();
    paths.sort_unstable();
    paths.dedup();

    let mut conflicts = Vec::with_capacity(paths.len());
    for path in paths {
        validate_repo_relative_path("conflicted_paths", path)?;
        let base_edit = facts.base_side_edits.get(path);
        let human_edit = base_edit
            .filter(|e| is_human_edit(e, &input.human_authors))
            .cloned();
        let is_owned = owned_set.contains(path);
        let owning_task = if is_owned {
            Some(
                input
                    .task_id
                    .clone()
                    .unwrap_or_else(|| "current-task".to_string()),
            )
        } else {
            None
        };

        // 1. Generated files are always regenerated, never hand-merged.
        if let Some(rule) = rules.iter().find(|r| r.matches(path)) {
            conflicts.push(ClassifiedConflict {
                path: path.to_string(),
                class: ConflictClass::Generated,
                action: ConflictAction::RegenerateNeverHandMerge,
                evidence: ConflictEvidence {
                    owning_task,
                    generator: Some(rule.command.clone()),
                    last_human_edit: human_edit,
                    reason: format!(
                        "Matches generator rule `{}`; regenerate instead of hand-merging.",
                        rule.pattern
                    ),
                },
            });
            continue;
        }

        // 2. Base-side human edit: preserve by default unless the same semantic
        //    region collides with an explicit task-owned change.
        if let Some(edit) = human_edit {
            if is_owned && facts.semantic_collisions.contains(path) {
                conflicts.push(ClassifiedConflict {
                    path: path.to_string(),
                    class: ConflictClass::SharedSemantic,
                    action: ConflictAction::EscalateAsDecision,
                    evidence: ConflictEvidence {
                        owning_task,
                        generator: None,
                        last_human_edit: Some(edit),
                        reason: "Both the task and a manual human edit modified the same semantic region.".into(),
                    },
                });
            } else {
                conflicts.push(ClassifiedConflict {
                    path: path.to_string(),
                    class: ConflictClass::ManualChange,
                    action: ConflictAction::Preserve,
                    evidence: ConflictEvidence {
                        owning_task,
                        generator: None,
                        last_human_edit: Some(edit),
                        reason: "Human edit detected on base branch; preserve manual change rather than overwriting.".into(),
                    },
                });
            }
            continue;
        }

        // 3. Task-owned path with no conflicting manual human edit.
        if is_owned && !facts.semantic_collisions.contains(path) {
            conflicts.push(ClassifiedConflict {
                path: path.to_string(),
                class: ConflictClass::TaskOwned,
                action: ConflictAction::ReplayTask,
                evidence: ConflictEvidence {
                    owning_task,
                    generator: None,
                    last_human_edit: None,
                    reason: "Path belongs exclusively to the task's owned scope with no manual base edit.".into(),
                },
            });
            continue;
        }

        // 4. Shared semantic conflict: escalate as a decision, never auto-resolve.
        conflicts.push(ClassifiedConflict {
            path: path.to_string(),
            class: ConflictClass::SharedSemantic,
            action: ConflictAction::EscalateAsDecision,
            evidence: ConflictEvidence {
                owning_task,
                generator: None,
                last_human_edit: base_edit.cloned(),
                reason: "Both sides modified shared logic outside mechanical ownership rules; escalate as decision.".into(),
            },
        });
    }

    let verdict = derive_verdict(&conflicts);
    let context = ConflictContext {
        base: input.base.clone(),
        candidate: input.candidate.clone(),
        merge_base: facts.merge_base.clone(),
        verdict,
        conflicts,
    };
    context.validate()?;
    Ok(context)
}

/// Parse the output of `git merge-tree --write-tree --name-only --no-messages`.
/// Exit code 0 -> clean (empty vec); exit code 1 -> conflicting paths (lines after tree OID).
pub(crate) fn parse_merge_tree_conflicts(
    exit_code: i32,
    stdout: &str,
    stderr: &str,
) -> Result<Vec<String>, RepoToolError> {
    match exit_code {
        0 => Ok(Vec::new()),
        1 => {
            let mut paths = Vec::new();
            for line in stdout.lines().skip(1) {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    break;
                }
                paths.push(trimmed.to_string());
            }
            paths.sort();
            paths.dedup();
            Ok(paths)
        }
        other => Err(RepoToolError::Process(format!(
            "git merge-tree failed with exit code {other}: {}",
            stderr.trim()
        ))),
    }
}

/// Parse one line from `git log -n 1 --format=%H%x1f%an%x1f%ae%x1f%s`.
pub(crate) fn parse_git_log_record(stdout: &str) -> Option<HumanEditEvidence> {
    let line = stdout.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    let mut parts = line.split('\x1f');
    let commit = parts.next()?.trim().to_string();
    let author = parts.next()?.trim().to_string();
    let email = parts.next()?.trim().to_string();
    let subject = parts.next().unwrap_or("").trim().to_string();
    if commit.is_empty() || author.is_empty() {
        return None;
    }
    Some(HumanEditEvidence {
        commit,
        author,
        email,
        subject,
    })
}

/// Read-only `conflict-scan` runner wired over the crate's `RepoProcRequest` port.
/// Validates `input` BEFORE making any subprocess call, and never touches the
/// working tree, refs, or index.
pub fn run_conflict_scan<P>(
    proc: &P,
    repo_root: &Path,
    input: &ConflictScanInput,
) -> Result<ConflictContext, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    input.validate()?;

    let merge_base = git_capture_ok(
        proc,
        repo_root,
        vec![
            "merge-base".into(),
            input.base.clone(),
            input.candidate.clone(),
        ],
    )?
    .trim()
    .to_string();
    validate_git_ref("merge_base", &merge_base)?;

    let mut mt_req = RepoProcRequest::captured(
        "git",
        vec![
            "merge-tree".into(),
            "--write-tree".into(),
            "--name-only".into(),
            "--no-messages".into(),
            input.base.clone(),
            input.candidate.clone(),
        ],
    );
    mt_req.cwd = Some(repo_root.to_path_buf());
    let mt_resp = proc.execute(mt_req)?;
    let conflicted_paths = parse_merge_tree_conflicts(
        mt_resp.exit_code,
        &mt_resp.stdout_str(),
        &mt_resp.stderr_str(),
    )?;

    let mut base_side_edits = BTreeMap::new();
    for path in &conflicted_paths {
        let log_out = git_capture_ok(
            proc,
            repo_root,
            vec![
                "log".into(),
                "-n".into(),
                "1".into(),
                "--format=%H%x1f%an%x1f%ae%x1f%s".into(),
                format!("{merge_base}..{}", input.base),
                "--".into(),
                path.clone(),
            ],
        )?;
        if let Some(edit) = parse_git_log_record(&log_out) {
            base_side_edits.insert(path.clone(), edit);
        }
    }

    let facts = ConflictFacts {
        merge_base,
        conflicted_paths,
        base_side_edits,
        semantic_collisions: BTreeSet::new(),
    };
    classify_conflicts(input, &facts)
}

fn git_capture_ok<P>(proc: &P, repo_root: &Path, args: Vec<String>) -> Result<String, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut req = RepoProcRequest::captured("git", args.clone());
    req.cwd = Some(repo_root.to_path_buf());
    let resp = proc.execute(req)?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git {} failed (exit {}): {}",
            args.join(" "),
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }
    Ok(resp.stdout_str())
}

#[cfg(test)]
mod tests {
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
                "src/rust/forge-scene/out.generated.rs".into(),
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
            "src/rust/forge-work/src/policy.rs".into(),
            human_edit("Leonardo Rocha", "Tune live timeout threshold"),
        );
        let facts = ConflictFacts {
            merge_base: "a".repeat(40),
            conflicted_paths: vec!["src/rust/forge-work/src/policy.rs".into()],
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
        input.task_owned_paths = vec!["src/rust/forge-work/src/new_feature.rs".into()];
        let mut edits = BTreeMap::new();
        edits.insert(
            "src/rust/forge-work/src/new_feature.rs".into(),
            HumanEditEvidence {
                commit: "c".repeat(40),
                author: "codex-worker".into(),
                email: "codex@forge.local".into(),
                subject: "Automated formatting pass".into(),
            },
        );
        let facts = ConflictFacts {
            merge_base: "a".repeat(40),
            conflicted_paths: vec!["src/rust/forge-work/src/new_feature.rs".into()],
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
        input.task_owned_paths = vec!["src/rust/forge-work/src/router.rs".into()];
        let mut edits = BTreeMap::new();
        edits.insert(
            "src/rust/forge-work/src/router.rs".into(),
            human_edit("Leonardo Rocha", "Refactor dispatch priority"),
        );
        edits.insert(
            "src/rust/forge-work/src/shared.rs".into(),
            HumanEditEvidence {
                commit: "d".repeat(40),
                author: "forge-bot".into(),
                email: "bot@forge.local".into(),
                subject: "Reconcile shared state".into(),
            },
        );
        let mut collisions = BTreeSet::new();
        collisions.insert("src/rust/forge-work/src/router.rs".into());
        let facts = ConflictFacts {
            merge_base: "a".repeat(40),
            conflicted_paths: vec![
                "src/rust/forge-work/src/router.rs".into(),
                "src/rust/forge-work/src/shared.rs".into(),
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
}
