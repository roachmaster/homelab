//! Defect notice consumption and lease recovery owned by the coding worker.

use forge_core::io_client::IoClient;
use forge_postgres::{worker_composition::pg_config_for, PgConfig, PgDefectDlqStore};
use forge_work::branch_guardian::dlq::{
    is_valid_agent, DefectAck, DefectConsumeOutcome, DefectConsumer, DefectRepairTask, DlqError,
};
use forge_work::publication::durable_files::{durable_json, effective_uid};
use forge_work::worker::{config::WorkerConfig, runner::StopFlag};
use serde_json::json;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};

pub(super) struct DefectLoop {
    database: PgConfig,
    scopes: Vec<(String, String)>,
    inbox: PathBuf,
}

// The PostgreSQL notice belongs to the relay. A committed claim prevents
// repeated delivery here, and expiry makes an interrupted claim recoverable.
struct RetainedNotice;
impl IoClient for RetainedNotice {
    type Request = DefectAck;
    type Response = ();
    type Error = DlqError;

    fn execute(&self, _: DefectAck) -> Result<(), DlqError> {
        Ok(())
    }
}

impl DefectLoop {
    pub(super) fn prepare(config: &WorkerConfig) -> Result<Option<Self>, String> {
        let scopes: std::collections::BTreeSet<_> = config
            .profiles
            .iter()
            .filter(|profile| {
                config.allow_implement
                    && profile.execution_enabled
                    && profile.modes.iter().any(|mode| mode == "implement")
            })
            .filter_map(|profile| profile.branch.strip_prefix("feature/"))
            .filter(|agent| is_valid_agent(agent))
            .flat_map(|agent| {
                config
                    .projects
                    .iter()
                    .map(move |(project, _)| (agent.to_owned(), project.clone()))
            })
            .collect();
        if scopes.is_empty() {
            return Ok(None);
        }
        let inbox = config.state_root.join("defect-repairs");
        if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(&inbox) {
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(format!("cannot create defect repair inbox: {error}"));
            }
        }
        let metadata = std::fs::symlink_metadata(&inbox).map_err(|error| error.to_string())?;
        if !metadata.is_dir()
            || metadata.uid() != effective_uid()
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err("defect repair inbox must be a private worker-owned directory".into());
        }
        Ok(Some(Self {
            database: pg_config_for(config, false),
            scopes: scopes.into_iter().collect(),
            inbox,
        }))
    }

    pub(super) fn spawn(self, stop: StopFlag) -> JoinHandle<()> {
        thread::spawn(move || {
            let store = PgDefectDlqStore::new(self.database);
            let consumers = self
                .scopes
                .iter()
                .map(|(agent, project)| {
                    DefectConsumer::new(agent, Some(project.clone()), 300, &store, RetainedNotice)
                        .map(|consumer| (agent, project, consumer))
                })
                .collect::<Result<Vec<_>, _>>();
            let Ok(consumers) = consumers else {
                eprintln!("forge-coding-worker: invalid defect consumer scope");
                stop.set();
                return;
            };
            while !stop.is_set() {
                for (agent, project, consumer) in &consumers {
                    if stop.is_set() {
                        break;
                    }
                    let notice = store.next_notice(project, agent, &consumer.subscribed_subjects());
                    match notice.and_then(|notice| {
                        notice
                            .map(|notice| consumer.consume(&notice.subject, &notice.payload))
                            .transpose()
                    }) {
                        Ok(Some(DefectConsumeOutcome::Claimed { task, .. })) => {
                            handoff(&self.inbox, task);
                        }
                        Ok(_) => (),
                        Err(error) => {
                            eprintln!("forge-coding-worker: defect notice: {}", error.code())
                        }
                    }
                    if !stop.is_set() {
                        // Authoritative scan also recovers work after outbox pruning.
                        match consumer.claim_next() {
                            Ok(Some(task)) => handoff(&self.inbox, task),
                            Ok(None) => (),
                            Err(error) => {
                                eprintln!("forge-coding-worker: defect scan: {}", error.code())
                            }
                        }
                    }
                }
                stop.wait_timeout(2.0);
            }
        })
    }
}

fn handoff(inbox: &Path, task: DefectRepairTask) {
    let path = inbox.join(format!("{}.json", task.defect_id));
    let packet = json!({
        "defect_id": task.defect_id,
        "lease_token": task.lease_token,
        "lease_expires_at_unix_ms": task.lease_expires_at_unix_ms,
        "project_alias": task.project_alias,
        "target_branch": task.target_branch,
        "source_branch": task.source_branch,
        "author_agent": task.author_agent,
        "assigned_agent": task.assigned_agent,
        "failed_tier": task.failed_tier.as_str(),
        "required_order": task.required_order.rank(),
        "culprit_oid": task.culprit_oid,
        "healthy_anchor_oid": task.healthy_anchor_oid,
        "healthy_tree_sha": task.healthy_tree_sha,
        "repro_target": task.repro_target,
        "failure_summary": task.failure_summary,
        "failure_artifact_sha256": task.failure_artifact_sha256,
        "repair_attempts": task.repair_attempts,
        "max_attempts": task.max_attempts,
    });
    if durable_json(&path, &packet, 0o600).is_err() {
        eprintln!("forge-coding-worker: defect repair inbox write failed");
    }
}
