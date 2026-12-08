use std::collections::BTreeMap;
use std::path::{Component, PathBuf};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::publication::ci_contract::{CiGateContractFactory, LEGACY_PROFILE};
use crate::publication::durable_files::{effective_uid, home_dir, read_private};
use crate::publication::jenkins_observer::JenkinsObserverError;
use crate::publication::publication_clients::CommandExecutor;

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryProject {
    pub repository: String,
    pub canonical_repo: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryConfig {
    pub owner: String,
    pub worker_id: String,
    pub database: Value,
    pub projects: BTreeMap<String, DeliveryProject>,
    pub state_root: PathBuf,
    pub spool_root: PathBuf,
    pub results_root: PathBuf,
    pub github_config_dir: PathBuf,
    pub jenkins_binary: PathBuf,
    pub jenkins_binary_sha256: String,
    pub jenkins_config: PathBuf,
    pub verifier: PathBuf,
    pub policy_path: Option<PathBuf>,
    pub policy_sha256: Option<String>,
    pub verifier_sha256: Option<String>,
    pub jenkins_job: String,
    pub verification_profile: String,
    /// The Jenkins instance alias this delivery client
    /// submits to, journaled at submit time (fix 3).
    pub jenkins_instance: Option<String>,
    /// Optional loopback `forge-ci-service` configuration replacing legacy Jenkins CLI.
    pub ci_service: Option<CiServiceConfig>,
}

fn is_identifier_64(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn absolute_path(value: &Value) -> Option<PathBuf> {
    let text = value.as_str()?;
    let path = PathBuf::from(text);
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    Some(path)
}

impl DeliveryConfig {
    pub fn parse(raw: &Value) -> DeliveryResult<Self> {
        let invalid = |message: &str| DeliveryError::value(message.to_string());
        let object = raw
            .as_object()
            .ok_or_else(|| invalid("Invalid delivery configuration fields"))?;
        let ci_service = match raw.get("ci_service") {
            None | Some(Value::Null) => None,
            Some(value) => Some(CiServiceConfig::parse(value)?),
        };
        let mut required = vec![
            "owner",
            "worker_id",
            "database",
            "projects",
            "state_root",
            "spool_root",
            "results_root",
            "github_config_dir",
            "verifier",
        ];
        let mut optional = vec![
            "jenkins_job",
            "verification_profile",
            "jenkins_instance",
            "policy_path",
            "policy_sha256",
            "verifier_sha256",
            "ci_service",
        ];
        if ci_service.is_none() {
            required.extend(["jenkins_binary", "jenkins_binary_sha256", "jenkins_config"]);
        } else {
            optional.extend(["jenkins_binary", "jenkins_binary_sha256", "jenkins_config"]);
        }
        if !required.iter().all(|key| object.contains_key(*key))
            || !object
                .keys()
                .all(|key| required.contains(&key.as_str()) || optional.contains(&key.as_str()))
        {
            return Err(invalid("Invalid delivery configuration fields"));
        }
        let owner = raw["owner"].as_str().unwrap_or_default();
        if owner.is_empty() || owner.len() > 128 {
            return Err(invalid("Invalid delivery owner"));
        }
        let worker_id = raw["worker_id"].as_str().unwrap_or_default();
        if !is_identifier_64(worker_id) {
            return Err(invalid("Invalid delivery worker"));
        }
        let database = &raw["database"];
        let database_keys: Vec<&str> = match database.as_object() {
            Some(map) => map.keys().map(String::as_str).collect(),
            None => return Err(invalid("Invalid delivery database scope")),
        };
        if database_keys.len() != 4
            || !["host", "port", "name", "user"]
                .iter()
                .all(|key| database_keys.contains(key))
            || database["host"].as_str() != Some("/var/run/postgresql")
            || database["port"].as_i64() != Some(5432)
            || database["name"].as_str() != Some("forge_agent")
            || database["user"].as_str() != Some("forge_coding_reconciler")
        {
            return Err(invalid("Invalid delivery database scope"));
        }
        let projects_raw = raw["projects"]
            .as_object()
            .ok_or_else(|| invalid("Invalid delivery projects"))?;
        if projects_raw.is_empty() || projects_raw.len() > 64 {
            return Err(invalid("Invalid delivery projects"));
        }
        let mut projects = BTreeMap::new();
        for (alias, value) in projects_raw {
            let repository = value["repository"].as_str().unwrap_or_default();
            let repository_valid = {
                let mut parts = repository.split('/');
                let owner_part = parts.next().unwrap_or_default();
                let name_part = parts.next().unwrap_or_default();
                parts.next().is_none()
                    && !owner_part.is_empty()
                    && !name_part.is_empty()
                    && repository.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'/')
                    })
            };
            let keys: Vec<&str> = match value.as_object() {
                Some(map) => map.keys().map(String::as_str).collect(),
                None => return Err(invalid("Invalid delivery repository")),
            };
            if !is_identifier_64(alias)
                || keys.len() != 2
                || !keys.contains(&"repository")
                || !keys.contains(&"canonical_repo")
                || !repository_valid
            {
                return Err(invalid("Invalid delivery repository"));
            }
            let canonical_repo = absolute_path(&value["canonical_repo"])
                .ok_or_else(|| invalid("Invalid canonical repository path"))?;
            projects.insert(
                alias.clone(),
                DeliveryProject {
                    repository: repository.to_string(),
                    canonical_repo,
                },
            );
        }
        let path_field = |key: &str| -> DeliveryResult<PathBuf> {
            absolute_path(&raw[key])
                .ok_or_else(|| invalid("Delivery paths must be explicit absolute paths"))
        };
        let jenkins_binary_sha256 = if ci_service.is_none()
            || raw
                .get("jenkins_binary_sha256")
                .is_some_and(|v| !v.is_null())
        {
            let text = raw["jenkins_binary_sha256"].as_str().unwrap_or_default();
            digest(text)?;
            text.to_string()
        } else {
            String::new()
        };
        let job = raw["jenkins_job"]
            .as_str()
            .unwrap_or("forge-exact-candidate");
        if job != "forge-exact-candidate" && job != "forge-native-candidate" {
            return Err(invalid("Invalid fixed Jenkins job"));
        }
        let instance = match raw.get("jenkins_instance") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let text = value.as_str().unwrap_or_default();
                if !is_identifier_64(text) {
                    return Err(invalid("Invalid delivery Jenkins instance alias"));
                }
                Some(text.to_string())
            }
        };
        let profile = CiGateContractFactory::new(
            raw["verification_profile"]
                .as_str()
                .unwrap_or(LEGACY_PROFILE),
        )
        .map(|factory| factory.create().profile)
        .map_err(DeliveryError::value)?;
        let native = profile == forge_ci_common::native_policy::NATIVE_PROFILE;
        let binding_keys = ["policy_path", "policy_sha256", "verifier_sha256"];
        if native != binding_keys.iter().all(|k| raw.get(*k).is_some())
            || (!native && binding_keys.iter().any(|k| raw.get(*k).is_some()))
        {
            return Err(invalid(
                "Native verifier requires an explicit policy and binary binding",
            ));
        }
        let policy_path = if native {
            Some(path_field("policy_path")?)
        } else {
            None
        };
        let policy_sha256 = if native {
            Some(digest(raw["policy_sha256"].as_str().unwrap_or_default())?)
        } else {
            None
        };
        let verifier_sha256 = if native {
            Some(digest(raw["verifier_sha256"].as_str().unwrap_or_default())?)
        } else {
            None
        };
        let jenkins_binary =
            if ci_service.is_none() || raw.get("jenkins_binary").is_some_and(|v| !v.is_null()) {
                path_field("jenkins_binary")?
            } else {
                PathBuf::new()
            };
        let jenkins_config =
            if ci_service.is_none() || raw.get("jenkins_config").is_some_and(|v| !v.is_null()) {
                path_field("jenkins_config")?
            } else {
                PathBuf::new()
            };
        Ok(DeliveryConfig {
            owner: owner.to_string(),
            worker_id: worker_id.to_string(),
            database: database.clone(),
            projects,
            state_root: path_field("state_root")?,
            spool_root: path_field("spool_root")?,
            results_root: path_field("results_root")?,
            github_config_dir: path_field("github_config_dir")?,
            jenkins_binary,
            jenkins_binary_sha256,
            jenkins_config,
            verifier: path_field("verifier")?,
            policy_path,
            policy_sha256,
            verifier_sha256,
            jenkins_job: job.to_string(),
            verification_profile: profile,
            jenkins_instance: instance,
            ci_service,
        })
    }
}

/// The read-only Jenkins observer port the delivery factory
/// accepts (Python requires find + assert_scope callables).
pub trait JenkinsObserverPort: Send {
    fn find(
        &mut self,
        job: &str,
        expected: &Value,
    ) -> Result<Option<(String, Value)>, JenkinsObserverError>;

    fn assert_scope(
        &mut self,
        job: &str,
        endpoint: &str,
        parameters: &[String],
    ) -> Result<(), JenkinsObserverError>;
}

impl<E, R, C> JenkinsObserverPort
    for crate::publication::jenkins_observer::JenkinsReadObserver<E, R, C>
where
    E: crate::publication::jenkins_observer::ObserverExecute + Send,
    R: crate::publication::jenkins_observer::ObserverReader + Send,
    C: crate::publication::jenkins_observer::ObserverClock + Send,
{
    fn find(
        &mut self,
        job: &str,
        expected: &Value,
    ) -> Result<Option<(String, Value)>, JenkinsObserverError> {
        crate::publication::jenkins_observer::JenkinsReadObserver::find(self, job, expected)
    }

    fn assert_scope(
        &mut self,
        job: &str,
        endpoint: &str,
        parameters: &[String],
    ) -> Result<(), JenkinsObserverError> {
        crate::publication::jenkins_observer::JenkinsReadObserver::assert_scope(
            self, job, endpoint, parameters,
        )
    }
}

/// Uses the real Rust IoClient CLI; no alternate Python
/// Jenkins transport.
pub struct ForgeJenkinsPort {
    pub config: DeliveryConfig,
    pub execute: Box<dyn CommandExecutor>,
    pub observer: Option<Box<dyn JenkinsObserverPort>>,
}

impl ForgeJenkinsPort {
    pub fn new(
        config: DeliveryConfig,
        execute: Box<dyn CommandExecutor>,
        observer: Option<Box<dyn JenkinsObserverPort>>,
    ) -> Self {
        ForgeJenkinsPort {
            config,
            execute,
            observer,
        }
    }

    pub fn call(
        &mut self,
        action: &str,
        arguments: &[String],
        structured: bool,
    ) -> DeliveryResult<Value> {
        let binary = &self.config.jenkins_binary;
        let pinned = format!(
            "{:x}",
            Sha256::digest(read_private(binary, 64 * 1024 * 1024, None)?)
        );
        if pinned != self.config.jenkins_binary_sha256 {
            return value_error("Pinned Jenkins executable changed");
        }
        let env = vec![
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            ("LANG".to_string(), "C.UTF-8".to_string()),
            ("HOME".to_string(), home_dir()),
        ];
        let mut argv = vec![
            binary.to_string_lossy().into_owned(),
            "--jenkins-config".to_string(),
            self.config.jenkins_config.to_string_lossy().into_owned(),
            format!("jenkins.{action}"),
        ];
        argv.extend(arguments.iter().cloned());
        let output = self.execute.execute(&argv, &env, None, None, 20.0)?;
        if output.len() > 1024 * 1024 {
            return value_error("Oversized Jenkins observation");
        }
        if structured {
            return serde_json::from_slice(&output)
                .map_err(|_| DeliveryError::value("Malformed Jenkins observation".to_string()));
        }
        let text = String::from_utf8(output)
            .map_err(|_| DeliveryError::value("Malformed Jenkins observation".to_string()))?;
        let mut result = Map::new();
        if text.is_empty() {
            return Ok(Value::Object(result));
        }
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty()
                && text.ends_with('\n')
                && line == text.split('\n').next_back().unwrap_or_default()
            {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return value_error("Malformed Jenkins observation");
            };
            if result.contains_key(key) {
                return value_error("Malformed Jenkins observation");
            }
            result.insert(key.to_string(), json!(value));
        }
        Ok(Value::Object(result))
    }

    pub fn find(&mut self, expected: &Value) -> DeliveryResult<Option<(String, Value)>> {
        if let Some(observer) = self.observer.as_mut() {
            return observer
                .find(&self.config.jenkins_job, expected)
                .map_err(|_| {
                    DeliveryError::Unavailable(
                        "Jenkins read-only history observation unavailable".to_string(),
                    )
                });
        }
        if let Some(ci_service) = &self.config.ci_service {
            return CiServiceClient::for_policy(
                ci_service.clone(),
                self.config.policy_sha256.as_deref(),
            )
            .find(&self.config.jenkins_job, expected);
        }
        let (queue, builds) = (|| -> DeliveryResult<(Value, Value)> {
            let queue = self.call("queue-list", &[], true)?;
            let builds = self.call(
                "recent-builds",
                &[self.config.jenkins_job.clone(), "50".to_string()],
                true,
            )?;
            Ok((queue, builds))
        })()
        .map_err(|error| match error {
            DeliveryError::Publication(_) | DeliveryError::Value(_) => {
                DeliveryError::Unavailable("Jenkins observation unavailable".to_string())
            }
            other => other,
        })?;
        let mut matches: Vec<(String, Value)> = Vec::new();
        for (kind, rows) in [
            (
                "build",
                builds["builds"].as_array().cloned().unwrap_or_default(),
            ),
            (
                "queue",
                queue["items"].as_array().cloned().unwrap_or_default(),
            ),
        ] {
            for item in rows {
                let params = &item["parameters"];
                if params["FORGE_ACTION_ID"] != expected["FORGE_ACTION_ID"] {
                    continue;
                }
                let expected_map = expected.as_object().cloned().unwrap_or_default();
                for (key, value) in &expected_map {
                    if &params[key] != value {
                        return value_error("Jenkins correlation intent changed");
                    }
                }
                if kind == "queue" && item["job"].as_str() != Some(self.config.jenkins_job.as_str())
                {
                    return value_error("Jenkins queue job changed");
                }
                matches.push((kind.to_string(), item));
            }
        }
        if matches.len() > 1 {
            // A queue entry can briefly retain the executable
            // that also appears in builds. That is one run,
            // not permission for a second run.
            let actual: Vec<&(String, Value)> =
                matches.iter().filter(|(kind, _)| kind == "build").collect();
            let queued: Vec<&(String, Value)> =
                matches.iter().filter(|(kind, _)| kind == "queue").collect();
            let consistent = actual.len() == 1
                && queued.iter().all(|(_, item)| {
                    let executable = &item["executable"];
                    !executable.is_null()
                        && executable["number"] == actual[0].1["number"]
                        && item["id"] == actual[0].1["queue_id"]
                });
            if !consistent {
                return Err(DeliveryError::Unavailable(
                    "Conflicting Jenkins runs require reconciliation".to_string(),
                ));
            }
            return Ok(Some(
                matches
                    .into_iter()
                    .find(|(kind, _)| kind == "build")
                    .unwrap(),
            ));
        }
        if let Some(found) = matches.into_iter().next() {
            return Ok(Some(found));
        }
        if queue["truncated"] == Value::Bool(true) || builds["truncated"] == Value::Bool(true) {
            return Err(DeliveryError::Unavailable(
                "The bounded Jenkins snapshot does not prove absence".to_string(),
            ));
        }
        Ok(None)
    }

    pub fn submit(&mut self, parameters: &Value) -> DeliveryResult<i64> {
        if let Some(ci_service) = &self.config.ci_service {
            return CiServiceClient::for_policy(
                ci_service.clone(),
                self.config.policy_sha256.as_deref(),
            )
            .submit(parameters);
        }
        let mut pairs: Vec<String> = parameters
            .as_object()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|(key, value)| format!("{}={}", key, value.as_str().unwrap_or_default()))
            .collect();
        pairs.sort();
        let mut arguments = vec![self.config.jenkins_job.clone()];
        arguments.extend(pairs);
        let result = self.call("build", &arguments, false)?;
        let keys: Vec<&str> = match result.as_object() {
            Some(map) => map.keys().map(String::as_str).collect(),
            None => return value_error("Invalid Jenkins queue receipt"),
        };
        if keys.len() != 3
            || !["acceptance", "queue_id", "completion"]
                .iter()
                .all(|key| keys.contains(key))
            || result["acceptance"].as_str() != Some("queued")
            || result["completion"].as_str() != Some("not_observed")
        {
            return value_error("Invalid Jenkins queue receipt");
        }
        let number: i64 = result["queue_id"]
            .as_str()
            .unwrap_or_default()
            .parse()
            .map_err(|_| DeliveryError::value("Invalid Jenkins queue ID".to_string()))?;
        if !(1..=i64::MAX).contains(&number) {
            return value_error("Invalid Jenkins queue ID");
        }
        Ok(number)
    }

    pub fn stop(&mut self, queue: Option<i64>, build: Option<i64>) -> DeliveryResult<Value> {
        if let Some(ci_service) = &self.config.ci_service {
            return CiServiceClient::for_policy(
                ci_service.clone(),
                self.config.policy_sha256.as_deref(),
            )
            .stop(queue, build);
        }
        if let Some(build) = build {
            return self.call(
                "stop-build",
                &[self.config.jenkins_job.clone(), build.to_string()],
                false,
            );
        }
        if let Some(queue) = queue {
            return self.call("cancel", &[queue.to_string()], false);
        }
        Ok(Value::Null)
    }

    pub fn queue_cancelled_without_build(&mut self, queue_text: &str) -> DeliveryResult<bool> {
        if let Some(ci_service) = &self.config.ci_service {
            let queue_id = queue_text.parse::<i64>().map_err(|_| {
                DeliveryError::value("Invalid forge-ci-service queue ID".to_string())
            })?;
            return CiServiceClient::for_policy(
                ci_service.clone(),
                self.config.policy_sha256.as_deref(),
            )
            .queue_cancelled_without_build(queue_id);
        }
        let observation = self.call("queue", &[queue_text.to_string()], false)?;
        Ok(observation["queue_id"].as_str() == Some(queue_text)
            && observation["cancelled"].as_str() == Some("true")
            && observation["build_number"].as_str() == Some("not_reported"))
    }
}

/// The process effective uid, for composition code that
/// needs the delivery owner (Python: os.geteuid()).
pub fn owner_uid() -> u32 {
    effective_uid()
}

/// Native executables have a separate bounded limit from legacy script sources.
pub fn verifier_maximum(profile: &str) -> usize {
    if profile == forge_ci_common::native_policy::NATIVE_PROFILE {
        64 * 1024 * 1024
    } else {
        1024 * 1024
    }
}
