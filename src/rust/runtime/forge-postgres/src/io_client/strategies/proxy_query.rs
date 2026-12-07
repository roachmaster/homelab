//! Native execution of admitted, owner-scoped proxy queries.

use crate::io_client::{ProxyNotice, ProxyNotificationClient};
use crate::io_client::{ProxyQuery, ProxyRows};
use crate::proxy::{ProxyConfig, ProxyError};
use forge_core::io_client::IoClient;
use futures_util::TryStreamExt;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio_postgres::types::ToSql;

pub(crate) struct PgProxyDatabase {
    config: ProxyConfig,
    passwords: BTreeMap<String, String>,
    runtime: tokio::runtime::Runtime,
}

impl PgProxyDatabase {
    pub(crate) fn new(
        config: ProxyConfig,
        passwords: BTreeMap<String, String>,
    ) -> Result<Self, ProxyError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| ProxyError::Config)?;
        Ok(Self {
            config,
            passwords,
            runtime,
        })
    }

    fn pg_config(&self, role: &str) -> tokio_postgres::Config {
        let mut config = tokio_postgres::Config::new();
        config
            .host(&self.config.host)
            .port(self.config.port)
            .dbname(&self.config.dbname)
            .user(role)
            .application_name("forge-pg-proxy")
            .connect_timeout(Duration::from_secs(5));
        if let Some(password) = self.passwords.get(role) {
            config.password(password);
        }
        config
    }

    async fn connection(
        &self,
        role: &str,
    ) -> Result<
        (
            tokio_postgres::Client,
            tokio::task::JoinHandle<Result<(), tokio_postgres::Error>>,
        ),
        ProxyError,
    > {
        let (client, connection) = super::open(&self.pg_config(role))
            .await
            .map_err(|_| ProxyError::Database)?;
        let driver = self.runtime.spawn(connection);
        if super::schema_check::check(&client, role).await.is_err() {
            driver.abort();
            let _ = driver.await;
            return Err(ProxyError::Database);
        }
        Ok((client, driver))
    }
}

impl ProxyNotificationClient for PgProxyDatabase {
    fn health(&self) -> bool {
        self.runtime.block_on(async {
            let Ok((client, driver)) = self.connection("forge_pg_proxy").await else {
                return false;
            };
            let ok = tokio::time::timeout(Duration::from_secs(5), client.simple_query("SELECT 1"))
                .await
                .is_ok_and(|result| result.is_ok());
            drop(client);
            driver.abort();
            let _ = driver.await;
            ok
        })
    }
    fn listen(
        &self,
        channel: &str,
        stop: &AtomicBool,
        notice: &(dyn Fn(ProxyNotice) + Send + Sync),
        ready: &(dyn Fn(bool) + Send + Sync),
    ) {
        super::proxy_notifications::listen(
            &self.runtime,
            &self.pg_config("forge_pg_proxy"),
            channel,
            stop,
            notice,
            ready,
        );
    }
}

impl IoClient for PgProxyDatabase {
    type Request = ProxyQuery;
    type Response = ProxyRows;
    type Error = ProxyError;

    /// Returns bounded rows after commit. Writes and their audit record commit together.
    fn execute(&self, query: ProxyQuery) -> Result<ProxyRows, ProxyError> {
        self.runtime.block_on(async {
            let (mut client, driver) = self.connection(&query.role).await?;
            let result = tokio::time::timeout(Duration::from_secs(40), async {
                let tx = client.transaction().await.map_err(|_| ProxyError::Database)?;
                let limits = if query.audit.is_some() {
                    "SET LOCAL statement_timeout='30s'; SET LOCAL lock_timeout='5s'"
                } else {
                    "SET TRANSACTION READ ONLY; SET LOCAL statement_timeout='30s'; SET LOCAL lock_timeout='5s'"
                };
                tx.batch_execute(limits).await.map_err(|_| ProxyError::Database)?;
                super::schema_check::check(&tx, &query.role).await.map_err(|_|ProxyError::Database)?;
                tx.query_one("SELECT set_config('forge.coding_owner',$1,true)", &[&query.owner])
                    .await.map_err(|_| ProxyError::Database)?;
                let params: Vec<WireText> = query.params.iter().map(|p| WireText(p.as_deref())).collect();
                let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
                let stream = tx.query_raw(&query.sql, refs).await.map_err(|_| ProxyError::Database)?;
                tokio::pin!(stream);
                let mut rows = ProxyRows::default();
                while let Some(row) = stream.try_next().await.map_err(|_| ProxyError::Database)? {
                    rows.push(row.get::<_, Option<Value>>(0).unwrap_or(Value::Null))?;
                }
                if let Some(audit) = query.audit {
                    let details = json!({"args": audit.args});
                    tx.query_one("SELECT forge_pg_proxy_api.audit($1::text,$2::text,$3::text,$4::jsonb)",
                        &[&audit.actor, &audit.caller, &audit.operation, &details])
                        .await.map_err(|_| ProxyError::Database)?;
                }
                tx.commit().await.map_err(|_| ProxyError::Database)?;
                Ok(rows)
            }).await.unwrap_or(Err(ProxyError::Database));
            drop(client);
            driver.abort();
            let _ = driver.await;
            result
        })
    }
}

// Text encoding preserves PostgreSQL's contextual inference for bound values.
struct WireText<'a>(Option<&'a str>);

impl std::fmt::Debug for WireText<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WireText([redacted])")
    }
}

impl ToSql for WireText<'_> {
    fn to_sql(
        &self,
        _: &tokio_postgres::types::Type,
        out: &mut bytes::BytesMut,
    ) -> Result<tokio_postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match self.0 {
            None => Ok(tokio_postgres::types::IsNull::Yes),
            Some(s) => {
                out.extend_from_slice(s.as_bytes());
                Ok(tokio_postgres::types::IsNull::No)
            }
        }
    }

    fn accepts(_: &tokio_postgres::types::Type) -> bool {
        true
    }

    fn encode_format(&self, _: &tokio_postgres::types::Type) -> tokio_postgres::types::Format {
        tokio_postgres::types::Format::Text
    }

    tokio_postgres::types::to_sql_checked!();
}
