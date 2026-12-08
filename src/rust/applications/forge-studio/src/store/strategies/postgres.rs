//! Parses a Studio database DSN into a `forge-postgres` `PgConfig` and
//! stages a `DatabaseSessionFactory` for the Studio role (`forge_studio_api` /
//! `forge_studio_worker`) over `forge_game`.
//!
//! Gap against `forge-postgres` on `main`: `forge_postgres::PgConfig` does not
//! expose a DSN parser (`FromStr`) or `lock_timeout` / `application_name`
//! fields, so `tokio_postgres::Config::from_str` is retained solely to parse
//! the DSN fields into `PgConfig`, and `SET LOCAL lock_timeout = '4000ms'` is
//! issued inside each `forge_postgres::Tx`.

use std::str::FromStr;
use std::time::Duration;

use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::PgConfig;
use tokio_postgres::config::Host;

use crate::store::{StoreError, StoreResult};

const STUDIO_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const STUDIO_STATEMENT_TIMEOUT: Duration = Duration::from_secs(5);
const STUDIO_OWNER: &str = "forge-studio";

pub(crate) fn parse_pg_config(dsn: &str) -> StoreResult<PgConfig> {
    let config =
        tokio_postgres::Config::from_str(dsn).map_err(|error| StoreError::Db(error.to_string()))?;
    let host = match config.get_hosts() {
        [Host::Tcp(host)] => host.clone(),
        #[cfg(unix)]
        [Host::Unix(path)] => path.to_string_lossy().into_owned(),
        [] => match config.get_hostaddrs() {
            [addr] => addr.to_string(),
            _ => {
                return Err(StoreError::Db(
                    "studio database DSN must name one host".to_string(),
                ));
            }
        },
        _ => {
            return Err(StoreError::Db(
                "studio database DSN must name one host".to_string(),
            ));
        }
    };
    let port = match config.get_ports() {
        [] => 5432,
        [port] => *port,
        _ => {
            return Err(StoreError::Db(
                "studio database DSN must name at most one port".to_string(),
            ));
        }
    };
    let user = config
        .get_user()
        .map(str::to_string)
        .ok_or_else(|| StoreError::Db("studio database DSN must name a user".to_string()))?;
    let dbname = config
        .get_dbname()
        .or_else(|| config.get_user())
        .map(str::to_string)
        .ok_or_else(|| StoreError::Db("studio database DSN must name a database".to_string()))?;
    let password = config
        .get_password()
        .map(|bytes| {
            std::str::from_utf8(bytes)
                .map(str::to_string)
                .map_err(|_| {
                    StoreError::Db("studio database password must be valid UTF-8".to_string())
                })
        })
        .transpose()?;
    let pg = PgConfig {
        host,
        port,
        dbname,
        user,
        password,
        owner: STUDIO_OWNER.to_string(),
        connect_timeout: STUDIO_CONNECT_TIMEOUT,
        statement_timeout: STUDIO_STATEMENT_TIMEOUT,
    };
    pg.validate()
        .map_err(|error| StoreError::Db(error.to_string()))?;
    Ok(pg)
}

pub(crate) fn session_factory(dsn: &str) -> StoreResult<DatabaseSessionFactory> {
    Ok(DatabaseSessionFactory::new(parse_pg_config(dsn)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tcp_uri_into_forge_postgres_config() {
        let cfg =
            parse_pg_config("postgresql://forge_studio_api:pw@127.0.0.1:5433/forge_game").unwrap();
        assert_eq!(cfg.host, "127.0.0.1");
        assert_eq!(cfg.port, 5433);
        assert_eq!(cfg.user, "forge_studio_api");
        assert_eq!(cfg.dbname, "forge_game");
        assert_eq!(cfg.password.as_deref(), Some("pw"));
        assert_eq!(cfg.owner, "forge-studio");
        assert_eq!(cfg.connect_timeout, Duration::from_secs(4));
        assert_eq!(cfg.statement_timeout, Duration::from_secs(5));
    }

    #[test]
    fn defaults_port_when_omitted_in_dsn() {
        let cfg = parse_pg_config("postgresql://forge_studio_worker@127.0.0.1/forge_game").unwrap();
        assert_eq!(cfg.port, 5432);
        assert_eq!(cfg.password, None);
    }

    #[cfg(unix)]
    #[test]
    fn parses_unix_socket_libpq_dsn() {
        let cfg =
            parse_pg_config("host=/var/run/postgresql user=forge_studio_api dbname=forge_game")
                .unwrap();
        assert_eq!(cfg.host, "/var/run/postgresql");
        assert_eq!(cfg.port, 5432);
        assert_eq!(cfg.user, "forge_studio_api");
        assert_eq!(cfg.dbname, "forge_game");
    }

    #[test]
    fn rejects_invalid_or_incomplete_dsn() {
        assert!(matches!(
            parse_pg_config("invalid database syntax"),
            Err(StoreError::Db(_))
        ));
        assert!(matches!(
            parse_pg_config("postgresql://127.0.0.1/forge_game"),
            Err(StoreError::Db(_))
        ));
        assert!(matches!(
            parse_pg_config("user=forge_studio_api dbname=forge_game"),
            Err(StoreError::Db(_))
        ));
    }
}
