//! Admission through durable receipt. Phase scheduling, command execution, and
//! workspace measurement live in sibling modules.
use super::execution::{progress, BuildCommand};
use super::phases;
use crate::verifier::cargo_cache::{
    capture_sources, CacheLayout, CacheOutcome, CargoCacheConfig, NativeCargoCache,
};
use crate::verifier::cargo_session::CacheLease;
use crate::verifier::filesystem::{atomic_json, digest, directory, new_file, read_owned};
use crate::verifier::host_env::{HostEnv, NativeHostEnv};
use crate::verifier::host_locks as locks;
use crate::verifier::order2;
use crate::verifier::source::{check_clean, classify_prepare_failure, prepare, SourcePreparation};
use crate::verifier::{
    ActionRequest, Config, ExecutionRequest, ExecutionResult, Launcher, NativeProcess,
};
use forge_ci_common::native_policy::{
    native_coverage, native_phases_for_scope, native_policy_descriptor, native_stage_evidence,
};
use forge_ci_common::order2::Candidate;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use locks::LockWait;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

struct EnvStagePort<'a, E>(&'a E);

impl<E: HostEnv> IoClient for EnvStagePort<'_, E> {
    type Request = crate::verifier::stage::StageRequest;
    type Response = ();
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.0.emit_stage(request)
    }
}

pub struct VerificationHost<P = NativeProcess, E = NativeHostEnv> {
    pub(super) config: Config,
    pub(super) process: P,
    pub(super) env: E,
}
impl<P> VerificationHost<P, NativeHostEnv> {
    pub fn new(config: Config, process: P) -> Self {
        Self {
            config,
            process,
            env: NativeHostEnv,
        }
    }
}
impl<P, E> VerificationHost<P, E> {
    pub fn with_env(config: Config, process: P, env: E) -> Self {
        Self {
            config,
            process,
            env,
        }
    }
}
pub(super) fn strict<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Result<T, String> {
    let value = forge_ci_common::strict_json::strict_parse(raw).map_err(|_| "invalid_json")?;
    serde_json::from_value(value).map_err(|_| "invalid_closed_schema".into())
}
fn mark_cancelled(result: &mut Value, scope: &str) -> Result<(), String> {
    result["status"] = json!("failed");
    result["failure"] = json!("cancelled_or_timed_out");
    let evidence = native_stage_evidence(scope, &result["checks"], Some("cancelled_or_timed_out"))?;
    for (key, value) in evidence.as_object().ok_or("stage_evidence_invalid")? {
        result[key] = value.clone();
    }
    Ok(())
}

fn validate_pins<E: HostEnv>(config: &Config, env: &E) -> Result<(), String> {
    let root_uid = env.fs_root_uid();
    directory(env.opt_base_dir(), root_uid)?;
    let policy_path = env.resolve_opt_path(&config.policy_path)?;
    directory(policy_path.parent().ok_or("invalid_policy_path")?, root_uid)?;
    let child_path = env.resolve_opt_path(&config.child_path()?)?;
    env.verify_child_metadata(&child_path)?;
    let exe = env.current_exe()?;
    if digest(&read_owned(&exe, root_uid, 128 * 1024 * 1024)?) != config.verifier_sha256 {
        return Err("verifier_digest_mismatch".into());
    }
    if digest(&read_owned(&child_path, root_uid, 128 * 1024 * 1024)?) != config.child_sha256 {
        return Err("child_digest_mismatch".into());
    }
    let raw = read_owned(&policy_path, root_uid, 1024 * 1024)?;
    let actual: Value = strict(&raw)?;
    let expected = if config.policy_sha256 == forge_ci_common::native_policy::peer_policy_sha256() {
        forge_ci_common::native_policy::peer_policy_descriptor()
    } else {
        native_policy_descriptor()
    };
    if actual != expected
        || digest(&crate::verifier::filesystem::canonical(&actual)) != config.policy_sha256
    {
        return Err("native_policy_pin_mismatch".into());
    }
    Ok(())
}

impl<
        P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String>,
        E: HostEnv,
    > VerificationHost<P, E>
{
    /// Run one admitted action. This method has real root effects only after all
    /// fixed config, binary/policy and request identities have been validated.
    pub fn run(&self, action: &str, cancellation: Arc<AtomicBool>) -> Result<Value, String> {
        self.run_action(action, None, cancellation)
    }

    pub(super) fn run_order2(
        &self,
        candidate: &Candidate,
        cancellation: Arc<AtomicBool>,
    ) -> Result<Value, String> {
        self.run_action(&order2::action_id(candidate), Some(candidate), cancellation)
    }

    fn run_action(
        &self,
        action: &str,
        candidate: Option<&Candidate>,
        cancellation: Arc<AtomicBool>,
    ) -> Result<Value, String> {
        self.env.ensure_root_caller()?;
        if !crate::verifier::admission::canonical_uuid(action) {
            return Err("privileged_action_denied".into());
        }
        self.config.validate()?;
        validate_pins(&self.config, &self.env)?;
        let accounts = self
            .env
            .resolve_accounts(&self.config.build_user, &self.config.submitter_user)?;
        if accounts.build_uid == 0
            || accounts.submitter_uid == 0
            || accounts.build_uid == accounts.submitter_uid
            || accounts.build_gid == 0
            || accounts.build_gid == accounts.submitter_gid
            || accounts.build_group_name != "forge_ci"
        {
            return Err("nonisolated_build_account".into());
        }
        directory(&self.config.spool_root, accounts.fs_submitter_uid)?;
        directory(&self.config.results_root, accounts.fs_root_uid)?;
        directory(&self.config.work_root, accounts.fs_root_uid)?;
        let request_dir = self.config.spool_root.join(action);
        directory(&request_dir, accounts.fs_submitter_uid)?;
        let raw = read_owned(
            &request_dir.join("request.json"),
            accounts.fs_submitter_uid,
            65536,
        )?;
        let (request, stage1_stamp) = ActionRequest::admit_packet(&raw)?;
        request.validate(action, &self.config)?;
        if let Some(candidate) = candidate {
            order2::check_request(&request, candidate)?;
        }
        let bundle = read_owned(
            &request_dir.join("candidate.bundle"),
            accounts.fs_submitter_uid,
            128 * 1024 * 1024,
        )?;
        if digest(&bundle) != request.bundle_sha256 {
            return Err("candidate_bundle_changed".into());
        }
        let started = Instant::now();
        // Leave time for native cleanup before the bridge's 900-second limit.
        let timeout = if candidate.is_some() {
            self.config.timeout_seconds.min(840)
        } else {
            self.config.timeout_seconds
        };
        let deadline = started + Duration::from_secs(timeout);
        let _deadline_guard = crate::verifier::supervision::DeadlineGuard::start(
            deadline,
            cancellation.clone(),
            Some(request_dir.join("cancelled")),
        )?;
        let lock_wait = LockWait {
            deadline,
            cancellation: cancellation.clone(),
            cancel_file: Some(request_dir.join("cancelled")),
        };
        let _locks = self.env.acquire_run_locks(
            &self.env.fixed_uid_lock_path()?,
            &self.config.results_root,
            action,
            accounts.fs_root_uid,
            &lock_wait,
        )?;
        let result_path = self.config.results_root.join(format!("{action}.json"));
        let cache_config = CargoCacheConfig::parse(self.config.cargo_cache.as_ref())?;
        let cache_enabled = cache_config.enabled;
        let mut cache_unavailable = false;
        let mut cache_unavailable_reason = None;
        let cache_lease = if cache_enabled {
            match NativeCargoCache::new(cache_config)
                .and_then(|cache| CacheLease::open(cache, deadline, &cancellation))
                .and_then(|lease| {
                    lease.recover_pending()?;
                    Ok(lease)
                }) {
                Ok(lease) => Some(lease),
                Err(reason) => {
                    cache_unavailable = true;
                    cache_unavailable_reason = Some(reason);
                    None
                }
            }
        } else {
            None
        };
        if result_path.symlink_metadata().is_ok() {
            if cache_unavailable {
                return Err(format!(
                    "cache_replay_recovery_unavailable:{}",
                    cache_unavailable_reason.as_deref().unwrap_or("unknown")
                ));
            }
            let previous: Value = strict(&read_owned(
                &result_path,
                accounts.fs_root_uid,
                1024 * 1024,
            )?)?;
            if previous.get("request_sha256") != Some(&json!(digest(&raw))) {
                return Err("replay_intent_changed".into());
            }
            if candidate.is_some() && previous["policy_sha256"] != self.config.policy_sha256 {
                return Err("order2_replay_policy_changed".into());
            }
            return Ok(previous);
        }
        crate::verifier::supervision::capture_intent(
            &self.config.results_root,
            action,
            &raw,
            accounts.fs_root_uid,
            accounts.fs_submitter_gid,
        )?;
        crate::verifier::supervision::preserve_abandoned(
            &self.config.results_root,
            action,
            accounts.fs_root_uid,
        )?;
        self.quiesce(accounts.build_uid)?;
        let active = self.config.work_root.join("active");
        if active.symlink_metadata().is_ok() {
            directory(&active, accounts.fs_root_uid)?;
            crate::verifier::supervision::cleanup_recorded_temporary_in(
                &active,
                accounts.fs_build_uid,
                accounts.fs_root_uid,
                self.env.tmp_root(),
            )?;
            fs::remove_dir_all(&active).map_err(|_| "active_cleanup_failed")?
        }
        fs::create_dir(&active).map_err(|_| "active_create_failed")?;
        fs::set_permissions(&active, fs::Permissions::from_mode(0o711))
            .map_err(|_| "active_mode_failed")?;
        let log_path = self.config.results_root.join(format!("{action}.log"));
        let mut log = new_file(
            &log_path,
            accounts.fs_root_uid,
            accounts.fs_submitter_gid,
            0o640,
        )?;
        let mut channel = new_file(
            &self
                .config
                .results_root
                .join(format!("{action}.progress.jsonl")),
            accounts.fs_root_uid,
            accounts.fs_submitter_gid,
            0o640,
        )?;
        progress(
            &mut channel,
            &json!({"action_id":action,"gate_manifest_sha256":request.gate_manifest_sha256}),
        )?;
        let mut emitter = match crate::verifier::stage::StageEmitter::capture(
            &request,
            &self.config,
            EnvStagePort(&self.env),
        ) {
            Ok(emitter) => Some(emitter),
            Err(_) => {
                writeln!(log, "FORGE_STAGE_EMIT_DISABLED invalid_supervisor_identity")
                    .map_err(|_| "log_write_failed")?;
                None
            }
        };
        let cancelled = request_dir.join("cancelled");
        let mut checks = Vec::new();
        let mut stages = Vec::new();
        let mut failure = None;
        let mut sealed = None;
        let mut release_inputs = None;
        let mut workspace_lines = None;
        let mut source = None;
        let mut cache_key = None;
        let mut cache_restore = CacheOutcome {
            status: if cache_enabled {
                "unavailable"
            } else {
                "disabled"
            }
            .into(),
            reason: cache_unavailable_reason,
            ..CacheOutcome::default()
        };
        let mut cache_publish = CacheOutcome {
            status: if cache_enabled { "not_run" } else { "disabled" }.into(),
            ..CacheOutcome::default()
        };
        let mut publication = None;
        let execution = (|| -> Result<(), String> {
            let prepared = prepare(
                SourcePreparation {
                    config: &self.config,
                    request: &request,
                    active: &active,
                    bundle: &bundle,
                    accounts: &accounts,
                    deadline,
                    cancellation: cancellation.clone(),
                },
                &self.process,
                &self.env,
            );
            match prepared {
                Ok(prepared) => source = Some(prepared),
                Err(reason) => {
                    stages.push(json!({"name":"prepare_source","status":"failed","reason":classify_prepare_failure(&reason),"elapsed_ms":started.elapsed().as_millis()}));
                    return Err(
                        if reason == "main_ancestor_required" || reason == "cancelled" {
                            reason
                        } else {
                            classify_prepare_failure(&reason).to_string()
                        },
                    );
                }
            }
            stages.push(json!({"name":"prepare_source","status":"passed","elapsed_ms":started.elapsed().as_millis()}));
            let layout = source.as_ref().ok_or("source_missing")?;
            if let Some(lease) = &cache_lease {
                match crate::verifier::cargo_profile::compatibility(
                    &self.config,
                    &request,
                    layout,
                    &self.process,
                    deadline,
                    cancellation.clone(),
                ) {
                    Ok(key) => {
                        let cache_layout = CacheLayout {
                            source: layout.source.clone(),
                            target: layout.target.clone(),
                            package_targets: layout.package_targets.clone(),
                        };
                        let restore_started = Instant::now();
                        match lease.restore(
                            &key,
                            &cache_layout,
                            (accounts.fs_build_uid, accounts.fs_build_gid),
                            &cancellation,
                        ) {
                            Ok(outcome) => cache_restore = outcome,
                            Err(reason) => {
                                if reason == "restore_rollback_failed" {
                                    return Err("verification_unavailable".into());
                                }
                                cache_restore = CacheOutcome {
                                    status: "corrupt_fallback".into(),
                                    reason: Some("snapshot_rejected".into()),
                                    ..CacheOutcome::default()
                                };
                            }
                        }
                        cache_restore.elapsed_ms = restore_started
                            .elapsed()
                            .as_millis()
                            .try_into()
                            .unwrap_or(u64::MAX);
                        cache_key = Some(key);
                    }
                    Err(_) => {
                        cache_restore.reason = Some("compatibility_unavailable".into());
                    }
                }
            }
            if cancellation.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            failure = phases::run(
                &request.branch_scope,
                &mut checks,
                &mut stages,
                |index, phase, stages| {
                    let before = Instant::now();
                    if let Some(emitter) = emitter.as_mut() {
                        if let Some(code) = emitter.started(index, deadline) {
                            writeln!(log, "FORGE_STAGE_EMIT_FAILED stage_started {code}")
                                .map_err(|_| "log_write_failed")?;
                        }
                    }
                    progress(
                        &mut channel,
                        &json!({"action_id":action,"gate_manifest_sha256":request.gate_manifest_sha256,"index":index,"kind":"stage_started","rc":null,"elapsed_ms":null,"monotonic_ms":self.env.monotonic_ms()?}),
                    )?;
                    writeln!(log, "FORGE_FIXED_CHECK_START {index}")
                        .map_err(|_| "log_write_failed")?;
                    log.flush().map_err(|_| "log_write_failed")?;
                    let exit = match self.build_phase(
                        BuildCommand {
                            argv: phase.argv.clone(),
                            layout,
                            uid: accounts.build_uid,
                            gid: accounts.build_gid,
                            fs_root_uid: accounts.fs_root_uid,
                            fs_root_gid: accounts.fs_root_gid,
                            fs_build_uid: accounts.fs_build_uid,
                            active: &active,
                            index,
                            deadline,
                            cancellation: cancellation.clone(),
                            cancelled: &cancelled,
                            log: &log,
                        },
                        &phase.kind,
                        &log_path,
                    ) {
                        Ok(exit) => exit,
                        Err(reason) => {
                            let closed = match reason.as_str() {
                                "session_isolation_failed"
                                | "capability_proof_failed"
                                | "group_proof_failed"
                                | "privilege_proof_failed"
                                | "network_isolation_failed"
                                | "loopback_setup_failed"
                                | "supplementary_groups_failed"
                                | "group_drop_failed"
                                | "uid_drop_failed"
                                | "no_new_privileges_failed"
                                | "capabilities_not_cleared"
                                | "identity_drop_unproven"
                                | "parent_death_guard_failed"
                                | "supervisor_disappeared"
                                | "private_child_setup_failed"
                                | "private_child_exec_failed"
                                | "private_child_identity_mismatch"
                                | "child_digest_mismatch"
                                | "process_output_limit"
                                | "cancelled" => reason.as_str(),
                                _ => "process_unavailable",
                            };
                            stages.push(json!({"name":format!("check_{index}"),"label":phase.phase_id,"status":"not_run","reason":closed,"elapsed_ms":before.elapsed().as_millis()}));
                            return Err(if reason == "cancelled" {
                                reason
                            } else {
                                "verification_unavailable".into()
                            });
                        }
                    };
                    let code = exit.code;
                    progress(
                        &mut channel,
                        &json!({"action_id":action,"gate_manifest_sha256":request.gate_manifest_sha256,"index":index,"kind":"stage_completed","rc":code,"elapsed_ms":before.elapsed().as_millis(),"monotonic_ms":self.env.monotonic_ms()?}),
                    )?;
                    writeln!(log, "FORGE_FIXED_CHECK_END {index} rc={code}")
                        .map_err(|_| "log_write_failed")?;
                    if let Some(emitter) = emitter.as_mut() {
                        if let Some(code) = emitter.completed(index, code == 0, deadline) {
                            writeln!(log, "FORGE_STAGE_EMIT_FAILED stage_completed {code}")
                                .map_err(|_| "log_write_failed")?;
                        }
                    }
                    Ok(exit)
                },
            )?;
            if failure.is_none()
                && forge_ci_common::native_policy::requires_workspace_line_coverage(
                    &request.branch_scope,
                )?
            {
                let measurement = self.measure_workspace(
                    &request,
                    accounts.fs_submitter_gid,
                    BuildCommand {
                        argv: Vec::new(),
                        layout,
                        uid: accounts.build_uid,
                        gid: accounts.build_gid,
                        fs_root_uid: accounts.fs_root_uid,
                        fs_root_gid: accounts.fs_root_gid,
                        fs_build_uid: accounts.fs_build_uid,
                        active: &active,
                        index: 2000,
                        deadline,
                        cancellation: cancellation.clone(),
                        cancelled: &cancelled,
                        log: &log,
                    },
                );
                match measurement {
                    Ok(counts) => {
                        let passed = counts.qualifies(
                            action,
                            &request.candidate_commit,
                            &request.candidate_tree,
                        );
                        stages.push(json!({"name":"workspace_line_coverage","status":if passed {"passed"} else {"failed"}}));
                        workspace_lines = Some(counts);
                        if !passed {
                            failure = Some("workspace_line_coverage_threshold_unmet".into());
                        }
                    }
                    Err(reason) => {
                        writeln!(log, "FORGE_WORKSPACE_COVERAGE_UNAVAILABLE {reason}")
                            .map_err(|_| "log_write_failed")?;
                        stages
                            .push(json!({"name":"workspace_line_coverage","status":"unavailable"}));
                        return Err("verification_unavailable".into());
                    }
                }
            }
            let mut artifact_commands = Vec::new();
            let mut asset_path = None;
            if request.branch_scope == "main" && failure.is_none() {
                if !self.config.portal_artifact_export {
                    return Err("portal_artifact_export_required_on_main".into());
                }
                let built = crate::verifier::release_inputs::build(
                    self.config.policy_sha256
                        == forge_ci_common::native_policy::peer_policy_sha256(),
                    &self.config.toolchain,
                    &log_path,
                    &mut stages,
                    |index, argv| {
                        self.build_command(BuildCommand {
                            argv,
                            layout,
                            uid: accounts.build_uid,
                            gid: accounts.build_gid,
                            fs_root_uid: accounts.fs_root_uid,
                            fs_root_gid: accounts.fs_root_gid,
                            fs_build_uid: accounts.fs_build_uid,
                            active: &active,
                            index: 1000 + index,
                            deadline,
                            cancellation: cancellation.clone(),
                            cancelled: &cancelled,
                            log: &log,
                        })
                    },
                )?;
                asset_path = Some(built.assets);
                artifact_commands = built.portal_commands;
            }
            check_clean(
                &layout.source,
                &self.process,
                deadline,
                cancellation.clone(),
            )?;
            stages.push(json!({"name":"verify_source_clean","status":"passed"}));
            self.quiesce(accounts.build_uid)?;
            if let Some(assets) = asset_path {
                if cancelled.exists() {
                    cancellation.store(true, Ordering::SeqCst);
                }
                let profile = match &cache_key {
                    Some(key) => key.clone(),
                    None => crate::verifier::cargo_profile::compatibility(
                        &self.config,
                        &request,
                        layout,
                        &self.process,
                        deadline,
                        cancellation.clone(),
                    )?,
                };
                let (export, inputs) = crate::verifier::release_inputs::capture_for_policy(
                    crate::verifier::ArtifactSealRequest {
                        identity: &request.artifact_identity(&raw),
                        target: &layout.target,
                        assets: &assets,
                        commands: &artifact_commands,
                        build_uid: accounts.build_uid,
                        results: &self.config.results_root,
                        reader_group: accounts.fs_submitter_gid,
                        cancelled: &cancellation,
                    },
                    &layout.source,
                    &profile,
                    &self.config.policy_sha256,
                )?;
                release_inputs = Some(inputs);
                sealed = Some(export);
            }
            if failure.is_none() {
                if let (Some(lease), Some(key)) = (&cache_lease, &cache_key) {
                    if request.branch_scope == "detached" {
                        cache_publish.status = "skipped_detached".into();
                    } else {
                        let inventory = capture_sources(&layout.source, &layout.paths, 0)?;
                        let cache_layout = CacheLayout {
                            source: layout.source.clone(),
                            target: layout.target.clone(),
                            package_targets: layout.package_targets.clone(),
                        };
                        let publish_started = Instant::now();
                        match lease.stage(
                            key,
                            &cache_layout,
                            inventory,
                            accounts.fs_build_uid,
                            action,
                            &cancellation,
                        ) {
                            Ok((pending, outcome)) => {
                                publication = Some(pending);
                                cache_publish = outcome;
                            }
                            Err(reason) => {
                                cache_publish.status = if reason == "cache_capacity_exceeded" {
                                    "skipped_capacity"
                                } else {
                                    "skipped_unavailable"
                                }
                                .into();
                                cache_publish.reason = Some("snapshot_not_published".into());
                            }
                        }
                        cache_publish.elapsed_ms = publish_started
                            .elapsed()
                            .as_millis()
                            .try_into()
                            .unwrap_or(u64::MAX);
                    }
                }
            }
            Ok(())
        })();
        if let Err(reason) = execution {
            if failure.is_none() {
                failure = Some(
                    if reason == "cancelled" || cancellation.load(Ordering::SeqCst) {
                        "cancelled_or_timed_out".into()
                    } else {
                        reason
                    },
                )
            }
        }
        // Cleanup cannot be cancelled or borrow the expired execution deadline.
        // Its failure is recorded honestly; no cleanup or pass proof is invented.
        let cleanup = (|| -> Result<(), String> {
            self.quiesce(accounts.build_uid)?;
            crate::verifier::supervision::cleanup_recorded_temporary_in(
                &active,
                accounts.fs_build_uid,
                accounts.fs_root_uid,
                self.env.tmp_root(),
            )?;
            fs::remove_dir_all(&active).map_err(|_| "active_cleanup_failed")?;
            Ok(())
        })();
        let cleanup_confirmed = cleanup.is_ok();
        stages.push(
            json!({"name":"cleanup","status":if cleanup_confirmed {"passed"} else {"failed"}}),
        );
        if !cleanup_confirmed {
            failure = Some("cleanup_unconfirmed".into());
        }
        if cancellation.load(Ordering::SeqCst) || cancelled.exists() {
            failure = Some("cancelled_or_timed_out".into());
        }
        if failure.is_some() {
            if let Some(pending) = publication.take() {
                pending.abort()?;
                cache_publish.status = "rolled_back".into();
                cache_publish.bytes = 0;
                cache_publish.files = 0;
            }
        }
        log.sync_all().map_err(|_| "log_sync_failed")?;
        let checked = native_phases_for_scope(&request.branch_scope)?.len();
        let evidence =
            native_stage_evidence(&request.branch_scope, &json!(checks), failure.as_deref())?;
        let mut result = json!({"version":4,"action_id":action,"workflow_id":request.workflow_id,"candidate_commit":request.candidate_commit,"candidate_tree":request.candidate_tree,"expected_main":request.expected_main,"gate_manifest_sha256":request.gate_manifest_sha256,"verification_profile":request.verification_profile,"correlation_id":request.correlation_id,"branch_scope":request.branch_scope,"request_sha256":digest(&raw),"checks":checks,"stages":stages,"status":if failure.is_none()&&checks.len()==checked{"passed"}else{"failed"},"failure":failure,"cleanup_confirmed":cleanup_confirmed,"log_sha256":digest(&read_owned(&log_path,accounts.fs_root_uid,64*1024*1024)?),"elapsed_ms":started.elapsed().as_millis(),"coverage":native_coverage(&request.branch_scope)?,"cache":{"enabled":false,"provider":"null","restore_status":"disabled","publish_status":"disabled","compat_key":null}});
        if candidate.is_some()
            || self.config.policy_sha256 == forge_ci_common::native_policy::peer_policy_sha256()
        {
            result["policy_sha256"] = json!(self.config.policy_sha256);
        }
        if let Some(stamp) = stage1_stamp {
            result[forge_ci_common::stage1_evidence::STAGE1_STAMP_FIELD] = json!(stamp);
        }
        if let Some(counts) = workspace_lines {
            result["workspace_line_coverage"] = json!(counts);
        }
        if let Some(object) = evidence.as_object() {
            for (k, v) in object {
                result[k] = v.clone();
            }
        }
        if let Some(inventory) = release_inputs {
            result["release_build_inputs"] = inventory;
        }
        if let Some(export) = sealed {
            result["artifact_export"] =
                serde_json::to_value(export).map_err(|_| "artifact_receipt_encode_failed")?;
        }
        result["cache"] = json!({"enabled":cache_enabled,"provider":if cache_enabled {"native-rust-v1"} else {"null"},"project_alias":request.project_alias,"branch_scope":request.branch_scope,"compat_key":cache_key.as_ref().map(|key|&key.compat_key),"restore_status":cache_restore.status,"restore_fallback_reason":cache_restore.reason,"restore_elapsed_ms":cache_restore.elapsed_ms,"restored_bytes":cache_restore.bytes,"restored_files":cache_restore.files,"publish_status":cache_publish.status,"publish_elapsed_ms":cache_publish.elapsed_ms,"published_bytes":cache_publish.bytes,"published_files":cache_publish.files,"publish_reason":cache_publish.reason});
        if let Some(pending) = publication {
            if let Err(reason) = pending.finish(
                &result_path,
                &result,
                accounts.fs_submitter_gid,
                &cancellation,
                &cancelled,
            ) {
                // Other errors include an uncertain/conflicting protected
                // receipt and must not be overwritten with invented recovery.
                if reason != "cache_commit_cancelled" {
                    return Err(reason);
                }
                result["status"] = json!("failed");
                result["failure"] = json!("cancelled_or_timed_out");
                result["cache"]["publish_status"] = json!("rolled_back");
                result["cache"]["published_bytes"] = json!(0);
                result["cache"]["published_files"] = json!(0);
                let evidence = native_stage_evidence(
                    &request.branch_scope,
                    &result["checks"],
                    Some("cancelled_or_timed_out"),
                )?;
                for (key, value) in evidence.as_object().ok_or("stage_evidence_invalid")? {
                    result[key] = value.clone();
                }
                atomic_json(
                    &result_path,
                    &result,
                    accounts.fs_root_uid,
                    accounts.fs_submitter_gid,
                )?;
            }
        } else {
            if cancellation.load(Ordering::SeqCst) || cancelled.exists() {
                mark_cancelled(&mut result, &request.branch_scope)?;
            }
            atomic_json(
                &result_path,
                &result,
                accounts.fs_root_uid,
                accounts.fs_submitter_gid,
            )?;
            if cancellation.load(Ordering::SeqCst) || cancelled.exists() {
                mark_cancelled(&mut result, &request.branch_scope)?;
                atomic_json(
                    &result_path,
                    &result,
                    accounts.fs_root_uid,
                    accounts.fs_submitter_gid,
                )?;
            }
        }
        Ok(result)
    }
}

/// Describe is bounded and side-effect-free even from an uninstalled build.
/// Execution additionally binds the actual kernel executable path, never argv0.
pub fn public_main() -> Result<i32, String> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|v| {
            v.into_string()
                .map_err(|_| "invalid_launcher_arguments".to_string())
        })
        .collect::<Result<_, _>>()?;
    if args == ["--describe-peer-policy"] {
        println!(
            "{}",
            forge_ci_common::native_policy::peer_policy_descriptor()
        );
        return Ok(0);
    }
    if args == ["--describe-policy"] {
        println!("{}", native_policy_descriptor());
        return Ok(0);
    }
    let candidate = if args.first().is_some_and(|arg| arg == "--order2") {
        Some(order2::candidate_args(&args[1..])?)
    } else {
        None
    };
    if candidate.is_none()
        && (args.len() != 1 || !crate::verifier::admission::canonical_uuid(&args[0]))
    {
        return Err("expected_canonical_action_uuid".into());
    }
    let exe = std::env::current_exe().map_err(|_| "launcher_identity_unavailable")?;
    let launcher = Launcher::from_basename(&exe)?;
    if candidate.is_some() && launcher != Launcher::Native {
        return Err("order2_requires_native_launcher".into());
    }
    let expected = Path::new("/usr/local/libexec").join(match launcher {
        Launcher::General => "forge-ci-check",
        Launcher::Native => "forge-native-ci-check",
    });
    if exe != expected || std::env::args_os().next().as_deref() != Some(expected.as_os_str()) {
        return Err("unstaged_launcher_denied".into());
    }
    let config: Config = strict(&read_owned(launcher.config_path(), 0, 65536)?)?;
    let registry = forge_core::bootstrap::Registry::new()
        .register(crate::verifier::register(config)?)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?;
    let ((), factory) = registry.into_factories();
    let host = factory.create()?;
    let cancellation = Arc::new(AtomicBool::new(false));
    let flag = cancellation.clone();
    ctrlc::set_handler(move || {
        flag.store(true, Ordering::SeqCst);
    })
    .map_err(|_| "signal_handler_failed")?;
    if let Some(candidate) = candidate {
        let result = host.run_order2(&candidate, cancellation)?;
        return order2::write_receipt(candidate, &result, std::io::stdout().lock());
    }
    let result = host.run(&args[0], cancellation)?;
    println!(
        "{}",
        json!({"action_id":result["action_id"],"status":result["status"],"branch_scope":result["branch_scope"],"log_sha256":result["log_sha256"],"elapsed_ms":result["elapsed_ms"]})
    );
    Ok(if result["status"] == "passed" { 0 } else { 1 })
}
