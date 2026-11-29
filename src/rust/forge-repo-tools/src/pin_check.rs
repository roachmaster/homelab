//! Pure pin-freshness validation and verdict evaluation (`forge-repo pin-check`).
//!
//! Following the Forge way: `PinContext` (and `PinCheckInput`) are expressed and
//! validated as pure values BEFORE any runtime git or filesystem port is touched.
//! `pin-check` is strictly read-only — it never mutates working tree, refs, or index.

use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Machine-readable pin freshness verdict.
/// Vocabulary is fixed: `current | stale-base | stale-digest | both`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PinVerdict {
    Current,
    StaleBase,
    StaleDigest,
    Both,
}

impl PinVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::StaleBase => "stale-base",
            Self::StaleDigest => "stale-digest",
            Self::Both => "both",
        }
    }
}

/// Old/new pin values reported when a pin is stale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinDrift {
    pub old: String,
    pub new: String,
}

/// Expressed, validated context value for `forge-repo pin-check`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinContext {
    pub task_base_revision: String,
    pub main_tip: String,
    pub workflow_policy_digest: String,
    pub recipe_policy_digest: String,
    pub generation_count: u32,
}

impl PinContext {
    pub fn new(
        task_base_revision: impl Into<String>,
        main_tip: impl Into<String>,
        workflow_policy_digest: impl Into<String>,
        recipe_policy_digest: impl Into<String>,
        generation_count: u32,
    ) -> Result<Self, RepoToolError> {
        let ctx = Self {
            task_base_revision: task_base_revision.into(),
            main_tip: main_tip.into(),
            workflow_policy_digest: workflow_policy_digest.into(),
            recipe_policy_digest: recipe_policy_digest.into(),
            generation_count,
        };
        ctx.validate()?;
        Ok(ctx)
    }

    /// Validate all fields purely without touching any runtime I/O.
    pub fn validate(&self) -> Result<(), RepoToolError> {
        validate_git_sha("task_base_revision", &self.task_base_revision)?;
        validate_git_sha("main_tip", &self.main_tip)?;
        validate_sha256("workflow_policy_digest", &self.workflow_policy_digest)?;
        validate_sha256("recipe_policy_digest", &self.recipe_policy_digest)?;
        Ok(())
    }
}

/// How `main_tip` is supplied to `pin_check`: either already resolved as a
/// validated SHA or named as a safe Git ref resolved read-only via `git rev-parse`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum MainTipSource {
    Explicit { sha: String },
    GitRef { reference: String },
}

/// Validated input for `RepoToolsService::pin_check`.
/// Every field is validated BEFORE any git subprocess is executed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinCheckInput {
    pub task_base_revision: String,
    pub main_tip: MainTipSource,
    pub workflow_policy_digest: String,
    pub recipe_policy_digest: String,
    pub generation_count: u32,
}

impl PinCheckInput {
    pub fn from_context(ctx: PinContext) -> Result<Self, RepoToolError> {
        ctx.validate()?;
        Ok(Self {
            task_base_revision: ctx.task_base_revision,
            main_tip: MainTipSource::Explicit { sha: ctx.main_tip },
            workflow_policy_digest: ctx.workflow_policy_digest,
            recipe_policy_digest: ctx.recipe_policy_digest,
            generation_count: ctx.generation_count,
        })
    }

    pub fn with_main_ref(
        task_base_revision: impl Into<String>,
        main_ref: impl Into<String>,
        workflow_policy_digest: impl Into<String>,
        recipe_policy_digest: impl Into<String>,
        generation_count: u32,
    ) -> Result<Self, RepoToolError> {
        let input = Self {
            task_base_revision: task_base_revision.into(),
            main_tip: MainTipSource::GitRef {
                reference: main_ref.into(),
            },
            workflow_policy_digest: workflow_policy_digest.into(),
            recipe_policy_digest: recipe_policy_digest.into(),
            generation_count,
        };
        input.validate()?;
        Ok(input)
    }

    /// Validate all fields purely BEFORE any runtime I/O.
    pub fn validate(&self) -> Result<(), RepoToolError> {
        validate_git_sha("task_base_revision", &self.task_base_revision)?;
        match &self.main_tip {
            MainTipSource::Explicit { sha } => validate_git_sha("main_tip", sha)?,
            MainTipSource::GitRef { reference } => validate_git_ref("main_ref", reference)?,
        }
        validate_sha256("workflow_policy_digest", &self.workflow_policy_digest)?;
        validate_sha256("recipe_policy_digest", &self.recipe_policy_digest)?;
        Ok(())
    }
}

/// JSON output of `forge-repo pin-check`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinCheckReport {
    pub verdict: PinVerdict,
    pub context: PinContext,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<PinDrift>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_digest: Option<PinDrift>,
}

/// Pure, I/O-free pin verdict evaluation over a validated `PinContext`.
pub fn evaluate_pin_context(ctx: &PinContext) -> Result<PinCheckReport, RepoToolError> {
    ctx.validate()?;

    let base_drift = if ctx.task_base_revision != ctx.main_tip {
        Some(PinDrift {
            old: ctx.task_base_revision.clone(),
            new: ctx.main_tip.clone(),
        })
    } else {
        None
    };

    let digest_drift = if ctx.recipe_policy_digest != ctx.workflow_policy_digest {
        Some(PinDrift {
            old: ctx.recipe_policy_digest.clone(),
            new: ctx.workflow_policy_digest.clone(),
        })
    } else {
        None
    };

    let verdict = match (&base_drift, &digest_drift) {
        (None, None) => PinVerdict::Current,
        (Some(_), None) => PinVerdict::StaleBase,
        (None, Some(_)) => PinVerdict::StaleDigest,
        (Some(_), Some(_)) => PinVerdict::Both,
    };

    Ok(PinCheckReport {
        verdict,
        context: ctx.clone(),
        base_revision: base_drift,
        policy_digest: digest_drift,
    })
}

/// Read-only `pin-check` runner wired over the crate's `RepoProcRequest` port.
/// Validates `input` BEFORE touching `proc`.
pub fn run_pin_check<P>(
    proc: &P,
    repo_root: &Path,
    input: &PinCheckInput,
) -> Result<PinCheckReport, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    input.validate()?;

    let resolved_main_tip = match &input.main_tip {
        MainTipSource::Explicit { sha } => sha.clone(),
        MainTipSource::GitRef { reference } => resolve_git_commit(proc, repo_root, reference)?,
    };

    let ctx = PinContext::new(
        input.task_base_revision.clone(),
        resolved_main_tip,
        input.workflow_policy_digest.clone(),
        input.recipe_policy_digest.clone(),
        input.generation_count,
    )?;
    evaluate_pin_context(&ctx)
}

fn resolve_git_commit<P>(
    proc: &P,
    repo_root: &Path,
    reference: &str,
) -> Result<String, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut req = RepoProcRequest::captured(
        "git",
        vec![
            "rev-parse".into(),
            "--verify".into(),
            "--quiet".into(),
            format!("{reference}^{{commit}}"),
        ],
    );
    req.cwd = Some(repo_root.to_path_buf());
    let resp = proc.execute(req)?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git rev-parse failed for ref `{reference}`: {}",
            resp.stderr_str().trim()
        )));
    }
    let sha = resp.stdout_str().trim().to_string();
    validate_git_sha("resolved main_tip", &sha)?;
    Ok(sha)
}

pub(crate) fn validate_git_sha(field: &str, value: &str) -> Result<(), RepoToolError> {
    let valid_len = value.len() == 40 || value.len() == 64;
    if !valid_len
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(RepoToolError::Config(format!(
            "{field} must be a 40-char (or 64-char) lowercase hex Git SHA, got {value:?}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_sha256(field: &str, value: &str) -> Result<(), RepoToolError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(RepoToolError::Config(format!(
            "{field} must be a 64-char lowercase hex SHA-256 digest, got {value:?}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_git_ref(field: &str, value: &str) -> Result<(), RepoToolError> {
    if value.is_empty()
        || value.len() > 256
        || value.starts_with('-')
        || value.contains("..")
        || value.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '\\' | ':' | '?' | '*' | '[')
        })
    {
        return Err(RepoToolError::Config(format!(
            "{field} must be a safe non-empty Git ref, got {value:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(ch: char) -> String {
        std::iter::repeat_n(ch, 40).collect()
    }

    fn digest(ch: char) -> String {
        std::iter::repeat_n(ch, 64).collect()
    }

    #[test]
    fn verdict_current_when_base_and_digest_match() {
        let ctx = PinContext::new(sha('a'), sha('a'), digest('1'), digest('1'), 0).unwrap();
        let report = evaluate_pin_context(&ctx).unwrap();
        assert_eq!(report.verdict, PinVerdict::Current);
        assert_eq!(report.verdict.as_str(), "current");
        assert!(report.base_revision.is_none());
        assert!(report.policy_digest.is_none());
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["verdict"], "current");
        assert!(json.get("base_revision").is_none());
        assert!(json.get("policy_digest").is_none());
    }

    #[test]
    fn verdict_stale_base_reports_old_and_new_revisions() {
        let ctx = PinContext::new(sha('a'), sha('b'), digest('1'), digest('1'), 1).unwrap();
        let report = evaluate_pin_context(&ctx).unwrap();
        assert_eq!(report.verdict, PinVerdict::StaleBase);
        assert_eq!(report.verdict.as_str(), "stale-base");
        assert_eq!(
            report.base_revision,
            Some(PinDrift {
                old: sha('a'),
                new: sha('b'),
            })
        );
        assert!(report.policy_digest.is_none());
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["verdict"], "stale-base");
        assert_eq!(json["base_revision"]["old"], sha('a'));
        assert_eq!(json["base_revision"]["new"], sha('b'));
        assert_eq!(json["context"]["generation_count"], 1);
    }

    #[test]
    fn verdict_stale_digest_reports_old_and_new_digests() {
        let ctx = PinContext::new(sha('a'), sha('a'), digest('2'), digest('1'), 0).unwrap();
        let report = evaluate_pin_context(&ctx).unwrap();
        assert_eq!(report.verdict, PinVerdict::StaleDigest);
        assert_eq!(report.verdict.as_str(), "stale-digest");
        assert!(report.base_revision.is_none());
        assert_eq!(
            report.policy_digest,
            Some(PinDrift {
                old: digest('1'),
                new: digest('2'),
            })
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["verdict"], "stale-digest");
        assert_eq!(json["policy_digest"]["old"], digest('1'));
        assert_eq!(json["policy_digest"]["new"], digest('2'));
    }

    #[test]
    fn verdict_both_reports_both_drifts() {
        let ctx = PinContext::new(sha('a'), sha('c'), digest('2'), digest('1'), 2).unwrap();
        let report = evaluate_pin_context(&ctx).unwrap();
        assert_eq!(report.verdict, PinVerdict::Both);
        assert_eq!(report.verdict.as_str(), "both");
        assert_eq!(
            report.base_revision,
            Some(PinDrift {
                old: sha('a'),
                new: sha('c'),
            })
        );
        assert_eq!(
            report.policy_digest,
            Some(PinDrift {
                old: digest('1'),
                new: digest('2'),
            })
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["verdict"], "both");
    }

    #[test]
    fn invalid_pin_context_is_rejected_purely() {
        assert!(matches!(
            PinContext::new("not-a-sha", sha('a'), digest('1'), digest('1'), 0),
            Err(RepoToolError::Config(_))
        ));
        assert!(matches!(
            PinContext::new(
                sha('a').to_uppercase(),
                sha('a'),
                digest('1'),
                digest('1'),
                0
            ),
            Err(RepoToolError::Config(_))
        ));
        assert!(matches!(
            PinContext::new(sha('a'), sha('a'), "short", digest('1'), 0),
            Err(RepoToolError::Config(_))
        ));
        assert!(matches!(
            PinCheckInput::with_main_ref(sha('a'), "--bad-ref", digest('1'), digest('1'), 0),
            Err(RepoToolError::Config(_))
        ));
        assert!(matches!(
            PinCheckInput::with_main_ref(sha('a'), "a..b", digest('1'), digest('1'), 0),
            Err(RepoToolError::Config(_))
        ));
    }
}
