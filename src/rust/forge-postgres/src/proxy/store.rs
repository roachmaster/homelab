//! Authenticates callers, admits their requests, and dispatches prepared queries.

use super::config::{authenticate, token_hash};
use super::{Caller, OperationPlan, ProxyConfig, ProxyError};
use crate::boot::proxy_clients;
#[cfg(any(test, feature = "test-doubles"))]
use crate::io_client::ProxyRows;
use crate::io_client::{ProxyAudit, ProxyNotificationClient, ProxyQuery, ProxyQueryClient};
use forge_core::{bootstrap::PreparedGroup, io_client::IoClient, provider::Factory};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

pub struct ProxyFactory {
    config: ProxyConfig,
    query_client: Option<Arc<ProxyQueryClient>>,
}

impl ProxyFactory {
    pub fn new(config: ProxyConfig) -> Self {
        Self {
            config,
            query_client: None,
        }
    }
}

fn register_factory(factory: ProxyFactory) -> PreparedGroup<ProxyFactory> {
    PreparedGroup::new("forge.postgres.proxy", &["pg-proxy"], &[], factory)
        .expect("fixed proxy registrar")
}

pub fn register_proxy(config: ProxyConfig) -> PreparedGroup<ProxyFactory> {
    register_factory(ProxyFactory::new(config))
}

/// Registers a proxy with test-owned query execution for request handling.
#[cfg(any(test, feature = "test-doubles"))]
pub fn register_proxy_with(
    config: ProxyConfig,
    query_client: impl IoClient<Request = ProxyQuery, Response = ProxyRows, Error = ProxyError>
        + Send
        + Sync
        + 'static,
) -> PreparedGroup<ProxyFactory> {
    register_factory(ProxyFactory {
        config,
        query_client: Some(Arc::new(query_client)),
    })
}

impl Factory<Proxy> for ProxyFactory {
    type Error = ProxyError;

    fn create(&self) -> Result<Proxy, ProxyError> {
        Proxy::build(self.config.clone(), self.query_client.clone())
    }
}

/// A request authenticated against this proxy's configured caller credentials.
pub struct ProxyCommand {
    pub bearer: String,
    pub operation: String,
    pub args: Value,
}

pub struct Proxy {
    pub(crate) config: ProxyConfig,
    credentials: Vec<(Caller, [u8; 32])>,
    database: Arc<ProxyQueryClient>,
    notifications: Option<Arc<dyn ProxyNotificationClient>>,
    write: Mutex<()>,
    closed: AtomicBool,
    active: Mutex<usize>,
}

impl Proxy {
    pub fn connect(config: ProxyConfig) -> Result<Self, ProxyError> {
        ProxyFactory::new(config).create()
    }

    fn build(
        config: ProxyConfig,
        query_client: Option<Arc<ProxyQueryClient>>,
    ) -> Result<Self, ProxyError> {
        let mut credentials = Vec::new();
        for (caller, path) in &config.callers {
            let hash = token_hash(path)?;
            if credentials.iter().any(|(_, existing)| existing == &hash) {
                return Err(ProxyError::Config);
            }
            credentials.push((caller.clone(), hash));
        }
        let (database, notifications) = match query_client {
            Some(client) => (client, None),
            None => {
                let (queries, notifications) = proxy_clients(config.clone())?;
                (queries, Some(notifications))
            }
        };
        Ok(Self {
            config,
            credentials,
            database,
            notifications,
            write: Mutex::new(()),
            closed: AtomicBool::new(false),
            active: Mutex::new(0),
        })
    }

    pub fn authenticate(&self, bearer: &str) -> Result<&Caller, ProxyError> {
        authenticate(&self.credentials, bearer)
    }

    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
    }

    pub fn health(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
            && self.notifications().is_some_and(|client| client.health())
    }

    pub(super) fn notifications(&self) -> Option<&Arc<dyn ProxyNotificationClient>> {
        self.notifications.as_ref()
    }

    fn perform(&self, caller: &Caller, plan: OperationPlan) -> Result<Value, ProxyError> {
        let _write = if plan.write {
            Some(self.write.lock().map_err(|_| ProxyError::Closed)?)
        } else {
            None
        };
        let channel = plan
            .audit_operation
            .strip_prefix("notify.")
            .map(str::to_owned);
        let scalar = plan.scalar;
        let record = plan.sql.starts_with("SELECT jsonb_build_object");
        let audit = plan.write.then(|| ProxyAudit {
            actor: caller.actor.clone(),
            caller: caller.name.clone(),
            operation: plan.audit_operation,
            args: plan.audit_args,
        });
        let mut rows = self
            .database
            .execute(ProxyQuery {
                role: caller.role.clone(),
                owner: caller.owner.clone(),
                sql: plan.sql,
                params: plan.params,
                audit,
            })?
            .into_values();
        if let Some(channel) = channel {
            Ok(json!({"notified": channel}))
        } else if scalar {
            Ok(match rows.pop().unwrap_or(Value::Null) {
                Value::Object(map) => Value::Object(map),
                Value::Null => json!({}),
                value => json!({"value": value}),
            })
        } else if record {
            Ok(rows.pop().unwrap_or(json!({})))
        } else {
            Ok(json!({"rows": rows}))
        }
    }

    pub fn operation(
        &self,
        caller: &Caller,
        operation: &str,
        args: &Value,
    ) -> Result<Value, ProxyError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(ProxyError::Closed);
        }
        if !self
            .credentials
            .iter()
            .any(|(known, _)| std::ptr::eq(known, caller))
        {
            return Err(ProxyError::Forbidden);
        }
        let plan = OperationPlan::prepare(caller, operation, args)?;
        let mut active = self.active.lock().map_err(|_| ProxyError::Closed)?;
        if *active >= 24 {
            return Err(ProxyError::Busy);
        }
        *active += 1;
        drop(active);
        let result = self.perform(caller, plan);
        if let Ok(mut active) = self.active.lock() {
            *active -= 1;
        }
        result
    }
}

impl IoClient for Proxy {
    type Request = ProxyCommand;
    type Response = Value;
    type Error = ProxyError;

    fn execute(&self, request: Self::Request) -> Result<Value, ProxyError> {
        self.operation(
            self.authenticate(&request.bearer)?,
            &request.operation,
            &request.args,
        )
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.shutdown();
    }
}
