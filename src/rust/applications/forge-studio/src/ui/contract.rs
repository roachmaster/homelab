//! Typed Studio UI actions, effects, checkpoints, wire events, and validation.

use forge_ui::{
    view::{BadgeTone, BadgeView, Tone},
    FailureKind, PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};

/// Presentation bindings emitted for the Studio declarative DOM.
pub type StudioPresentation<Action = StudioAction> =
    forge_ui::ViewModel<Action, StudioInputAction>;

/// Typed Studio worker output frame carrying presentation bindings, prepared
/// side effects, and an optional Rust-owned checkpoint snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ViewModel<
    Action = StudioAction,
    Effect = StudioEffect,
    Checkpoint = StudioCheckpoint,
> {
    pub protocol_version: u16,
    pub view: StudioPresentation<Action>,
    pub effects: Vec<Effect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Checkpoint>,
    pub error: Option<String>,
    pub has_workspace_work: bool,
}

impl<Action, Effect, Checkpoint> ViewModel<Action, Effect, Checkpoint> {
    pub fn new(
        view: StudioPresentation<Action>,
        effects: Vec<Effect>,
        checkpoint: Option<Checkpoint>,
    ) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            view,
            effects,
            checkpoint,
            error: None,
            has_workspace_work: false,
        }
    }

    pub fn with_error(view: StudioPresentation<Action>, message: impl Into<String>) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            view,
            effects: Vec::new(),
            checkpoint: None,
            error: Some(message.into()),
            has_workspace_work: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectKey {
    pub node: String,
    pub project: String,
}

impl ProjectKey {
    pub fn is_valid(&self) -> bool {
        is_name(&self.node, 64) && is_name(&self.project, 64)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioProject {
    pub node: String,
    pub project: String,
    pub revision: String,
    pub profiles: Vec<String>,
}

impl StudioProject {
    pub fn key(&self) -> ProjectKey {
        ProjectKey {
            node: self.node.clone(),
            project: self.project.clone(),
        }
    }

    pub fn is_valid(&self) -> bool {
        is_name(&self.node, 64)
            && is_name(&self.project, 64)
            && is_revision(&self.revision)
            && self.profiles.len() <= 32
            && self.profiles.iter().all(|profile| is_name(profile, 64))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioArtifact {
    pub sha256: String,
    pub bytes: u64,
    pub preview_url: String,
}

impl StudioArtifact {
    /// Display the UTC expiry carried by Studio's short-lived signed URL.
    pub fn expiry_label(&self) -> Option<String> {
        let (_, path) = self.preview_url.split_once("/preview/")?;
        let (digest, suffix) = path.split_once('/')?;
        let token = suffix.strip_suffix("/index.html")?;
        let (expiry, signature) = token.split_once('.')?;
        if digest != self.sha256
            || signature.len() != 64
            || !is_hex_digest(signature)
            || expiry.len() > 12
            || !expiry.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let second = expiry.parse::<u64>().ok()? % 86_400;
        Some(format!(
            "Preview link expires at {:02}:{:02}:{:02} UTC.",
            second / 3600,
            second / 60 % 60,
            second % 60
        ))
    }

    pub fn is_valid(&self) -> bool {
        self.sha256.len() == 64
            && is_hex_digest(&self.sha256)
            && self.bytes > 0
            && is_preview_url(&self.preview_url)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioBuildEvent {
    pub sequence: u64,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudioBuild {
    pub build_id: String,
    pub project: ProjectKey,
    pub revision: String,
    pub profile: String,
    pub state: String,
    pub events: Vec<StudioBuildEvent>,
    #[serde(default)]
    pub artifact: Option<StudioArtifact>,
}

impl StudioBuild {
    pub fn is_active(&self) -> bool {
        is_active_state(&self.state)
    }

    pub fn is_valid(&self) -> bool {
        is_build_id(&self.build_id)
            && self.project.is_valid()
            && is_revision(&self.revision)
            && is_name(&self.profile, 64)
            && is_name(&self.state, 48)
            && self.events.len() <= 100
            && self
                .events
                .iter()
                .all(|event| event.sequence > 0 && is_name(&event.state, 48))
            && self
                .events
                .windows(2)
                .all(|pair| pair[0].sequence < pair[1].sequence)
            && self
                .artifact
                .as_ref()
                .is_none_or(StudioArtifact::is_valid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitTarget {
    pub project: ProjectKey,
    pub profile: String,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitIntent {
    pub target: SubmitTarget,
    pub key: String,
}

impl SubmitIntent {
    pub fn is_valid(&self) -> bool {
        self.target.project.is_valid()
            && is_name(&self.target.profile, 64)
            && is_revision(&self.target.revision)
            && is_name(&self.key, 128)
    }
}

/// Rust-owned session checkpoint persisted opaquely by the browser host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioCheckpoint {
    pub project: ProjectKey,
    pub profile: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<SubmitIntent>,
}

/// Typed button and control actions projected into [`StudioPresentation`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioAction {
    SubmitBuild {},
    CancelBuild {},
    OpenPreview {},
}

/// Typed input binding actions projected into [`StudioPresentation`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioInputAction {
    SetRevision {},
}

/// Inbound worker events dispatched to [`crate::ui::StudioModel`].
///
/// Unknown fields on `Paired` (such as the Portal IDE `catalog` object returned
/// by `ui.session.resume`) are intentionally ignored so Studio remains decoupled
/// from IDE-only catalog types.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioEvent {
    Resume {},
    RestoreCheckpoint {
        checkpoint: StudioCheckpoint,
    },
    Paired {
        request_id: String,
    },
    PairFailed {
        request_id: String,
        #[serde(default)]
        message: String,
    },
    #[serde(rename = "game_projects_listed")]
    ProjectsListed {
        request_id: String,
        projects: Vec<StudioProject>,
    },
    SelectProject {
        value: String,
    },
    SelectProfile {
        value: String,
    },
    SetRevision {
        value: String,
    },
    SubmitBuild {
        idempotency_key: String,
    },
    #[serde(rename = "game_build_submitted")]
    BuildSubmitted {
        request_id: String,
        build: StudioBuild,
    },
    PollBuild {
        build_revision: u64,
    },
    #[serde(rename = "game_build_status")]
    BuildStatus {
        request_id: String,
        build: StudioBuild,
    },
    CancelBuild {},
    #[serde(rename = "game_build_cancelled")]
    BuildCancelled {
        request_id: String,
        build: StudioBuild,
    },
    OpenPreview {},
    #[serde(rename = "game_artifact_opened")]
    ArtifactOpened {
        request_id: String,
        artifact: StudioArtifact,
    },
    #[serde(rename = "game_failed")]
    GameFailed {
        request_id: String,
        code: String,
    },
    NetworkFailed {
        request_id: String,
        category: FailureKind,
    },
}

/// Prepared effects emitted by [`crate::ui::StudioModel`] for the generated worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioEffect {
    Resume {
        request_id: String,
    },
    #[serde(rename = "game_project_list")]
    ProjectList {
        request_id: String,
    },
    #[serde(rename = "game_build_submit")]
    BuildSubmit {
        request_id: String,
        project: ProjectKey,
        revision: String,
        profile: String,
        idempotency_key: String,
    },
    #[serde(rename = "game_build_get")]
    BuildGet {
        request_id: String,
        project: ProjectKey,
        build_id: String,
    },
    #[serde(rename = "game_build_cancel")]
    BuildCancel {
        request_id: String,
        project: ProjectKey,
        build_id: String,
    },
    #[serde(rename = "game_artifact_get")]
    ArtifactGet {
        request_id: String,
        project: ProjectKey,
        build_id: String,
    },
    SchedulePoll {
        build_revision: u64,
    },
    ScheduleRetryPoll {
        build_revision: u64,
    },
    Navigate {
        url: String,
    },
}

pub fn is_name(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

pub fn is_hex_digest(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn is_revision(value: &str) -> bool {
    value.len() == 40 && is_hex_digest(value)
}

pub fn is_build_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

pub fn is_preview_url(value: &str) -> bool {
    value.len() <= 2048
        && (value.starts_with("https://") || value.starts_with("http://"))
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

pub fn is_active_state(state: &str) -> bool {
    matches!(state, "queued" | "running" | "retrying")
}

pub fn state_label(state: &str) -> &str {
    match state {
        "queued" => "Queued",
        "running" => "Building",
        "completed" | "succeeded" => "Ready",
        "failed" => "Failed",
        "cancelled" => "Cancelled",
        "retrying" => "Waiting to retry",
        other => other,
    }
}

pub fn state_tone(state: &str) -> Tone {
    match state {
        "running" | "completed" | "succeeded" => Tone::Accent,
        "failed" => Tone::Error,
        "cancelled" | "retrying" => Tone::Warning,
        _ => Tone::Neutral,
    }
}

pub fn state_badge(state: &str) -> BadgeView {
    let tone = match state {
        "completed" | "succeeded" => BadgeTone::Success,
        "running" => BadgeTone::Accent,
        "failed" => BadgeTone::Error,
        "cancelled" | "retrying" => BadgeTone::Warning,
        _ => BadgeTone::Neutral,
    };
    BadgeView {
        label: state_label(state).into(),
        tone,
    }
}

pub fn error_message_for_code(code: &str) -> &'static str {
    match code {
        "not_found" => "That project, build, or preview is unavailable.",
        "idempotency_conflict" => "This build request conflicts with a previous submission.",
        "capacity" => "Studio is busy. Try again shortly.",
        _ => "Studio could not complete the request.",
    }
}
