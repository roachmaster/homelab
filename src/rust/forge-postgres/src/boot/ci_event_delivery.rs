//! Assembles publication event and observer ports from the configured CI event store.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use forge_ci_common::api::{create_jenkins_service, JenkinsEventsList, JenkinsService};
use forge_ci_common::config::JenkinsConfig;
use forge_ci_common::emitter::InProcessJenkinsEmitter;
use forge_ci_common::events::JenkinsEventEmit;
use forge_ci_common::store::JenkinsStorePort;
use forge_work::publication::durable_files::{effective_uid, read_private};
use forge_work::publication::jenkins_lifecycle::JenkinsEventEmitter;
use forge_work::publication::native_jenkins::SharedEventLookup;
use forge_work::publication::publication_config::PublicationConfig;
use forge_work::publication::trusted_delivery::{DeliveryConfig, JenkinsObserverPort};
use serde_json::Value;

use super::DatabaseSessionFactory;
use crate::ci_event_store::PgCiEventStore;
use crate::config::PgConfig;
use crate::worker_composition::passfile_password;

/// Adapts the in-process event service to publication's emitter port.
struct ServiceEmitter(InProcessJenkinsEmitter<JenkinsService>);

impl JenkinsEventEmitter for ServiceEmitter {
    fn emit(&mut self, event: &JenkinsEventEmit) -> Result<(), String> {
        self.0
            .emit(event, None)
            .map(|_| ())
            .map_err(|error| format!("{error:?}"))
    }
}

/// The emit, lookup, and drain ports for publication lifecycle events.
pub(crate) type CiEventPorts = (
    Box<dyn JenkinsEventEmitter>,
    Arc<SharedEventLookup>,
    String,
    Box<dyn JenkinsEventEmitter>,
);

pub(crate) fn compose_ci_events_with(
    config: &PublicationConfig,
    selected: &JenkinsConfig,
    sessions_override: Option<DatabaseSessionFactory>,
) -> Result<CiEventPorts, String> {
    let section = config
        .jenkins_events
        .as_ref()
        .expect("caller checks jenkins_events");
    if selected.owner != config.worker.owner {
        return Err("Jenkins events owner does not match publication owner".to_string());
    }
    if !selected.allowed_instances.contains_key(&section.instance) {
        return Err("Jenkins events instance is not allowed".to_string());
    }
    for alias in config.repositories.keys() {
        if !selected.allowed_projects.contains(alias) {
            return Err("Jenkins events project is not allowed".to_string());
        }
    }
    let delivery_path = config
        .jenkins_delivery_config
        .clone()
        .ok_or_else(|| "Jenkins delivery configuration is unavailable".to_string())?;
    let raw = read_private(&delivery_path, 65_536, Some(effective_uid()))?;
    let raw: Value =
        serde_json::from_slice(&raw).map_err(|_| "Invalid delivery configuration".to_string())?;
    let delivery = DeliveryConfig::parse(&raw).map_err(|error| error.to_string())?;
    for alias in config.repositories.keys() {
        if !selected.is_job_allowed(alias, &delivery.jenkins_job) {
            return Err("Jenkins events job is not allowed".to_string());
        }
    }
    let database = &section.database;
    if database.proxy.is_some() {
        return Err(
            "database.proxy is retired: Rust workers connect directly through forge-postgres"
                .to_string(),
        );
    }
    let host = database.host.to_string_lossy().into_owned();
    let password = database.passfile.as_deref().and_then(|path| {
        passfile_password(path, &host, database.port, &database.name, &database.user)
    });
    let pg = PgConfig {
        host,
        port: database.port,
        dbname: database.name.clone(),
        user: database.user.clone(),
        password,
        owner: config.worker.owner.clone(),
        connect_timeout: Duration::from_secs(4),
        statement_timeout: Duration::from_secs(10),
    };
    let store_config = selected.clone();
    let store_sessions = sessions_override.unwrap_or_else(|| DatabaseSessionFactory::new(pg));
    let store_factory: forge_ci_common::consumer::StoreFactory = Arc::new(move || {
        Box::new(PgCiEventStore::with_sessions(
            store_config.clone(),
            store_sessions.clone(),
        )) as Box<dyn JenkinsStorePort>
    });
    let build_service = || -> Result<JenkinsService, String> {
        create_jenkins_service(
            Some(selected.clone()),
            Arc::clone(&store_factory),
            None,
            &config.worker.worker_id,
            false,
        )
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Jenkins events configuration is unavailable".to_string())
    };
    let lookup_service = Arc::new(Mutex::new(build_service()?));
    let emitter = Box::new(ServiceEmitter(InProcessJenkinsEmitter::new(
        build_service()?
    )));
    let drain_emitter = Box::new(ServiceEmitter(InProcessJenkinsEmitter::new(
        build_service()?
    )));
    let event_lookup: Arc<SharedEventLookup> = Arc::new(
        move |project_alias: &str,
              job_name: &str,
              commit_sha: &str|
              -> Result<Vec<Value>, String> {
            let mut service = lookup_service
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let result = service
                .list_events(&JenkinsEventsList {
                    project_alias: project_alias.to_string(),
                    after_sequence: 0,
                    limit: 100,
                    job_name: Some(job_name.to_string()),
                    event_kind: None,
                    commit_sha: Some(commit_sha.to_string()),
                })
                .map_err(|error| error.to_string())?;
            Ok(result["events"].as_array().cloned().unwrap_or_default())
        },
    );
    Ok((
        emitter,
        event_lookup,
        section.instance.clone(),
        drain_emitter,
    ))
}

pub(crate) struct SharedCiObserver(pub(crate) Arc<Mutex<Box<dyn JenkinsObserverPort>>>);

impl JenkinsObserverPort for SharedCiObserver {
    fn find(
        &mut self,
        job: &str,
        expected: &Value,
    ) -> Result<
        Option<(String, Value)>,
        forge_work::publication::jenkins_observer::JenkinsObserverError,
    > {
        self.0
            .lock()
            .map_err(|_| {
                forge_work::publication::jenkins_observer::JenkinsObserverError::Unavailable(
                    "observer lock unavailable".into(),
                )
            })?
            .find(job, expected)
    }
    fn assert_scope(
        &mut self,
        job: &str,
        endpoint: &str,
        parameters: &[String],
    ) -> Result<(), forge_work::publication::jenkins_observer::JenkinsObserverError> {
        self.0
            .lock()
            .map_err(|_| {
                forge_work::publication::jenkins_observer::JenkinsObserverError::Unavailable(
                    "observer lock unavailable".into(),
                )
            })?
            .assert_scope(job, endpoint, parameters)
    }
}
