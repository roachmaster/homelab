//! Pure, runtime-free Forge Studio UI state machine implementing
//! [`forge_ui::RenderView`] and [`forge_ui::WasmModel`].

use super::contract::{
    error_message_for_code, is_build_id, is_name, is_preview_url, is_revision, state_badge,
    state_label, state_tone, StudioAction, StudioBuild, StudioCheckpoint, StudioEffect,
    StudioEvent, StudioInputAction, StudioPresentation, StudioProject, SubmitIntent, SubmitTarget,
    ViewModel,
};
use forge_ui::{
    failure_label, is_valid_token,
    view::{
        ButtonBinding, InputBinding, OptionView, SelectBinding, TimeView, TimelineBinding,
        TimelineRow, Tone,
    },
    FailureKind, FrameError, InputFrame, RenderView, WasmModel,
};

const MAX_PROJECTS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
enum InFlightAction {
    Submit(String),
    Cancel(String),
    Artifact(String),
}

/// Portable Forge Studio UI model driven across the bounded WASM worker ABI.
#[derive(Clone, Debug)]
pub struct StudioModel {
    request_seq: u64,
    build_revision: u64,
    connected: bool,
    projects_loaded: bool,
    projects: Vec<StudioProject>,
    selected_index: usize,
    profile: String,
    revision: String,
    build: Option<StudioBuild>,
    intent: Option<SubmitIntent>,
    pending_checkpoint: Option<StudioCheckpoint>,
    in_flight_resume: Option<String>,
    in_flight_list: Option<String>,
    in_flight_action: Option<InFlightAction>,
    in_flight_poll: Option<(String, u64)>,
    status: String,
    status_tone: Tone,
    last_preview_url: Option<String>,
}

impl Default for StudioModel {
    fn default() -> Self {
        Self {
            request_seq: 0,
            build_revision: 0,
            connected: false,
            projects_loaded: false,
            projects: Vec::new(),
            selected_index: 0,
            profile: String::new(),
            revision: String::new(),
            build: None,
            intent: None,
            pending_checkpoint: None,
            in_flight_resume: None,
            in_flight_list: None,
            in_flight_action: None,
            in_flight_poll: None,
            status: "Connecting to Studio…".into(),
            status_tone: Tone::Neutral,
            last_preview_url: None,
        }
    }
}

impl StudioModel {
    pub fn connected(&self) -> bool {
        self.connected
    }

    pub fn busy(&self) -> bool {
        self.in_flight_action.is_some()
    }

    pub fn is_active(&self) -> bool {
        self.build.as_ref().is_some_and(StudioBuild::is_active)
    }

    pub fn has_artifact(&self) -> bool {
        self.build
            .as_ref()
            .is_some_and(|build| build.artifact.is_some())
    }

    pub fn controls_visible(&self) -> bool {
        self.projects_loaded && !self.projects.is_empty()
    }

    pub fn build_revision(&self) -> u64 {
        self.build_revision
    }

    pub fn selected_project(&self) -> Option<&StudioProject> {
        self.projects.get(self.selected_index)
    }

    pub fn current_checkpoint(&self) -> Option<StudioCheckpoint> {
        let project = self.selected_project()?;
        Some(StudioCheckpoint {
            project: project.key(),
            profile: self.profile.clone(),
            revision: self.revision.clone(),
            build_id: self.build.as_ref().map(|build| build.build_id.clone()),
            intent: self.intent.clone(),
        })
    }

    pub fn last_preview_url(&self) -> Option<&str> {
        self.last_preview_url.as_deref()
    }

    fn next_request_id(&mut self) -> String {
        self.request_seq = self.request_seq.saturating_add(1);
        format!("studio-req-{}", self.request_seq)
    }

    fn apply_selected_project_defaults(&mut self) {
        if let Some(project) = self.projects.get(self.selected_index) {
            self.profile = project.profiles.first().cloned().unwrap_or_default();
            self.revision = project.revision.clone();
        } else {
            self.profile.clear();
            self.revision.clear();
        }
    }

    fn apply_checkpoint(&mut self, checkpoint: StudioCheckpoint, effects: &mut Vec<StudioEffect>) {
        let Some(index) = self.projects.iter().position(|item| {
            item.node == checkpoint.project.node && item.project == checkpoint.project.project
        }) else {
            return;
        };
        self.selected_index = index;
        self.apply_selected_project_defaults();
        let selected = self.projects[index].clone();
        if selected.profiles.iter().any(|p| p == &checkpoint.profile) {
            self.profile = checkpoint.profile;
        }
        if is_revision(&checkpoint.revision) {
            self.revision = checkpoint.revision;
        }
        if let Some(intent) = checkpoint.intent {
            if intent.is_valid() {
                self.intent = Some(intent);
            }
        }
        if let Some(build_id) = checkpoint.build_id {
            if is_build_id(&build_id) {
                let request_id = self.next_request_id();
                self.in_flight_poll = Some((request_id.clone(), self.build_revision));
                effects.push(StudioEffect::BuildGet {
                    request_id,
                    project: selected.key(),
                    build_id,
                });
            }
        }
    }

    fn accept_build(&mut self, build: StudioBuild, effects: &mut Vec<StudioEffect>) {
        self.build_revision = self.build_revision.saturating_add(1);
        self.status = state_label(&build.state).into();
        self.status_tone = state_tone(&build.state);
        let active = build.is_active();
        self.build = Some(build);
        if active {
            effects.push(StudioEffect::SchedulePoll {
                build_revision: self.build_revision,
            });
        }
    }

    fn handle_request_failure(
        &mut self,
        request_id: &str,
        message: String,
        resume_message: &str,
        effects: &mut Vec<StudioEffect>,
    ) {
        if self.in_flight_resume.as_deref() == Some(request_id) {
            self.in_flight_resume = None;
            self.status = resume_message.into();
            self.status_tone = Tone::Error;
            return;
        }
        if self.in_flight_list.as_deref() == Some(request_id) {
            self.in_flight_list = None;
            self.status = message;
            self.status_tone = Tone::Error;
            return;
        }
        let matched_action = self.in_flight_action.as_ref().and_then(|action| {
            let id = match action {
                InFlightAction::Submit(id)
                | InFlightAction::Cancel(id)
                | InFlightAction::Artifact(id) => id,
            };
            (id == request_id).then_some(matches!(action, InFlightAction::Cancel(_)))
        });
        if let Some(was_cancel) = matched_action {
            self.in_flight_action = None;
            self.status = message;
            self.status_tone = Tone::Error;
            if was_cancel && self.is_active() {
                effects.push(StudioEffect::ScheduleRetryPoll {
                    build_revision: self.build_revision,
                });
            }
            return;
        }
        let matched_poll = self
            .in_flight_poll
            .as_ref()
            .filter(|(poll_id, _)| poll_id == request_id)
            .map(|(_, rev)| *rev);
        if let Some(requested_rev) = matched_poll {
            self.in_flight_poll = None;
            if requested_rev == self.build_revision {
                self.status = message;
                self.status_tone = Tone::Error;
                if self.is_active() {
                    effects.push(StudioEffect::ScheduleRetryPoll {
                        build_revision: self.build_revision,
                    });
                }
            }
        }
    }
}

impl RenderView for StudioModel {
    type View = StudioPresentation;

    fn render_view(&self) -> Self::View {
        let mut view = StudioPresentation::default();
        let controls_visible = self.controls_visible();
        let inputs_disabled = !controls_visible || self.busy() || self.is_active();

        view.set_visible("studio-screen", true);
        view.set_text("studio-status", &self.status, self.status_tone);
        view.set_visible("studio-controls", controls_visible);

        let project_options = self
            .projects
            .iter()
            .enumerate()
            .map(|(index, item)| OptionView {
                value: index.to_string(),
                label: format!("{} · {}", item.project, item.node),
            })
            .collect();
        view.choices.push(SelectBinding {
            id: "studio-project",
            value: if controls_visible {
                self.selected_index.to_string()
            } else {
                String::new()
            },
            disabled: inputs_disabled,
            options: project_options,
        });

        let profile_options = self
            .selected_project()
            .map(|project| {
                project
                    .profiles
                    .iter()
                    .map(|name| OptionView {
                        value: name.clone(),
                        label: name.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        view.choices.push(SelectBinding {
            id: "studio-profile",
            value: self.profile.clone(),
            disabled: inputs_disabled,
            options: profile_options,
        });

        view.inputs.push(InputBinding {
            id: "studio-revision",
            value: self.revision.clone(),
            disabled: inputs_disabled,
            max_bytes: 40,
            action: Some(StudioInputAction::SetRevision {}),
        });

        view.buttons.push(ButtonBinding {
            id: "studio-submit",
            disabled: inputs_disabled,
            pressed: None,
            action: Some(StudioAction::SubmitBuild {}),
        });
        view.buttons.push(ButtonBinding {
            id: "studio-cancel",
            disabled: self.busy() || !self.is_active(),
            pressed: None,
            action: Some(StudioAction::CancelBuild {}),
        });
        view.buttons.push(ButtonBinding {
            id: "studio-preview",
            disabled: self.busy() || !self.has_artifact(),
            pressed: None,
            action: Some(StudioAction::OpenPreview {}),
        });

        view.set_visible("studio-cancel", self.is_active());
        view.set_visible("studio-preview", self.has_artifact());
        let expiry = self
            .build
            .as_ref()
            .and_then(|b| b.artifact.as_ref())
            .and_then(|a| a.expiry_label());
        view.set_visible("studio-preview-expiry", expiry.is_some());
        view.set_text(
            "studio-preview-expiry",
            expiry.unwrap_or_default(),
            Tone::Neutral,
        );

        let event_rows: Vec<TimelineRow<StudioAction>> = self
            .build
            .as_ref()
            .map(|build| {
                build
                    .events
                    .iter()
                    .map(|event| TimelineRow {
                        event_id: format!("event-{}", event.sequence),
                        badge: state_badge(&event.state),
                        time: TimeView {
                            label: format!("#{}", event.sequence),
                            exact: None,
                        },
                        summary: state_label(&event.state).into(),
                        details: Vec::new(),
                        related_action: None,
                        related_disabled: true,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let has_events = !event_rows.is_empty();
        view.timelines.push(TimelineBinding {
            id: "studio-events",
            rows: event_rows,
            empty_message: "No build progress yet.".into(),
        });
        view.set_visible("studio-events", has_events);

        view
    }
}

impl WasmModel for StudioModel {
    const ABI_VERSION: u32 = 19;
    type Input = InputFrame<StudioEvent>;
    type Output = ViewModel<StudioAction, StudioEffect, StudioCheckpoint>;
    type Error = FrameError;

    fn dispatch_frame(&mut self, input: Self::Input) -> Result<Self::Output, Self::Error> {
        input.validate_clock()?;
        let mut effects = Vec::new();
        let mut emit_checkpoint = false;

        match input.event {
            StudioEvent::Resume {} => {
                let request_id = self.next_request_id();
                self.in_flight_resume = Some(request_id.clone());
                self.status = "Connecting to Studio…".into();
                self.status_tone = Tone::Neutral;
                effects.push(StudioEffect::Resume { request_id });
            }
            StudioEvent::RestoreCheckpoint { checkpoint } => {
                if checkpoint.project.is_valid() {
                    if self.projects_loaded {
                        if self.build.is_none() && !self.busy() {
                            self.apply_checkpoint(checkpoint, &mut effects);
                        }
                    } else {
                        self.pending_checkpoint = Some(checkpoint);
                    }
                }
            }
            StudioEvent::Paired { request_id } => {
                if !is_valid_token(&request_id) {
                    return Err(FrameError::Limit);
                }
                if self.in_flight_resume.as_deref() == Some(request_id.as_str()) {
                    self.in_flight_resume = None;
                    self.connected = true;
                    let list_id = self.next_request_id();
                    self.in_flight_list = Some(list_id.clone());
                    effects.push(StudioEffect::ProjectList {
                        request_id: list_id,
                    });
                }
            }
            StudioEvent::PairFailed { request_id, .. } => {
                if !is_valid_token(&request_id) {
                    return Err(FrameError::Limit);
                }
                if self.in_flight_resume.as_deref() == Some(request_id.as_str()) {
                    self.in_flight_resume = None;
                    self.status = "Sign in to Forge IDE, then reopen Studio.".into();
                    self.status_tone = Tone::Error;
                }
            }
            StudioEvent::ProjectsListed {
                request_id,
                projects,
            } => {
                if !is_valid_token(&request_id) || projects.len() > MAX_PROJECTS {
                    return Err(FrameError::Limit);
                }
                if self.in_flight_list.as_deref() == Some(request_id.as_str()) {
                    self.in_flight_list = None;
                    self.projects_loaded = true;
                    let valid_projects: Vec<StudioProject> = projects
                        .into_iter()
                        .filter(StudioProject::is_valid)
                        .collect();
                    if valid_projects.is_empty() {
                        self.projects.clear();
                        self.profile.clear();
                        self.revision.clear();
                        self.status = "No Studio projects are available for this session.".into();
                        self.status_tone = Tone::Neutral;
                    } else {
                        self.projects = valid_projects;
                        self.selected_index = 0;
                        self.apply_selected_project_defaults();
                        self.status.clear();
                        self.status_tone = Tone::Neutral;
                        if let Some(checkpoint) = self.pending_checkpoint.take() {
                            self.apply_checkpoint(checkpoint, &mut effects);
                        }
                    }
                }
            }
            StudioEvent::SelectProject { value } => {
                if value.len() > 16 {
                    return Err(FrameError::Limit);
                }
                if !self.busy() && !self.is_active() {
                    if let Ok(index) = value.parse::<usize>() {
                        if index < self.projects.len() {
                            self.selected_index = index;
                            self.intent = None;
                            self.build = None;
                            self.in_flight_poll = None;
                            self.build_revision = self.build_revision.saturating_add(1);
                            self.status.clear();
                            self.status_tone = Tone::Neutral;
                            self.apply_selected_project_defaults();
                            emit_checkpoint = true;
                        }
                    }
                }
            }
            StudioEvent::SelectProfile { value } => {
                if value.len() > 64 {
                    return Err(FrameError::Limit);
                }
                if !self.busy() && !self.is_active() {
                    if self
                        .selected_project()
                        .is_some_and(|project| project.profiles.iter().any(|p| p == &value))
                    {
                        self.profile = value;
                        emit_checkpoint = true;
                    }
                }
            }
            StudioEvent::SetRevision { value } => {
                if value.len() > 40 {
                    return Err(FrameError::Limit);
                }
                if !self.busy() && !self.is_active() {
                    self.revision = value;
                }
            }
            StudioEvent::SubmitBuild { idempotency_key } => {
                if !is_name(&idempotency_key, 128) {
                    return Err(FrameError::Limit);
                }
                if !self.busy() && !self.is_active() {
                    if let Some(selected) = self.selected_project().cloned() {
                        if !is_revision(&self.revision) {
                            self.status = "Enter the full 40-character commit revision.".into();
                            self.status_tone = Tone::Warning;
                        } else if selected.profiles.iter().any(|p| p == &self.profile) {
                            let target = SubmitTarget {
                                project: selected.key(),
                                profile: self.profile.clone(),
                                revision: self.revision.clone(),
                            };
                            let existing_key = self
                                .intent
                                .as_ref()
                                .filter(|existing| existing.target == target)
                                .map(|existing| existing.key.clone());
                            let key = match existing_key {
                                Some(key) => key,
                                None => {
                                    self.intent = Some(SubmitIntent {
                                        target: target.clone(),
                                        key: idempotency_key.clone(),
                                    });
                                    idempotency_key
                                }
                            };
                            let request_id = self.next_request_id();
                            self.in_flight_action =
                                Some(InFlightAction::Submit(request_id.clone()));
                            emit_checkpoint = true;
                            effects.push(StudioEffect::BuildSubmit {
                                request_id,
                                project: target.project,
                                revision: target.revision,
                                profile: target.profile,
                                idempotency_key: key,
                            });
                        }
                    }
                }
            }
            StudioEvent::BuildSubmitted { request_id, build } => {
                if !is_valid_token(&request_id) || !build.is_valid() {
                    return Err(FrameError::Limit);
                }
                if matches!(&self.in_flight_action, Some(InFlightAction::Submit(id)) if id == &request_id)
                {
                    self.in_flight_action = None;
                    self.intent = None;
                    self.accept_build(build, &mut effects);
                    emit_checkpoint = true;
                }
            }
            StudioEvent::PollBuild { build_revision } => {
                if build_revision == self.build_revision && self.is_active() {
                    if self.busy() {
                        effects.push(StudioEffect::SchedulePoll {
                            build_revision: self.build_revision,
                        });
                    } else if let (Some(project), Some(build_id)) = (
                        self.selected_project().map(StudioProject::key),
                        self.build.as_ref().map(|build| build.build_id.clone()),
                    ) {
                        let request_id = self.next_request_id();
                        self.in_flight_poll = Some((request_id.clone(), self.build_revision));
                        effects.push(StudioEffect::BuildGet {
                            request_id,
                            project,
                            build_id,
                        });
                    }
                }
            }
            StudioEvent::BuildStatus { request_id, build } => {
                if !is_valid_token(&request_id) || !build.is_valid() {
                    return Err(FrameError::Limit);
                }
                let matched_rev = self
                    .in_flight_poll
                    .as_ref()
                    .filter(|(poll_id, _)| poll_id == &request_id)
                    .map(|(_, rev)| *rev);
                if let Some(requested_rev) = matched_rev {
                    self.in_flight_poll = None;
                    if requested_rev == self.build_revision {
                        self.accept_build(build, &mut effects);
                        emit_checkpoint = true;
                    }
                }
            }
            StudioEvent::CancelBuild {} => {
                if !self.busy() && self.is_active() {
                    if let (Some(project), Some(build_id)) = (
                        self.selected_project().map(StudioProject::key),
                        self.build.as_ref().map(|build| build.build_id.clone()),
                    ) {
                        self.in_flight_poll = None;
                        self.build_revision = self.build_revision.saturating_add(1);
                        let request_id = self.next_request_id();
                        self.in_flight_action = Some(InFlightAction::Cancel(request_id.clone()));
                        effects.push(StudioEffect::BuildCancel {
                            request_id,
                            project,
                            build_id,
                        });
                    }
                }
            }
            StudioEvent::BuildCancelled { request_id, build } => {
                if !is_valid_token(&request_id) || !build.is_valid() {
                    return Err(FrameError::Limit);
                }
                if matches!(&self.in_flight_action, Some(InFlightAction::Cancel(id)) if id == &request_id)
                {
                    self.in_flight_action = None;
                    self.accept_build(build, &mut effects);
                    emit_checkpoint = true;
                }
            }
            StudioEvent::OpenPreview {} => {
                if !self.busy() && self.has_artifact() {
                    if let (Some(project), Some(build_id)) = (
                        self.selected_project().map(StudioProject::key),
                        self.build.as_ref().map(|build| build.build_id.clone()),
                    ) {
                        let request_id = self.next_request_id();
                        self.in_flight_action = Some(InFlightAction::Artifact(request_id.clone()));
                        emit_checkpoint = true;
                        effects.push(StudioEffect::ArtifactGet {
                            request_id,
                            project,
                            build_id,
                        });
                    }
                }
            }
            StudioEvent::ArtifactOpened {
                request_id,
                artifact,
            } => {
                if !is_valid_token(&request_id) {
                    return Err(FrameError::Limit);
                }
                if matches!(&self.in_flight_action, Some(InFlightAction::Artifact(id)) if id == &request_id)
                {
                    self.in_flight_action = None;
                    if artifact.is_valid() && is_preview_url(&artifact.preview_url) {
                        if let Some(current) = self.build.as_mut().and_then(|b| b.artifact.as_mut())
                        {
                            if current.sha256 == artifact.sha256 {
                                current.preview_url.clone_from(&artifact.preview_url);
                            }
                        }
                        self.last_preview_url = Some(artifact.preview_url.clone());
                        emit_checkpoint = true;
                        effects.push(StudioEffect::Navigate {
                            url: artifact.preview_url,
                        });
                    } else {
                        self.status = "That project, build, or preview is unavailable.".into();
                        self.status_tone = Tone::Error;
                    }
                }
            }
            StudioEvent::GameFailed { request_id, code } => {
                if !is_valid_token(&request_id) || !is_name(&code, 64) {
                    return Err(FrameError::Limit);
                }
                let message = error_message_for_code(&code).to_owned();
                self.handle_request_failure(
                    &request_id,
                    message,
                    "Sign in to Forge IDE, then reopen Studio.",
                    &mut effects,
                );
            }
            StudioEvent::NetworkFailed {
                request_id,
                category,
            } => {
                if !is_valid_token(&request_id) {
                    return Err(FrameError::Limit);
                }
                let message = match category {
                    FailureKind::Cancelled => "Studio could not complete the request.".into(),
                    other => format!(
                        "Studio could not complete the request ({}).",
                        failure_label(other)
                    ),
                };
                self.handle_request_failure(
                    &request_id,
                    message,
                    "Sign in to Forge IDE, then reopen Studio.",
                    &mut effects,
                );
            }
        }

        let checkpoint = if emit_checkpoint {
            self.current_checkpoint()
        } else {
            None
        };
        Ok(ViewModel::new(self.render_view(), effects, checkpoint))
    }

    fn error_output(&self, message: String) -> Self::Output {
        ViewModel::with_error(self.render_view(), message)
    }
}
