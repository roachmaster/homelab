//! Copy the quiesced Mission Control database into its isolated K3s PostgreSQL 16 target.

use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use std::path::{Path, PathBuf};

pub(crate) const BACKUP_ROOT: &str = "/mnt/data/forge-homelab/postgres-k3s-migration-20261202";
const DATABASE: &str = "forge_agent";
const TARGET_POD: &str = "postgres16-0";
const SOURCE_IDLE: &str = r"
SELECT 1 / CASE WHEN current_setting('server_version_num')::int / 10000 = 16
AND NOT EXISTS (SELECT FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid())
AND NOT EXISTS (SELECT FROM pg_tablespace WHERE spcname NOT IN ('pg_default', 'pg_global'))
THEN 1 ELSE 0 END;
";
const INVENTORY: &str = r#"
SELECT format('%I.%I', n.nspname, c.relname),
       (xpath('//row/n/text()', query_to_xml(
         format('SELECT count(*) AS n FROM %I.%I', n.nspname, c.relname),
         false, false, '')))[1]::text
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind IN ('r', 'p', 'm')
  AND n.nspname NOT IN ('pg_catalog', 'information_schema')
  AND n.nspname NOT LIKE 'pg_toast%'
ORDER BY n.nspname COLLATE "C", c.relname COLLATE "C";
"#;
const TARGET_REHEARSAL: &str = r"
DO $forge$
BEGIN
 IF current_setting('server_version_num')::int / 10000 <> 16
    OR EXISTS (SELECT FROM forge_agent.coding_tasks)
    OR EXISTS (SELECT FROM forge_agent.coding_events)
    OR EXISTS (SELECT FROM forge_agent.delivery_ledger)
    OR EXISTS (SELECT FROM forge_agent.conversations)
 THEN RAISE EXCEPTION 'expected the empty PostgreSQL 16 rehearsal'; END IF;
END
$forge$;
";

type Result<T> = std::result::Result<T, K8sError>;

fn checked(response: K3sResponse, operation: &str) -> Result<Vec<u8>> {
    if response.exit_code != 0 {
        // A server error can quote a role verifier or part of a COPY row.
        return Err(K8sError::CommandFailed {
            command: operation.into(),
            exit_code: response.exit_code,
            stderr: "PostgreSQL rejected the request".into(),
        });
    }
    Ok(response.stdout)
}

fn role_restore(dump: &[u8]) -> Result<Vec<u8>> {
    let dump = std::str::from_utf8(dump)
        .map_err(|_| K8sError::Validation("invalid role dump encoding".into()))?;
    let mut sql = String::from("BEGIN;\n");
    for line in dump.lines() {
        if line == "CREATE ROLE \"postgres\";" || line.starts_with("ALTER ROLE \"postgres\" ") {
            continue;
        }
        if let Some(role) = line
            .strip_prefix("CREATE ROLE \"")
            .and_then(|name| name.strip_suffix("\";"))
        {
            if role.is_empty()
                || !role
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            {
                return Err(K8sError::Validation("unexpected host role name".into()));
            }
            sql.push_str(&format!(
                "DO $forge$ BEGIN CREATE ROLE \"{role}\"; EXCEPTION WHEN duplicate_object THEN NULL; END $forge$;\n"
            ));
        } else {
            sql.push_str(line);
            sql.push('\n');
        }
    }
    sql.push_str("COMMIT;\n");
    Ok(sql.into_bytes())
}

fn inventory_matches(source: &[u8], target: &[u8]) -> bool {
    let counts = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter(|line| line.contains('|'))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    !counts(source).is_empty() && counts(source) == counts(target)
}

pub(crate) fn fence_source(
    client: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
) -> Result<()> {
    let execute = |request, operation| checked(client.execute(request)?, operation);
    let host = execute(K3sRequest::Hostname, "check migration host")?;
    if String::from_utf8_lossy(&host).trim() != "mission-control" {
        return Err(K8sError::Validation(
            "cutover requires Mission Control".into(),
        ));
    }
    let source = execute(
        K3sRequest::HostPostgresQuery {
            database: DATABASE.into(),
            sql: INVENTORY.as_bytes().to_vec(),
        },
        "check live source inventory",
    )?;
    let target = execute(
        K3sRequest::PostgresSchema {
            pod: TARGET_POD.into(),
            database: DATABASE.into(),
            sql: format!(
                "\\set QUIET 1\n\\pset format unaligned\n\\pset tuples_only on\n{INVENTORY}"
            )
            .into_bytes(),
            budget: crate::port::PostgresSchemaBudget::Mutate,
        },
        "check K3s cutover inventory",
    )?;
    if !inventory_matches(&source, &target) {
        return Err(K8sError::Validation(
            "live source and K3s inventories differ".into(),
        ));
    }
    execute(
        K3sRequest::HostPostgresQuery {
            database: "postgres".into(),
            sql: SOURCE_IDLE.as_bytes().to_vec(),
        },
        "verify source is idle",
    )?;
    execute(
        K3sRequest::FenceHostPostgresSource,
        "stop and mask host PostgreSQL source",
    )?;
    Ok(())
}

pub(crate) fn migrate(
    fs: &dyn FsOps,
    client: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
) -> Result<PathBuf> {
    let execute = |request, operation| checked(client.execute(request)?, operation);
    let source_sql = |database: &str, sql: &str| {
        execute(
            K3sRequest::HostPostgresQuery {
                database: database.into(),
                sql: sql.as_bytes().to_vec(),
            },
            "query host PostgreSQL",
        )
    };
    let target_sql = |database: &str, sql: Vec<u8>, operation| {
        let mut input =
            b"\\set QUIET 1\n\\pset format unaligned\n\\pset tuples_only on\n\\pset fieldsep '|'\n"
                .to_vec();
        input.extend(sql);
        execute(
            K3sRequest::PostgresSchema {
                pod: TARGET_POD.into(),
                database: database.into(),
                sql: input,
                budget: crate::port::PostgresSchemaBudget::Mutate,
            },
            operation,
        )
    };
    let host = execute(K3sRequest::Hostname, "check migration host")?;
    if String::from_utf8_lossy(&host).trim() != "mission-control" {
        return Err(K8sError::Validation(
            "migration requires Mission Control".into(),
        ));
    }
    source_sql("postgres", SOURCE_IDLE)?;
    let backup_root = Path::new(BACKUP_ROOT);
    if !fs.exists(backup_root.into())? {
        return Err(K8sError::Validation(
            "private backup root is missing".into(),
        ));
    }
    let FsResponse::Path(backup) = fs.execute(FsRequest::CreateTempDir {
        parent: Some(backup_root.into()),
        prefix: "snapshot".into(),
    })?
    else {
        return Err(K8sError::Io("expected snapshot directory".into()));
    };
    let globals = execute(
        K3sRequest::HostPostgresDump { globals: true },
        "dump host roles",
    )?;
    let dump = execute(
        K3sRequest::HostPostgresDump { globals: false },
        "dump forge_agent",
    )?;
    if !globals.ends_with(b"\n\n") || !dump.starts_with(b"PGDMP") || dump.len() >= 128 * 1024 * 1024
    {
        return Err(K8sError::Validation("incomplete PostgreSQL dump".into()));
    }
    fs.write_bytes(backup.join("roles.sql"), globals.clone())?;
    fs.write_bytes(backup.join("forge_agent.dump"), dump.clone())?;
    let inventory = source_sql(DATABASE, INVENTORY)?;
    fs.write_bytes(backup.join("source-inventory.txt"), inventory.clone())?;
    source_sql("postgres", SOURCE_IDLE)?;
    target_sql(
        DATABASE,
        TARGET_REHEARSAL.as_bytes().to_vec(),
        "verify target rehearsal",
    )?;
    target_sql(
        "postgres",
        role_restore(&globals)?,
        "restore PostgreSQL roles",
    )?;
    target_sql(
        "postgres",
        b"ALTER DATABASE forge_agent RENAME TO forge_agent_rehearsal;\n".to_vec(),
        "preserve rehearsal database",
    )?;
    execute(
        K3sRequest::RestoreHostPostgresArchive(dump),
        "restore production database on K3s",
    )?;
    let restored = target_sql(
        DATABASE,
        INVENTORY.as_bytes().to_vec(),
        "verify K3s database counts",
    )?;
    fs.write_bytes(backup.join("target-inventory.txt"), restored.clone())?;
    if !inventory_matches(&inventory, &restored) {
        return Err(K8sError::Validation(
            "source and K3s table counts differ".into(),
        ));
    }
    Ok(backup)
}

#[cfg(test)]
#[path = "postgres_host_migration_test.rs"]
mod tests;
