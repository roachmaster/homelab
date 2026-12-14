//! Production Branch Guardian daemon (`forge-branch-guardian`).
//!
//! Consumes `FORGE_GUARDIANS` (`forge.guardian.{main,rc,release}.*`) from NATS
//! JetStream, persists turn state and outbox wakeups atomically via
//! `PgGuardianStore` (`forge_kernel.branch_anchors` / `branch_defects`),
//! executes ref mutations via `GitHubRefPort` using an edge-only GitHub token
//! Secret, and routes Order-3 verification (`rc` and `main` `QuarantinePrecheck`)
//! to `charts/forge-rc-smoke` through the runner front door. Order-2 verification
//! dispatches the exact main candidate to the CI service.

#[path = "branch_guardian/github_feature_merge.rs"]
mod github_feature_merge;
#[path = "branch_guardian/stage1.rs"]
mod stage1;

use forge_ci_common::order2::{Candidate, Outcome, Receipt, DESTINATION, KIND};
use forge_clients::jetstream::{
    AcknowledgeClient, Credentials, JetStreamSession, PullClient, PullRequest,
    GUARDIAN_PR_READY_CONSUMER, GUARDIAN_STREAM,
};
use forge_core::io_client::IoClient;
use forge_postgres::{PgConfig, PgGuardianStore, PgStage1EvidenceStore};
use forge_work::branch_guardian::dlq::Uuid;
use forge_work::branch_guardian::git_ref::{
    GitHubRefApiRequest, GitHubRefApiResponse, GitHubRefPort,
};
use forge_work::branch_guardian::suite_runner::{
    GuardianSuiteRunner, Order2VerifyRequest, RcSmokeDispatchConfig, RcSmokeJobOrder, SuiteOutcome,
    RC_SMOKE_RUN_DESTINATION, RC_SMOKE_RUN_KIND,
};
use forge_work::branch_guardian::{
    BranchGuardian, BranchGuardianConfig, BranchPublished, ExciseNotice, GuardianError,
};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const NATS_CRED_DIR: &str = "/run/forge-guardian-nats";
const UPDATE_REFS_MUTATION: &str =
    "mutation ForgeUpdateBranch($input:UpdateRefsInput!){updateRefs(input:$input){clientMutationId}}";

struct UreqGitHubRefApiClient {
    base_url: String,
    token: String,
    agent: ureq::Agent,
}

impl UreqGitHubRefApiClient {
    fn new(base_url: String, token: String) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            token,
            agent,
        }
    }

    fn get_json(&self, path: &str) -> Result<(u16, Value), String> {
        let url = format!("{}/{}", self.base_url, path.trim_start_matches('/'));
        let mut resp = self
            .agent
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "forge-branch-guardian/1")
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .map_err(|e| format!("github GET {path} failed: {e}"))?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|e| format!("github GET {path} read failed: {e}"))?;
        let parsed = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).map_err(|e| format!("invalid github JSON: {e}"))?
        };
        Ok((status, parsed))
    }

    fn post_json(&self, path: &str, payload: &Value) -> Result<(u16, Value), String> {
        self.send_json("POST", path, payload)
    }

    fn send_json(&self, method: &str, path: &str, payload: &Value) -> Result<(u16, Value), String> {
        let url = format!("{}/{}", self.base_url, path.trim_start_matches('/'));
        let raw = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        let request = match method {
            "POST" => self.agent.post(&url),
            "PUT" => self.agent.put(&url),
            _ => return Err("unsupported GitHub request method".into()),
        };
        let mut resp = request
            .header("Accept", "application/vnd.github+json")
            .header("Content-Type", "application/json")
            .header("User-Agent", "forge-branch-guardian/1")
            .header("Authorization", format!("Bearer {}", self.token))
            .send(raw.as_slice())
            .map_err(|e| format!("github {method} {path} failed: {e}"))?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|e| format!("github {method} {path} read failed: {e}"))?;
        let parsed = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).map_err(|e| format!("invalid github JSON: {e}"))?
        };
        Ok((status, parsed))
    }
}

impl IoClient for UreqGitHubRefApiClient {
    type Request = GitHubRefApiRequest;
    type Response = GitHubRefApiResponse;
    type Error = String;

    fn execute(&self, request: GitHubRefApiRequest) -> Result<GitHubRefApiResponse, String> {
        match request {
            GitHubRefApiRequest::GetRepository { repository } => {
                let (status, val) = self.get_json(&format!("repos/{repository}"))?;
                if status != 200 {
                    return Err(format!("GET repos/{repository} returned HTTP {status}"));
                }
                let full_name = val["full_name"]
                    .as_str()
                    .ok_or("missing repository full_name")?
                    .to_owned();
                let node_id = val["node_id"]
                    .as_str()
                    .ok_or("missing repository node_id")?
                    .to_owned();
                Ok(GitHubRefApiResponse::Repository { full_name, node_id })
            }
            GitHubRefApiRequest::GetRef {
                repository,
                ref_name,
            } => {
                let stripped = ref_name.trim_start_matches("refs/");
                let (status, val) =
                    self.get_json(&format!("repos/{repository}/git/ref/{stripped}"))?;
                if status == 404 {
                    return Ok(GitHubRefApiResponse::Ref(None));
                }
                if status != 200 {
                    return Err(format!("GET ref {ref_name} returned HTTP {status}"));
                }
                let sha = val
                    .pointer("/object/sha")
                    .and_then(Value::as_str)
                    .ok_or("missing ref object.sha")?
                    .to_ascii_lowercase();
                Ok(GitHubRefApiResponse::Ref(Some(sha)))
            }
            GitHubRefApiRequest::GetCommit { repository, oid } => {
                let (status, val) =
                    self.get_json(&format!("repos/{repository}/git/commits/{oid}"))?;
                if status != 200 {
                    return Err(format!("GET commit {oid} returned HTTP {status}"));
                }
                parse_commit_response(&val)
            }
            GitHubRefApiRequest::CreateCommit {
                repository,
                message,
                tree,
                parents,
            } => {
                let payload = json!({ "message": message, "tree": tree, "parents": parents });
                let (status, val) =
                    self.post_json(&format!("repos/{repository}/git/commits"), &payload)?;
                if status != 201 {
                    return Err(format!("POST git/commits returned HTTP {status}"));
                }
                parse_commit_response(&val)
            }
            GitHubRefApiRequest::CreateRef {
                repository,
                ref_name,
                oid,
            } => {
                let payload = json!({ "ref": ref_name, "sha": oid });
                let (status, val) =
                    self.post_json(&format!("repos/{repository}/git/refs"), &payload)?;
                if status != 201 {
                    return Err(format!("POST git/refs returned HTTP {status}"));
                }
                let created_ref = val["ref"].as_str().ok_or("missing ref")?.to_owned();
                let created_sha = val
                    .pointer("/object/sha")
                    .and_then(Value::as_str)
                    .ok_or("missing object.sha")?
                    .to_ascii_lowercase();
                Ok(GitHubRefApiResponse::RefCreated {
                    ref_name: created_ref,
                    oid: created_sha,
                })
            }
            GitHubRefApiRequest::CompareAndSwapRef {
                repository_id,
                ref_name,
                before_oid,
                after_oid,
                force,
                ..
            } => {
                let payload = json!({
                    "query": UPDATE_REFS_MUTATION,
                    "variables": {
                        "input": {
                            "clientMutationId": after_oid,
                            "repositoryId": repository_id,
                            "refUpdates": [{
                                "name": ref_name,
                                "beforeOid": before_oid,
                                "afterOid": after_oid,
                                "force": force
                            }]
                        }
                    }
                });
                let (status, val) = self.post_json("graphql", &payload)?;
                if status != 200 || !val["errors"].is_null() {
                    return Err(format!("GraphQL updateRefs rejected (HTTP {status})"));
                }
                let mutation_id = val
                    .pointer("/data/updateRefs/clientMutationId")
                    .and_then(Value::as_str)
                    .ok_or("missing clientMutationId")?
                    .to_owned();
                Ok(GitHubRefApiResponse::CasUpdated {
                    client_mutation_id: mutation_id,
                })
            }
        }
    }
}

fn parse_commit_response(val: &Value) -> Result<GitHubRefApiResponse, String> {
    let oid = val["sha"]
        .as_str()
        .ok_or("missing commit sha")?
        .to_ascii_lowercase();
    let tree = val
        .pointer("/tree/sha")
        .and_then(Value::as_str)
        .ok_or("missing commit tree.sha")?
        .to_ascii_lowercase();
    let parents = val["parents"]
        .as_array()
        .ok_or("missing commit parents")?
        .iter()
        .filter_map(|p| p["sha"].as_str().map(str::to_ascii_lowercase))
        .collect();
    Ok(GitHubRefApiResponse::Commit { oid, tree, parents })
}

struct HttpRcSmokeDispatchClient {
    dispatch_base_url: String,
    bearer_token: String,
    store: PgGuardianStore,
    agent: ureq::Agent,
}

impl HttpRcSmokeDispatchClient {
    fn new(dispatch_base_url: String, bearer_token: String, store: PgGuardianStore) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(960)))
            .build()
            .into();
        Self {
            dispatch_base_url: dispatch_base_url.trim_end_matches('/').to_owned(),
            bearer_token,
            store,
            agent,
        }
    }
}

impl IoClient for HttpRcSmokeDispatchClient {
    type Request = RcSmokeJobOrder;
    type Response = SuiteOutcome;
    type Error = GuardianError;

    fn execute(&self, order: RcSmokeJobOrder) -> Result<SuiteOutcome, GuardianError> {
        order.validate()?;
        let req_id = format!("guardian-rc-smoke-{}", Uuid::new_v4());
        let body = serde_json::to_vec(&json!({
            "kind": RC_SMOKE_RUN_KIND,
            "order": order,
        }))
        .map_err(|_| GuardianError::Contract)?;
        let url = format!("{}/forge/v1/dispatch", self.dispatch_base_url);
        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.bearer_token))
            .header("Content-Type", "application/json")
            .header("Forge-Envelope-Version", "1")
            .header("Forge-Contract-Version", "1")
            .header("Forge-Destination", RC_SMOKE_RUN_DESTINATION)
            .header("Forge-Request-Id", &req_id)
            .send(body.as_slice())
            .map_err(|_| GuardianError::Port)?;
        if resp.status().as_u16() != 200 {
            return Err(GuardianError::Port);
        }
        let raw = resp
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| GuardianError::Port)?;
        let parsed: Value = serde_json::from_slice(&raw).map_err(|_| GuardianError::Contract)?;
        let outcome_val = parsed
            .get("outcome")
            .cloned()
            .ok_or(GuardianError::Contract)?;
        let outcome: SuiteOutcome =
            serde_json::from_value(outcome_val).map_err(|_| GuardianError::Contract)?;
        match outcome {
            SuiteOutcome::Pass => Ok(SuiteOutcome::Pass),
            SuiteOutcome::Fail {
                repro_target,
                summary,
                artifact_sha256,
            } => {
                let report = serde_json::to_vec(&json!({
                    "repro_target": repro_target,
                    "summary": summary,
                    "runner_artifact_sha256": artifact_sha256,
                }))
                .map_err(|_| GuardianError::Contract)?;
                let stored_sha = self.store.store_artifact("application/json", &report)?;
                Ok(SuiteOutcome::Fail {
                    repro_target,
                    summary,
                    artifact_sha256: stored_sha,
                })
            }
        }
    }
}

struct HttpOrder2CiClient<StoreArtifact> {
    dispatch_url: String,
    bearer_token: String,
    store_artifact: StoreArtifact,
    agent: ureq::Agent,
}

impl<StoreArtifact> HttpOrder2CiClient<StoreArtifact> {
    fn new(dispatch_url: String, bearer_token: String, store_artifact: StoreArtifact) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(960)))
            .build()
            .into();
        Self {
            dispatch_url,
            bearer_token,
            store_artifact,
            agent,
        }
    }

    fn dispatch(&self, request: &Order2VerifyRequest) -> Result<SuiteOutcome, String> {
        let req_id = format!("guardian-order2-{}", Uuid::new_v4());
        let candidate = Candidate {
            oid: request.candidate.oid.clone(),
            tree: request.candidate.tree.clone(),
        };
        let body = json!({"kind": KIND, "candidate": candidate});
        let mut response = self
            .agent
            .post(&self.dispatch_url)
            .header("Authorization", format!("Bearer {}", self.bearer_token))
            .header("Content-Type", "application/json")
            .header("Forge-Envelope-Version", "1")
            .header("Forge-Contract-Version", "1")
            .header("Forge-Destination", DESTINATION)
            .header("Forge-Request-Id", &req_id)
            .send(body.to_string().as_bytes())
            .map_err(|_| "Order-2 CI dispatch failed".to_owned())?;
        if response.status().as_u16() != 200 {
            return Err(format!(
                "Order-2 CI returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let raw = response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_to_vec()
            .map_err(|_| "Order-2 CI response could not be read".to_owned())?;
        let parsed = forge_ci_common::strict_json::strict_parse(&raw)
            .map_err(|_| "Order-2 CI returned invalid JSON".to_owned())?;
        let receipt: Receipt = serde_json::from_value(parsed["payload"]["receipt"].clone())
            .map_err(|_| "Order-2 CI returned an invalid verdict".to_owned())?;
        if parsed["payload"]["kind"] != "order2_verified" || receipt.candidate != candidate {
            return Err("Order-2 CI returned a mismatched receipt".into());
        }
        Ok(match receipt.outcome {
            Outcome::Pass => SuiteOutcome::Pass,
            Outcome::Fail {
                repro_target,
                summary,
                artifact_sha256,
            } => SuiteOutcome::Fail {
                repro_target,
                summary,
                artifact_sha256,
            },
        })
    }
}

impl<StoreArtifact> IoClient for HttpOrder2CiClient<StoreArtifact>
where
    StoreArtifact: Fn(&str, &[u8]) -> Result<String, GuardianError>,
{
    type Request = Order2VerifyRequest;
    type Response = SuiteOutcome;
    type Error = GuardianError;

    fn execute(&self, request: Order2VerifyRequest) -> Result<SuiteOutcome, GuardianError> {
        let (repro_target, summary, artifact_sha256) = match self.dispatch(&request) {
            Ok(SuiteOutcome::Pass) => return Ok(SuiteOutcome::Pass),
            Ok(SuiteOutcome::Fail {
                repro_target,
                summary,
                artifact_sha256,
            }) if !repro_target.is_empty()
                && repro_target.len() <= 256
                && !summary.is_empty()
                && summary.len() <= 4096 =>
            {
                (repro_target, summary, Some(artifact_sha256))
            }
            outcome => (
                format!("order2:{}", request.candidate.oid),
                outcome
                    .err()
                    .unwrap_or_else(|| "Order-2 CI returned invalid failure details".into()),
                None,
            ),
        };
        let report = json!({
            "repro_target": repro_target,
            "summary": summary,
            "runner_artifact_sha256": artifact_sha256,
            "candidate_oid": request.candidate.oid,
            "candidate_tree": request.candidate.tree,
        });
        let stored_sha = (self.store_artifact)("application/json", report.to_string().as_bytes())?;
        Ok(SuiteOutcome::Fail {
            repro_target,
            summary,
            artifact_sha256: stored_sha,
        })
    }
}

fn read_secret(path: &Path) -> Result<String, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("unable to read secret `{}`: {e}", path.display()))?;
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err(format!("secret `{}` has invalid length", path.display()));
    }
    Ok(trimmed)
}

fn env_or(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn clear_ready(path: &Path) {
    let _ = fs::remove_file(path);
}

fn run() -> Result<(), String> {
    if env::var("FORGE_ROLE").as_deref() != Ok("branch-guardian") {
        return Err("FORGE_ROLE must be set to branch-guardian".into());
    }
    let owner = env_or("FORGE_GUARDIAN_OWNER", "mission-control");
    let repository = env_or("FORGE_GITHUB_REPOSITORY", "roachmaster/homelab");
    let project_alias = env_or("FORGE_PROJECT_ALIAS", "homelab");
    let github_api_url = env_or("FORGE_GITHUB_API_URL", "https://api.github.com");
    let nats_url = env_or(
        "FORGE_GUARDIAN_NATS_URL",
        "nats://forge-jetstream.cicd.svc.cluster.local:4222",
    );
    let ready_file = Path::new(&env_or(
        "FORGE_GUARDIAN_READY_FILE",
        "/run/forge-guardian-state/ready",
    ))
    .to_path_buf();
    let github_token_file = env::var("FORGE_GUARDIAN_GITHUB_TOKEN_FILE")
        .map_err(|_| "FORGE_GUARDIAN_GITHUB_TOKEN_FILE is required".to_owned())?;
    let dispatch_url = env::var("FORGE_DISPATCH_BASE_URL")
        .map_err(|_| "FORGE_DISPATCH_BASE_URL is required".to_owned())?;
    let dispatch_token_file = env::var("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE")
        .map_err(|_| "FORGE_GUARDIAN_DISPATCH_TOKEN_FILE is required".to_owned())?;
    let ci_dispatch_url = env::var("FORGE_CI_DISPATCH_URL")
        .map_err(|_| "FORGE_CI_DISPATCH_URL is required".to_owned())?;
    let ci_dispatch_token_file = env::var("FORGE_CI_DISPATCH_TOKEN_FILE")
        .map_err(|_| "FORGE_CI_DISPATCH_TOKEN_FILE is required".to_owned())?;
    let rc_source_path = env_or("FORGE_RC_SMOKE_SOURCE_PATH", "/var/lib/forge/rc-source");
    let rc_owner = env_or("FORGE_RC_SMOKE_OWNER", "rc-smoke-mission-control");
    let rc_binary = env::var("FORGE_RC_SMOKE_BINARY_PATH")
        .ok()
        .filter(|v| !v.trim().is_empty());

    let github_token = read_secret(Path::new(&github_token_file))?;
    let dispatch_token = read_secret(Path::new(&dispatch_token_file))?;
    let ci_dispatch_token = read_secret(Path::new(&ci_dispatch_token_file))?;
    let nats_user = read_secret(&Path::new(NATS_CRED_DIR).join("username"))?;
    let nats_pass = read_secret(&Path::new(NATS_CRED_DIR).join("password"))?;

    if env::args().any(|a| a == "--validate-config") {
        return Ok(());
    }

    clear_ready(&ready_file);
    let mut pg = PgConfig::new(&owner);
    pg.host = env_or("FORGE_PG_HOST", "/run/postgresql");
    pg.user = env_or("FORGE_PG_USER", "forge_coding_reconciler");
    let evidence = PgStage1EvidenceStore::new(pg.clone(), &project_alias);
    let store = PgGuardianStore::new(pg, &project_alias);
    let merge_api = UreqGitHubRefApiClient::new(github_api_url.clone(), github_token.clone());
    let merge_remote = github_feature_merge::GitHubFeatureMerge {
        api: &merge_api,
        repository: &repository,
    };

    let stopped = Arc::new(AtomicBool::new(false));
    let signal_stop = Arc::clone(&stopped);
    let main_thread = thread::current();
    ctrlc::set_handler(move || {
        signal_stop.store(true, Ordering::SeqCst);
        main_thread.unpark();
    })
    .map_err(|_| "failed to install branch-guardian shutdown handler".to_owned())?;

    let session = JetStreamSession::connect(
        &nats_url,
        Credentials {
            username: nats_user,
            password: nats_pass,
        },
        "_INBOX.FORGE.GUARDIAN",
    )
    .map_err(|e| e.to_string())?;

    fs::write(&ready_file, b"ready\n")
        .map_err(|e| format!("cannot write guardian readiness file: {e}"))?;

    let tiers = [
        (GUARDIAN_PR_READY_CONSUMER, BranchGuardianConfig::Main),
        ("main", BranchGuardianConfig::Main),
        ("rc", BranchGuardianConfig::Rc),
        ("release", BranchGuardianConfig::Release),
    ];

    let pull = PullClient(&session);
    while !stopped.load(Ordering::SeqCst) {
        let mut handled_any = false;
        for (consumer_name, tier_cfg) in tiers {
            let Ok(Some(msg)) = pull.execute(PullRequest {
                stream: GUARDIAN_STREAM,
                consumer: consumer_name.to_owned(),
                wait: Duration::from_millis(250),
            }) else {
                continue;
            };
            handled_any = true;
            let ack = AcknowledgeClient {
                session: &session,
                delivery: &msg,
            };
            let git_port = match GitHubRefPort::new(
                &repository,
                tier_cfg,
                UreqGitHubRefApiClient::new(github_api_url.clone(), github_token.clone()),
            ) {
                Ok(port) => port,
                Err(err) => {
                    eprintln!("forge-branch-guardian: git port error: {err:?}");
                    let _ = ack.retry_after(Duration::from_secs(5));
                    continue;
                }
            };
            let rc_cfg = match tier_cfg {
                BranchGuardianConfig::Main => RcSmokeDispatchConfig::for_main_precheck(
                    &rc_source_path,
                    &rc_owner,
                    rc_binary.clone(),
                ),
                _ => RcSmokeDispatchConfig::for_rc(&rc_source_path, &rc_owner, rc_binary.clone()),
            };
            let suite_runner = GuardianSuiteRunner::new(
                rc_cfg,
                HttpOrder2CiClient::new(
                    ci_dispatch_url.clone(),
                    ci_dispatch_token.clone(),
                    |media_type: &str, body: &[u8]| store.store_artifact(media_type, body),
                ),
                HttpRcSmokeDispatchClient::new(
                    dispatch_url.clone(),
                    dispatch_token.clone(),
                    store.clone(),
                ),
            );
            let guardian = BranchGuardian::new(
                &repository,
                &project_alias,
                tier_cfg,
                &git_port,
                &suite_runner,
                &store,
            );
            let outcome = if consumer_name == GUARDIAN_PR_READY_CONSUMER {
                stage1::handle(
                    &guardian,
                    &store,
                    &evidence,
                    &merge_remote,
                    msg.subject(),
                    msg.payload(),
                )
                .map_err(|err| format!("Stage 1 delivery failed: {err:?}"))
            } else {
                dispatch_guardian_message(&guardian, tier_cfg, msg.subject(), msg.payload())
            };
            match outcome {
                Ok(()) => {
                    let _ = ack.execute(());
                }
                Err(err) => {
                    eprintln!(
                        "forge-branch-guardian: tier={consumer_name} subject={} error={err}",
                        msg.subject()
                    );
                    let _ = ack.retry_after(Duration::from_secs(5));
                }
            }
        }
        if !handled_any {
            thread::park_timeout(Duration::from_millis(500));
        }
    }

    clear_ready(&ready_file);
    Ok(())
}

fn dispatch_guardian_message(
    guardian: &BranchGuardian<'_>,
    tier: BranchGuardianConfig,
    subject: &str,
    payload: &[u8],
) -> Result<(), String> {
    let val: Value =
        serde_json::from_slice(payload).map_err(|e| format!("invalid guardian JSON: {e}"))?;
    if tier == BranchGuardianConfig::Rc && subject == "forge.guardian.rc.promoted" {
        return Ok(());
    }
    if tier == BranchGuardianConfig::Main && subject == "forge.guardian.main.excise" {
        let notice = ExciseNotice {
            defect_id: val["defect_id"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or("missing defect_id")?,
            culprit_oid: val["culprit_oid"]
                .as_str()
                .ok_or("missing culprit_oid")?
                .to_owned(),
            rc_healthy_oid: val["rc_healthy_oid"]
                .as_str()
                .ok_or("missing rc_healthy_oid")?
                .to_owned(),
            rc_healthy_tree_sha: val["rc_healthy_tree_sha"]
                .as_str()
                .ok_or("missing rc_healthy_tree_sha")?
                .to_owned(),
            author_agent: val["author_agent"]
                .as_str()
                .ok_or("missing author_agent")?
                .to_owned(),
        };
        guardian
            .evaluate_excise(notice)
            .map(|_| ())
            .map_err(|e| format!("evaluate_excise failed: {e:?}"))
    } else {
        let event = BranchPublished {
            repository: val["repository"]
                .as_str()
                .ok_or("missing repository")?
                .to_owned(),
            ref_name: val["ref_name"]
                .as_str()
                .ok_or("missing ref_name")?
                .to_owned(),
            before_oid: val["before_oid"]
                .as_str()
                .ok_or("missing before_oid")?
                .to_owned(),
            after_oid: val["after_oid"]
                .as_str()
                .ok_or("missing after_oid")?
                .to_owned(),
        };
        guardian
            .evaluate(event)
            .map(|_| ())
            .map_err(|e| format!("evaluate failed: {e:?}"))
    }
}

fn main() -> ExitCode {
    if env::args().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: forge-branch-guardian [--validate-config]\n\
             Consumes FORGE_GUARDIANS (main/rc/release) and drives PgGuardianStore,\n\
             GitHubRefPort, and Order-3 forge-rc-smoke verification."
        );
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("forge-branch-guardian: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod order2_tests {
    use super::*;
    use forge_work::branch_guardian::Revision;
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn request() -> Order2VerifyRequest {
        Order2VerifyRequest {
            candidate: Revision {
                oid: "a".repeat(40),
                tree: "b".repeat(40),
            },
        }
    }

    #[test]
    fn dispatch_verdicts_and_errors_persist_only_failures() {
        let cases = [
            (Some((200, r#"{"status":"pass"}"#)), None),
            (
                Some((
                    200,
                    r#"{"status":"fail","repro_target":"embedded-e2e","summary":"suite failed","artifact_sha256":"report"}"#,
                )),
                Some("suite failed"),
            ),
            (
                Some((200, "incomplete JSON")),
                Some("Order-2 CI returned invalid JSON"),
            ),
            (
                Some((200, r#"{"status":"unknown"}"#)),
                Some("Order-2 CI returned an invalid verdict"),
            ),
            (
                Some((503, r#"{"status":"pass"}"#)),
                Some("Order-2 CI returned HTTP 503"),
            ),
            (None, Some("Order-2 CI dispatch failed")),
        ];
        for (reply, expected_failure) in cases {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!(
                "http://{}/forge/v1/dispatch",
                listener.local_addr().unwrap()
            );
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut headers = String::new();
                loop {
                    let read = reader.read_line(&mut headers).unwrap();
                    assert_ne!(read, 0, "unexpected end of request headers");
                    if read == 2 {
                        break;
                    }
                }
                let headers = headers.to_ascii_lowercase();
                assert!(headers.starts_with("post /forge/v1/dispatch "));
                assert!(headers.contains("\r\nauthorization: bearer configured-test-token\r\n"));
                assert!(headers.contains("\r\nforge-destination: guardian.order2.verify\r\n"));
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["candidate"]["oid"], request().candidate.oid);
                assert_eq!(body["candidate"]["tree"], request().candidate.tree);
                if let Some((status, body)) = reply {
                    let body = serde_json::from_str::<Value>(body).map_or_else(
                        |_| body.to_owned(),
                        |outcome| {
                            json!({"payload": {
                            "kind": "order2_verified",
                            "receipt": {"candidate": {
                                "oid": request().candidate.oid, "tree": request().candidate.tree,
                            }, "outcome": outcome},
                        }}).to_string()
                        },
                    );
                    write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            });
            let reports = RefCell::new(Vec::new());
            let digest = "d".repeat(64);
            let client = HttpOrder2CiClient::new(
                url,
                "configured-test-token".into(),
                |media: &str, report: &[u8]| {
                    assert_eq!(media, "application/json");
                    reports
                        .borrow_mut()
                        .push(serde_json::from_slice::<Value>(report).unwrap());
                    Ok(digest.clone())
                },
            );
            let outcome = client.execute(request()).unwrap();
            server.join().unwrap();
            match expected_failure {
                None => {
                    assert_eq!(outcome, SuiteOutcome::Pass);
                    assert!(reports.borrow().is_empty());
                }
                Some(expected) => {
                    let SuiteOutcome::Fail {
                        summary,
                        artifact_sha256,
                        ..
                    } = outcome
                    else {
                        panic!("expected failed suite");
                    };
                    assert_eq!(summary, expected);
                    assert_eq!(artifact_sha256, digest);
                    let reports = reports.borrow();
                    assert_eq!(reports.len(), 1);
                    assert_eq!(reports[0]["candidate_oid"], request().candidate.oid);
                    assert_eq!(reports[0]["summary"], expected);
                }
            }
        }
    }
}
