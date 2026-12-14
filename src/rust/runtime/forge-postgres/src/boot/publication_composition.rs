//! External delivery composition and shared publication configuration and Git ports.

#[path = "native_publication.rs"]
mod native_publication;
pub use native_publication::create_publication_worker;
#[cfg(test)]
pub(super) use native_publication::{
    create_publication_worker_with, supervisor, PublicationCompositionDeps,
};

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use forge_work::publication::artifact_source::{CallableGitExecutor, GitArtifactGitPort};
use forge_work::publication::publication_clients::{
    CommandExecutor, ProcessCommandExecutor, ProviderError,
};
use forge_work::publication::publication_config::PublicationConfig;
use forge_work::publication::trusted_delivery::DeliveryConfig;
use forge_work::publication::trusted_delivery_provider::{
    DeliveryProviderFactory, ExternalDeliveryWorker,
};

use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::external_delivery_adapter::PgExternalDeliveryStore;

type FactoryResult<T> = Result<T, String>;

fn executor() -> Box<dyn CommandExecutor> {
    Box::new(ProcessCommandExecutor::default())
}

pub(super) fn provider_string(error: ProviderError) -> String {
    match error {
        ProviderError::Publication(publication) => publication.to_string(),
        ProviderError::Other(message) => message,
        ProviderError::SourceArtifacts(error) => error.code,
    }
}

/// Execute a bounded git query through any universal process `IoClient` using
/// studio-grade `GitPolicy` and an explicit caller timeout bound.
pub fn git_bytes_timeout_with<P>(
    client: &P,
    repo: &Path,
    args: &[&str],
    timeout_seconds: f64,
) -> Result<Vec<u8>, String>
where
    P: forge_core::io_client::IoClient<
            Request = forge_clients::process::ProcessRequest,
            Response = forge_clients::process::ProcessResponse,
            Error = forge_clients::process::ProcessError,
        > + Clone,
{
    let secs = if timeout_seconds.is_finite() {
        timeout_seconds.max(0.1)
    } else {
        0.1
    };
    let git = forge_clients::git::GitClient::with_default_policy(client.clone());
    git.run_bytes_with_timeout(repo, args, Duration::from_secs_f64(secs))
        .map_err(|err| match err {
            forge_clients::git::GitError::Process(
                forge_clients::process::ProcessError::TimedOut { .. },
            ) => "git timed out".to_string(),
            forge_clients::git::GitError::NonZero { status, stderr, .. } => {
                format!("git exited with {status}: {stderr}")
            }
            other => other.to_string(),
        })
}

/// Execute a bounded git query through the core process facade using
/// studio-grade `GitPolicy` and an explicit caller timeout bound.
pub fn git_bytes_timeout_with_facade(
    facade: &forge_clients::boot::FacadeProvider,
    repo: &Path,
    args: &[&str],
    timeout_seconds: f64,
) -> Result<Vec<u8>, String> {
    let client = facade.process().map_err(|err| err.to_string())?;
    let shared = forge_clients::process::SharedProcessIo::new(Arc::clone(client.raw()));
    git_bytes_timeout_with(&shared, repo, args, timeout_seconds)
}

fn git_bytes_timeout(repo: &Path, args: &[&str], timeout_seconds: f64) -> Result<Vec<u8>, String> {
    git_bytes_timeout_with(
        &forge_clients::process::SystemProcessClient::new(forge_clients::process::Config::default()),
        repo,
        args,
        timeout_seconds,
    )
}

fn git_port() -> Arc<dyn GitArtifactGitPort + Send + Sync> {
    Arc::new(CallableGitExecutor {
        execute: |repo: &Path, args: &[&str], timeout: f64| git_bytes_timeout(repo, args, timeout),
    })
}

/// Read a publication JSON file and its referenced worker configuration.
pub fn load_publication_config(path: &Path) -> FactoryResult<PublicationConfig> {
    let raw =
        std::fs::read(path).map_err(|_| "Unable to load publication configuration".to_string())?;
    if raw.len() > 65_536 {
        return Err("Unable to load publication configuration".to_string());
    }
    let value: Value = serde_json::from_slice(&raw)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    let worker_path = value["worker_config"]
        .as_str()
        .ok_or_else(|| "Unable to load publication configuration".to_string())?;
    let worker_raw = std::fs::read_to_string(worker_path)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    let worker_value: Value = serde_json::from_str(&worker_raw)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    let mut worker = forge_work::worker::config::parse_config(&worker_value)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    worker.source_path = Some(PathBuf::from(worker_path));
    forge_work::publication::publication_config::parse_config(
        &value,
        &worker,
        Some(path.to_path_buf()),
    )
}

/// Compose the standalone external delivery daemon backed by `forge-ci-service`.
pub fn external_delivery_worker(
    config: DeliveryConfig,
    stop: Arc<AtomicBool>,
) -> Result<ExternalDeliveryWorker, String> {
    let pg = PgConfig {
        host: config.database["host"]
            .as_str()
            .ok_or("Missing reconciler host")?
            .into(),
        port: u16::try_from(
            config.database["port"]
                .as_u64()
                .ok_or("Missing reconciler port")?,
        )
        .map_err(|_| "Invalid port")?,
        dbname: config.database["name"]
            .as_str()
            .ok_or("Missing reconciler database")?
            .into(),
        user: config.database["user"]
            .as_str()
            .ok_or("Missing reconciler role")?
            .into(),
        password: None,
        owner: config.owner.clone(),
        connect_timeout: Duration::from_secs(4),
        statement_timeout: Duration::from_secs(10),
    };
    external_delivery_worker_with(
        config,
        stop,
        DatabaseSessionFactory::new(pg),
        executor,
        git_port(),
    )
}

/// Compose the standalone external delivery daemon with injected sessions and command/git ports.
pub fn external_delivery_worker_with<F>(
    config: DeliveryConfig,
    stop: Arc<AtomicBool>,
    sessions: DatabaseSessionFactory,
    make_executor: F,
    git_port: Arc<dyn GitArtifactGitPort + Send + Sync>,
) -> Result<ExternalDeliveryWorker, String>
where
    F: Fn() -> Box<dyn CommandExecutor>,
{
    let defects = crate::PgDefectDlqStore::with_transactions(
        config.owner.clone(),
        Arc::new(sessions.clone()),
    );
    let dao = PgExternalDeliveryStore::with_sessions(sessions.clone(), &config.owner)
        .map_err(|e| e.to_string())?;
    let worker_id = config.worker_id.clone();
    let owner = config.owner.clone();
    let mut delivery = DeliveryProviderFactory { config }
        .create(make_executor(), git_port)
        .map_err(|e| e.to_string())?;
    delivery.set_stage1_head_reader(move |project, correlation| {
        let correlation = uuid::Uuid::parse_str(correlation).map_err(|_| {
            forge_work::publication::trusted_delivery::DeliveryError::value(
                "Invalid admitted orchestration correlation",
            )
        })?;
        stage1_dispatch_head(&sessions, &owner, project, correlation).map_err(|_| {
            forge_work::publication::trusted_delivery::DeliveryError::Unavailable(
                "Stage-1 dispatch authority is unavailable".into(),
            )
        })
    });
    delivery.set_main_defect_check(move |project, branch| {
        defects
            .open_defect(project, branch)
            .map(|defect| {
                defect.is_some_and(|defect| {
                    defect.required_order
                        == forge_work::branch_guardian::VerificationOrder::RcExternalBrowserE2e
                })
            })
            .map_err(|_| {
                forge_work::publication::trusted_delivery::DeliveryError::Unavailable(
                    "Main quarantine ledger is unavailable".into(),
                )
            })
    });
    Ok(ExternalDeliveryWorker {
        dao: std::rc::Rc::new(std::cell::RefCell::new(Box::new(dao))),
        delivery,
        worker_id,
        stop,
    })
}

fn stage1_dispatch_head(
    sessions: &DatabaseSessionFactory,
    owner: &str,
    project: &str,
    correlation: uuid::Uuid,
) -> Result<Option<forge_ci_common::stage1_evidence::Stage1Head>, crate::error::AdapterError> {
    use crate::io_client::{execute_transaction, TransactionMode};
    use forge_ci_common::stage1_evidence::Stage1Head;

    execute_transaction(sessions, TransactionMode::Default, |tx| {
        tx.call_void(
            "SELECT pg_catalog.set_config('forge.kernel_owner', $1, true),
                    pg_catalog.set_config('forge.kernel_boundary', 'internal', true)",
            &[&owner],
        )?;
        let rows = tx.query_rows(
            "SELECT o.version, o.last_seq, fp.policy_digest,
                    fp.spec ->> 'policy_version' AS policy_version
               FROM forge_kernel.orchestrations o
               JOIN forge_kernel.orchestration_stage_policy_bindings binding
                 ON binding.correlation_id = o.correlation_id
                AND binding.root_policy_digest = o.policy_digest
                AND binding.policy_scope = 'stage1_feature_merge'
               JOIN forge_kernel.frozen_policies fp
                 ON fp.policy_digest = binding.policy_digest
                AND fp.policy_kind = binding.policy_scope
              WHERE o.owner_id = $1 AND o.project_alias = $2 AND o.correlation_id = $3",
            &[&owner, &project, &correlation],
        )?;
        rows.first()
            .map(|row| {
                Ok(Stage1Head {
                    policy_version: row.try_get("policy_version")?,
                    expected_version: row.try_get("version")?,
                    expected_last_seq: row.try_get("last_seq")?,
                    expected_policy_digest: row.try_get("policy_digest")?,
                })
            })
            .transpose()
    })
}

#[cfg(test)]
mod stage1_dispatch_tests {
    use super::*;
    use crate::pg_fixture::{pg16_available, DisposablePostgresCluster};
    use crate::{PgWorkStore, ReviewPolicy};
    use forge_work::work_actors::{Actor, ActorKind};
    use forge_work::work_config::{native_policy_matches, parse_work_config};
    use forge_work::work_requests::SubmitRequest;
    use forge_work::WorkAdmissionPort;
    use serde_json::json;

    #[test]
    fn reads_frozen_stage1_head_as_the_reconciler_after_production_admission() {
        if !pg16_available() {
            return;
        }
        let cluster = DisposablePostgresCluster::start().unwrap();
        let owner = "mission-control";
        let project = "homelab";
        cluster.enroll_kernel_principals(owner, project).unwrap();
        let sessions = |user: &str| {
            DatabaseSessionFactory::new(PgConfig {
                host: cluster.root.display().to_string(),
                user: user.into(),
                ..PgConfig::new(owner)
            })
        };
        let config = parse_work_config(&json!({
            "owner": owner,
            "allowed_projects": [project],
            "allowed_modes": ["plan", "implement", "review"],
            "profiles": {
                "codex-primary": {
                    "backend":"codex", "model":"gpt-5",
                    "resource_profile":"forge-coding-v10", "branch":"feature/codex"
                },
                "agy-primary": {
                    "backend":"antigravity", "model":"fixture",
                    "resource_profile":"forge-coding-v10", "branch":"feature/agy"
                }
            },
            "project_workflows": {
                "homelab": {"author_profile":"codex-primary", "reviewer_profile":"agy-primary"}
            },
            "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
        }))
        .unwrap();
        let snapshot = config
            .project_workflow(project)
            .unwrap()
            .snapshot(&config, &config.repair_policy, &native_policy_matches)
            .unwrap();
        let root_digest = snapshot["policy_digest"].as_str().unwrap().to_owned();
        let admitted = PgWorkStore::new(
            Arc::new(sessions("forge_agent")),
            owner,
            vec![project.into()],
            config.max_pending,
            ReviewPolicy::agent_defaults(),
        )
        .with_recipe_catalog(&config)
        .unwrap()
        .with_kernel_dual_write(true)
        .submit(&SubmitRequest {
            workflow_policy_id: None,
            delivery_admission: None,
            project_alias: project.into(),
            base_revision: "1".repeat(40),
            mode: "implement".into(),
            agent_profile: "codex-primary".into(),
            recipe_digest: config
                .resolve_recipe("codex-primary", "implement")
                .unwrap()
                .digest,
            prompt: "Verify admitted dispatch scope".into(),
            acceptance_criteria: "Read the Stage-1 pin and orchestration head".into(),
            idempotency_key: "stage1-dispatch-read".into(),
            auto_repair: false,
            workflow_policy_digest: Some(root_digest.clone()),
            workflow_snapshot: Some(snapshot),
            actor: Actor::new(ActorKind::Operator, "operator"),
            task_kind: "feature".into(),
            defect: None,
        })
        .unwrap();

        let reconciler = sessions("forge_coding_reconciler");
        let correlation = admitted.task.task_id;
        let stamp = stage1_dispatch_head(&reconciler, owner, project, correlation)
            .unwrap()
            .expect("admitted Stage-1 binding");
        assert_eq!(stamp.policy_version, "stage1-1");
        assert_eq!((stamp.expected_version, stamp.expected_last_seq), (1, 1));
        assert_ne!(stamp.expected_policy_digest, root_digest);
        assert_eq!(stamp.expected_policy_digest.len(), 64);
        assert!(
            stage1_dispatch_head(&reconciler, owner, "other-project", correlation)
                .unwrap()
                .is_none()
        );
        assert!(
            stage1_dispatch_head(&reconciler, "other-owner", project, correlation)
                .unwrap()
                .is_none()
        );
    }
}
