use crate::cli_argv::EXTENDED_WALL_BOUND_SECONDS;
use crate::cli_parser::CliParser;
use crate::error::WorkerError;
use crate::lease::Lease;
use crate::policy::{policy_document, POLICY_ID};
use crate::ports_runtime::GitRunner;
use crate::progress::{ProgressFailure, ProgressReader};
use crate::types::{CliOutcome, Invocation, StopProof};
use crate::workspace::WorkspaceLease;
use forge_clients::process::{
    EnvPolicy, ExitStatus, ProcessHandle, StreamEvent, StreamKind, StreamSpawnRequest,
};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use super::*;

/// Mutable run state shared by the pump, settled() and the finally
/// cleanup (the locals of work_executor.run).
struct RunState {
    process: Option<Box<dyn ProcessHandle>>,
    reaped: bool,
    spawn_attempted: bool,
    scope_settled: bool,
    credential_finalized: bool,
    progress: Option<ProgressReader>,
}

impl RunState {
    pub(super) fn new() -> RunState {
        RunState {
            process: None,
            reaped: false,
            spawn_attempted: false,
            scope_settled: false,
            credential_finalized: false,
            progress: None,
        }
    }
}

fn terminate_opt(process: &mut Option<Box<dyn ProcessHandle>>) -> bool {
    match process {
        None => true,
        Some(handle) => handle
            .terminate_and_reap(Duration::from_secs(2), Duration::from_secs(2))
            .unwrap_or(false),
    }
}

/// The run body's two failure channels: an execution error is
/// reported (transport) and re-raised; an OS/session failure
/// settles into the "could not be started or stopped" outcome.
enum BodyError {
    Execution(WorkerError),
    IoFailure,
}

impl From<WorkerError> for BodyError {
    fn from(error: WorkerError) -> Self {
        match error {
            WorkerError::Session(_) => BodyError::IoFailure,
            other => BodyError::Execution(other),
        }
    }
}

const BLOCKED_FAILURES: [&str; 3] = ["quota_blocked", "blocked_auth", "blocked_permission"];

impl CommandRunnerProvider {
    fn finalize_credential(
        &mut self,
        state: &mut RunState,
        invocation: &mut Invocation,
        safe: bool,
    ) -> bool {
        state.credential_finalized = true;
        if invocation.native_auth.is_none() {
            return true;
        }
        let cleaned = match &mut invocation.native_auth {
            Some(auth) => safe && auth.cleanup(),
            None => true,
        };
        if cleaned {
            return true;
        }
        let identity = invocation
            .native_auth
            .as_ref()
            .map(|auth| auth.identity.clone());
        if let Some(identity) = identity {
            let _ = self.retain_native_auth_cleanup(&invocation.scratch, &identity);
        }
        false
    }

    /// settled() in work_executor.run: confirm both lifetimes
    /// stopped, resolve copied native auth, remember the session
    /// on success, and stamp fresh_session from the conversation
    /// the run actually used.
    #[allow(clippy::too_many_arguments)]
    fn settle(
        &mut self,
        state: &mut RunState,
        invocation: &mut Invocation,
        workspace: &WorkspaceLease,
        stop: &StopFlag,
        conversation: &Option<String>,
        mut outcome: CliOutcome,
    ) -> CliOutcome {
        state.scope_settled = true;
        let launcher_stopped = if state.process.is_some() && state.reaped {
            true
        } else {
            terminate_opt(&mut state.process)
        };
        if !launcher_stopped || !outcome.stop_proof.scope_stopped {
            outcome.status = "needs_reconcile".to_string();
            outcome.text = String::new();
            outcome.summary =
                "Agent or launcher stop could not be verified; review is required.".to_string();
        }
        let scope_stopped = outcome.stop_proof.scope_stopped;
        if !self.finalize_credential(state, invocation, launcher_stopped && scope_stopped) {
            outcome.status = "needs_reconcile".to_string();
            outcome.text = String::new();
            outcome.summary =
                "Copied native authentication requires explicit reconciliation after scope stop."
                    .to_string();
        }
        if outcome.status == "awaiting_review" && !stop.is_set() {
            if let (Some(session), Some(conversation_id)) =
                (invocation.session.clone(), outcome.conversation_id.clone())
            {
                // Losing an optional cache hint cannot discard
                // completed work; failures are swallowed.
                let git: &mut dyn GitRunner = &mut *self.git;
                match invocation.backend.as_str() {
                    "antigravity" => {
                        if let Some(provider) = self.sessions.as_mut() {
                            let _ = provider.remember(&session, workspace, &conversation_id, git);
                        }
                    }
                    "codex" => {
                        if let Some(provider) = self.codex_sessions.as_mut() {
                            let _ = provider.remember(&session, workspace, &conversation_id, git);
                        }
                    }
                    _ => {}
                }
            }
        }
        outcome.fresh_session = conversation.is_none();
        outcome
    }

    pub(super) fn cancelled_outcome(&mut self, lease: &Lease) -> CliOutcome {
        let proof = self.supervisor.stop(&lease.unit_name).unwrap_or(StopProof {
            unit_name: lease.unit_name.clone(),
            scope_stopped: false,
            source: "unavailable".to_string(),
            checked_at: String::new(),
        });
        CliOutcome {
            status: "cancelled".to_string(),
            text: String::new(),
            conversation_id: None,
            usage: None,
            summary: "The assignment stopped before execution.".to_string(),
            stop_proof: proof,
            fresh_session: false,
            quota_diagnostic: None,
        }
    }

    /// Run one invocation to completion (work_executor.run).
    pub fn run(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
        mut callbacks: RunCallbacks,
        stop: &StopFlag,
        contexts: &InvocationContexts,
    ) -> Result<CliOutcome, WorkerError> {
        let progress_required = callbacks.report_progress.is_some();
        let mut invocation = self.invocation(lease, workspace, progress_required, contexts)?;
        let mut state = RunState::new();
        let mut conversation: Option<String> = invocation
            .session
            .as_ref()
            .and_then(|session| session.conversation_id.clone());
        let body = self.run_body(
            lease,
            workspace,
            &mut callbacks,
            stop,
            &mut invocation,
            &mut state,
            &mut conversation,
        );
        let result = match body {
            Ok(outcome) => Ok(outcome),
            Err(BodyError::Execution(error)) => {
                self.report_transport_failure(lease, &error);
                Err(error)
            }
            Err(BodyError::IoFailure) => {
                let proof = self.supervisor.stop(&lease.unit_name).unwrap_or(StopProof {
                    unit_name: lease.unit_name.clone(),
                    scope_stopped: false,
                    source: "unavailable".to_string(),
                    checked_at: String::new(),
                });
                let status = if proof.scope_stopped {
                    "failed"
                } else {
                    "needs_reconcile"
                };
                let outcome = CliOutcome {
                    status: status.to_string(),
                    text: String::new(),
                    conversation_id: None,
                    usage: None,
                    summary: "The approved agent process could not be started or stopped."
                        .to_string(),
                    stop_proof: proof,
                    fresh_session: false,
                    quota_diagnostic: None,
                };
                Ok(self.settle(
                    &mut state,
                    &mut invocation,
                    workspace,
                    stop,
                    &conversation,
                    outcome,
                ))
            }
        };
        // The finally block: stop an unsettled scope, reap the
        // launcher, close the progress reader, and resolve copied
        // native auth - its failure replaces any result.
        let mut final_proof: Option<StopProof> = None;
        let mut launcher_stopped = state.process.is_none() && !state.spawn_attempted;
        if state.process.is_some() && !state.scope_settled {
            final_proof = self.supervisor.stop(&lease.unit_name).ok();
        }
        if state.process.is_some() {
            if !state.reaped {
                launcher_stopped = terminate_opt(&mut state.process);
            } else {
                launcher_stopped = true;
            }
        }
        state.process = None;
        if let Some(progress) = &mut state.progress {
            progress.close();
        }
        if invocation.native_auth.is_some() {
            let mut auth_error: Option<WorkerError> = None;
            if !state.credential_finalized {
                let safe = launcher_stopped
                    && (!state.spawn_attempted
                        || final_proof
                            .as_ref()
                            .map(|proof| proof.scope_stopped)
                            .unwrap_or(false));
                if !self.finalize_credential(&mut state, &mut invocation, safe) {
                    auth_error = Some(needs_reconcile(
                        "Copied native authentication requires explicit reconciliation after scope stop.",
                    ));
                }
            }
            if let Some(auth) = &mut invocation.native_auth {
                auth.close();
            }
            if let Some(error) = auth_error {
                return Err(error);
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn run_body(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
        callbacks: &mut RunCallbacks,
        stop: &StopFlag,
        invocation: &mut Invocation,
        state: &mut RunState,
        conversation: &mut Option<String>,
    ) -> Result<CliOutcome, BodyError> {
        if let Some(callback) = callbacks.report_progress.take() {
            let reader = ProgressReader::new(invocation.scratch.join("progress"), callback)
                .map_err(|_| BodyError::IoFailure)?;
            state.progress = Some(reader);
        }
        if stop.is_set() {
            let outcome = self.cancelled_outcome(lease);
            return Ok(self.settle(state, invocation, workspace, stop, conversation, outcome));
        }
        if let Some(session) = invocation.session.clone() {
            let result = match invocation.backend.as_str() {
                "antigravity" => self
                    .sessions
                    .as_mut()
                    .map(|provider| provider.invalidate(&session)),
                "codex" => self
                    .codex_sessions
                    .as_mut()
                    .map(|provider| provider.invalidate(&session)),
                _ => None,
            };
            if let Some(result) = result {
                result.map_err(BodyError::from)?;
            }
        }
        if stop.is_set() {
            let outcome = self.cancelled_outcome(lease);
            return Ok(self.settle(state, invocation, workspace, stop, conversation, outcome));
        }
        let pre_resume_digest = if invocation.backend == "codex" && conversation.is_some() {
            Some(
                workspace
                    .digest(&mut *self.git)
                    .map_err(BodyError::Execution)?,
            )
        } else {
            None
        };
        let max_wall = policy_document(POLICY_ID)["max_wall_seconds"]
            .as_u64()
            .unwrap_or(1800);
        let started = self.clock.now();
        let mut deadline = started + Duration::from_secs(max_wall + 15);
        let outer_deadline =
            started + Duration::from_secs((EXTENDED_WALL_BOUND_SECONDS + 15) as u64);
        let mut next_hint = self.clock.now();
        let mut used_fallback = false;
        loop {
            let expected = if invocation.backend == "grok" && invocation.transport.is_none() {
                Some(lease.attempt_id.as_str())
            } else {
                conversation.as_deref()
            };
            let mut parser =
                CliParser::new(&invocation.backend, expected).map_err(BodyError::Execution)?;
            let mut errors: Vec<WorkerError> = Vec::new();
            let mut interrupted = false;
            state.reaped = false;
            let command = self
                .supervisor
                .argv(lease, invocation)
                .map_err(BodyError::from)?;
            state.spawn_attempted = true;
            let env_vars = BTreeMap::from([
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("LANG".to_string(), "C.UTF-8".to_string()),
            ]);
            let mut handle = match self.process_sessions.spawn(StreamSpawnRequest {
                argv: command,
                cwd: None,
                env: EnvPolicy::Cleared {
                    retain: Vec::new(),
                    set: env_vars,
                },
                piped_stdin: true,
                credentials: None,
            }) {
                Ok(handle) => handle,
                Err(_) => return Err(BodyError::IoFailure),
            };
            let (stdin_tx, stdin_rx) = std::sync::mpsc::channel::<std::io::Result<()>>();
            let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<Vec<u8>>();
            let mut chunk_tx = Some(chunk_tx);
            let mut stdin_handle = handle.take_stdin().expect("stdin piped");
            std::thread::spawn(move || {
                let mut result = Ok(());
                while let Ok(chunk) = chunk_rx.recv() {
                    result = stdin_handle
                        .write_all(&chunk)
                        .and_then(|_| stdin_handle.flush());
                    if result.is_err() {
                        break;
                    }
                }
                drop(stdin_handle);
                let _ = stdin_tx.send(result);
            });
            // The ACP transport's initialize frame is the child's
            // first input; every other run sends its staged payload
            // and closes stdin at once.
            if let Some(transport) = invocation.transport.as_mut() {
                let initial = transport.drain();
                if let Some(tx) = &chunk_tx {
                    let _ = tx.send(initial);
                }
            } else {
                if let Some(tx) = &chunk_tx {
                    let _ = tx.send(invocation.stdin.clone());
                }
                chunk_tx = None;
            }
            state.process = Some(handle);
            let mut stdin_done = false;
            let mut cleanup_deadline: Option<Instant> = None;
            let mut next_progress = self.clock.now();
            let mut reads = 2usize;
            while reads > 0 {
                if let Some(progress) = &mut state.progress {
                    if errors.is_empty() && !stop.is_set() && self.clock.now() >= next_progress {
                        match progress.poll() {
                            Ok(()) => {}
                            Err(ProgressFailure::Invalid) => errors.push(failed(
                                "Agent public progress reports were malformed or unavailable.",
                            )),
                            Err(ProgressFailure::Sink) => errors.push(needs_reconcile(
                                "Agent progress persistence is uncertain; review is required.",
                            )),
                        }
                        next_progress = self.clock.now() + Duration::from_secs(1);
                    }
                }
                if let Some(hint) = &mut callbacks.deadline_hint {
                    if self.clock.now() >= next_hint {
                        if let Some(remaining) = hint() {
                            if remaining > 0.0 {
                                let candidate =
                                    self.clock.now() + Duration::from_secs_f64(remaining + 15.0);
                                deadline = deadline.max(outer_deadline.min(candidate));
                            }
                        }
                        next_hint = self.clock.now() + Duration::from_secs(1);
                    }
                }
                if self.clock.now() >= deadline && errors.is_empty() {
                    errors.push(failed(
                        "Agent exceeded its declared wall-time resource bound.",
                    ));
                }
                if (stop.is_set() || !errors.is_empty()) && !interrupted {
                    interrupted = true;
                    let _ = self.supervisor.stop(&lease.unit_name);
                    cleanup_deadline = Some(self.clock.now() + Duration::from_secs(20));
                }
                if let Some(limit) = cleanup_deadline {
                    if self.clock.now() >= limit {
                        break;
                    }
                }
                if !stdin_done {
                    match stdin_rx.try_recv() {
                        Ok(Ok(())) => stdin_done = true,
                        Ok(Err(_)) => {
                            stdin_done = true;
                            errors.push(failed("Agent input could not be delivered."));
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            stdin_done = true;
                        }
                    }
                }
                let first = state
                    .process
                    .as_mut()
                    .and_then(|h| h.recv_timeout(Duration::from_millis(200)));
                if let Some(message) = first {
                    let mut batch = vec![message];
                    if let Some(handle) = state.process.as_mut() {
                        while let Some(extra) = handle.try_recv() {
                            batch.push(extra);
                        }
                    }
                    for (kind, event) in batch {
                        let stderr = matches!(kind, StreamKind::Stderr);
                        match event {
                            StreamEvent::Eof => {
                                reads = reads.saturating_sub(1);
                                if !stderr && errors.is_empty() && !interrupted {
                                    if let Some(transport) = invocation.transport.as_mut() {
                                        if transport.eof().is_err() {
                                            errors.push(failed(
                                                "The ACP turn ended without a complete bound result.",
                                            ));
                                        }
                                    }
                                }
                            }
                            StreamEvent::Chunk(data) => {
                                if errors.is_empty() {
                                    if let Some(activity) = &mut callbacks.report_activity {
                                        activity();
                                    }
                                    if let Some(transport) =
                                        invocation.transport.as_mut().filter(|_| !stderr)
                                    {
                                        match transport.feed(&data) {
                                            Ok(output) => {
                                                if !output.is_empty() {
                                                    if let Err(error) = parser.feed(&output, false)
                                                    {
                                                        self.report_transport_failure(
                                                            lease, &error,
                                                        );
                                                        errors.push(error);
                                                    }
                                                }
                                                if let Some(diagnostic) =
                                                    transport.quota_diagnostic.clone()
                                                {
                                                    parser.quota_diagnostic = Some(diagnostic);
                                                }
                                                let reply = transport.drain();
                                                if !reply.is_empty() {
                                                    if let Some(tx) = &chunk_tx {
                                                        let _ = tx.send(reply);
                                                    }
                                                } else if transport.complete {
                                                    chunk_tx = None;
                                                }
                                            }
                                            Err(_) => {
                                                let error = failed(
                                                    "The coding agent returned invalid ACP protocol output.",
                                                );
                                                self.report_transport_failure(lease, &error);
                                                errors.push(error);
                                            }
                                        }
                                    } else if let Err(error) = parser.feed(&data, stderr) {
                                        self.report_transport_failure(lease, &error);
                                        errors.push(error);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !interrupted && stop.is_set() {
                interrupted = true;
                let _ = self.supervisor.stop(&lease.unit_name);
            }
            // Bounded wait for the launcher (process.wait(15)).
            let wait_limit = self.clock.now() + Duration::from_secs(15);
            let mut returncode: Option<i32> = None;
            let map_code = |status: ExitStatus| match status {
                ExitStatus::Exited(code) => Some(code),
                ExitStatus::Signaled(_) => None,
            };
            loop {
                let status = state
                    .process
                    .as_mut()
                    .and_then(|handle| handle.try_wait().ok().flatten());
                match status {
                    Some(status) => {
                        returncode = map_code(status);
                        break;
                    }
                    None => {
                        if self.clock.now() >= wait_limit {
                            break;
                        }
                        self.clock.sleep(Duration::from_millis(50));
                    }
                }
            }
            if returncode.is_none() {
                state.reaped = terminate_opt(&mut state.process);
                returncode = state
                    .process
                    .as_mut()
                    .and_then(|handle| handle.try_wait().ok().flatten())
                    .and_then(map_code);
                errors.push(failed(
                    "The approved agent launcher did not exit within its bound.",
                ));
            }
            let proof = self
                .supervisor
                .stop(&lease.unit_name)
                .map_err(BodyError::from)?;
            if !state.reaped {
                state.reaped = terminate_opt(&mut state.process);
            }
            if let Some(progress) = &mut state.progress {
                if errors.is_empty() && !interrupted && !stop.is_set() {
                    match progress.poll() {
                        Ok(()) => {}
                        Err(ProgressFailure::Invalid) => errors.push(failed(
                            "Agent public progress reports were malformed or unavailable.",
                        )),
                        Err(ProgressFailure::Sink) => errors.push(needs_reconcile(
                            "Agent progress persistence is uncertain; review is required.",
                        )),
                    }
                }
            }
            if !errors.is_empty() {
                let (status, summary) = error_outcome(&errors[0]);
                let outcome = CliOutcome {
                    status: if !proof.scope_stopped {
                        "needs_reconcile".to_string()
                    } else {
                        status
                    },
                    text: String::new(),
                    conversation_id: parser.conversation_id.clone(),
                    usage: parser.usage.clone(),
                    summary,
                    stop_proof: proof,
                    fresh_session: false,
                    quota_diagnostic: None,
                };
                return Ok(self.settle(state, invocation, workspace, stop, conversation, outcome));
            }
            let outcome = parser
                .finish(
                    returncode.unwrap_or(-1),
                    proof.clone(),
                    interrupted || stop.is_set(),
                )
                .map_err(BodyError::Execution)?;
            let can_fallback = invocation.backend == "codex"
                && conversation.is_some()
                && !used_fallback
                && !stop.is_set()
                && !interrupted
                && errors.is_empty()
                && state.reaped
                && proof.scope_stopped
                && returncode.map(|code| code != 0).unwrap_or(false)
                && !BLOCKED_FAILURES.contains(&outcome.status.as_str())
                && !parser.has_blocked_diagnostic()
                && !parser.saw_work
                && !parser.complete
                && parser.response.is_empty()
                && self.clock.now() + Duration::from_secs(15) < deadline
                && crate::cli_argv::is_stale_codex_session(
                    &parser.error_messages,
                    &parser.stderr_tail,
                );
            if can_fallback {
                let unchanged = workspace
                    .digest(&mut *self.git)
                    .map(|digest| Some(digest) == pre_resume_digest)
                    .unwrap_or(false);
                if unchanged {
                    state.process = None;
                    state.reaped = false;
                    used_fallback = true;
                    let sandbox_mode = if invocation.external_sandbox {
                        "danger-full-access"
                    } else if invocation.implement {
                        "workspace-write"
                    } else {
                        "read-only"
                    };
                    let model = lease.recipe["model"].as_str().unwrap_or("");
                    let fresh = crate::cli_argv::codex_argv(
                        Path::new(&invocation.argv[0]),
                        model,
                        sandbox_mode,
                        None,
                        false,
                    )
                    .map_err(BodyError::Execution)?;
                    invocation.argv = fresh;
                    if let Some(session) = &mut invocation.session {
                        session.conversation_id = None;
                    }
                    *conversation = None;
                    if stop.is_set() {
                        let outcome = self.cancelled_outcome(lease);
                        return Ok(self.settle(
                            state,
                            invocation,
                            workspace,
                            stop,
                            conversation,
                            outcome,
                        ));
                    }
                    continue;
                }
            }
            if outcome.status == "awaiting_review" {
                if let Some(progress) = &state.progress {
                    if !progress.has_accepted() {
                        let outcome = CliOutcome {
                            status: "failed".to_string(),
                            text: String::new(),
                            conversation_id: parser.conversation_id.clone(),
                            usage: parser.usage.clone(),
                            summary: "Agent returned a result without a persisted public plan; submit a new attempt that reports its plan first.".to_string(),
                            stop_proof: proof,
                            fresh_session: false,
                            quota_diagnostic: None,
                        };
                        return Ok(self.settle(
                            state,
                            invocation,
                            workspace,
                            stop,
                            conversation,
                            outcome,
                        ));
                    }
                }
            }
            return Ok(self.settle(state, invocation, workspace, stop, conversation, outcome));
        }
    }
}

/// Split result text into UTF-8 boundary chunks of at most
/// `maximum` bytes (work_executor.utf8_chunks).
pub fn utf8_chunks(content: &str, maximum: usize) -> Result<Vec<String>, String> {
    let data = content.as_bytes();
    let mut chunks = Vec::new();
    let mut offset = 0usize;
    while offset < data.len() {
        let mut end = (offset + maximum).min(data.len());
        let mut value = None;
        while end > offset {
            match std::str::from_utf8(&data[offset..end]) {
                Ok(text) => {
                    value = Some(text.to_string());
                    break;
                }
                Err(_) => end -= 1,
            }
        }
        let value =
            value.ok_or_else(|| "UTF-8 chunk bound is smaller than one character".to_string())?;
        chunks.push(value);
        offset = end;
    }
    Ok(chunks)
}

impl crate::ports_runtime::RunnerPort for CommandRunnerProvider {
    fn prepare(&mut self) -> Result<(), WorkerError> {
        CommandRunnerProvider::prepare(self)
    }

    fn run(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
        callbacks: RunCallbacks,
        stop: &StopFlag,
        contexts: &InvocationContexts,
    ) -> Result<CliOutcome, WorkerError> {
        CommandRunnerProvider::run(self, lease, workspace, callbacks, stop, contexts)
    }
}
