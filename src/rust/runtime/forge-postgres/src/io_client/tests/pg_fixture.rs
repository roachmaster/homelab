//! Disposable socket-only PostgreSQL 16 cluster for store tests
//! (work_pg_fixture.py), gated behind `pg-fixture` (and enabled by
//! `test-support` and unit tests).
//!
//! Branch-scope CI sets FORGE_DISABLE_DISPOSABLE_POSTGRES=1: database
//! tests run only on the main pipeline build. The SQL directory
//! resolves to src/resources/deploy/mission-control/sql relative to the repository
//! root (FORGE_SQL_DIR overrides it), mirroring the Python module's
//! location-relative lookup.

use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    Config as ProcessConfig, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy,
    StdioPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use std::io::{self, Write};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const POSTGRES_BIN: &str = "/usr/lib/postgresql/16/bin";

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..")
}

pub fn sql_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("FORGE_SQL_DIR") {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    repo_root().join("src/resources/deploy/mission-control/sql")
}

/// Check disposable PostgreSQL 16 availability, panicking fail-closed if
/// `FORGE_REQUIRE_DISPOSABLE_POSTGRES == "1"` and PG16 is disabled, running as
/// root, or missing `initdb` under `bin_dir`.
pub fn pg16_available_with(
    bin_dir: &Path,
    require_env: Option<&str>,
    disable_env: Option<&str>,
    is_root: bool,
) -> bool {
    let required = require_env == Some("1");
    let disabled = disable_env == Some("1");
    let has_initdb = bin_dir.join("initdb").is_file();
    if required {
        assert!(
            !disabled,
            "FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 conflicts with FORGE_DISABLE_DISPOSABLE_POSTGRES=1"
        );
        assert!(
            !is_root,
            "FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 cannot run disposable PostgreSQL as root"
        );
        assert!(
            has_initdb,
            "FORGE_REQUIRE_DISPOSABLE_POSTGRES=1 requires PostgreSQL 16 initdb under {}",
            bin_dir.display()
        );
    }
    !disabled && !is_root && has_initdb
}

/// Report an optional skip to stderr, or panic if the fixture is required.
#[track_caller]
pub fn pg16_available() -> bool {
    let required = std::env::var("FORGE_REQUIRE_DISPOSABLE_POSTGRES").ok();
    let disabled = std::env::var("FORGE_DISABLE_DISPOSABLE_POSTGRES").ok();
    let available = pg16_available_with(
        Path::new(POSTGRES_BIN),
        required.as_deref(),
        disabled.as_deref(),
        nix::unistd::geteuid().as_raw() == 0,
    );
    if !available {
        let thread = std::thread::current();
        // Write directly to stderr so libtest shows optional skips even on success.
        let notice = format!(
            "\nSKIP {} ({}): disposable PostgreSQL 16 is unavailable\n",
            thread.name().unwrap_or("PostgreSQL fixture"),
            Location::caller(),
        );
        let _ = io::stderr().lock().write_all(notice.as_bytes());
    }
    available
}

fn outside_repo_tempdir() -> Result<PathBuf, String> {
    let mut base = std::env::temp_dir();
    if let Ok(tmpdir) = std::env::var("TMPDIR") {
        if !tmpdir.is_empty() {
            let candidate = PathBuf::from(&tmpdir);
            let resolved = candidate.canonicalize().unwrap_or(candidate);
            if resolved.starts_with(repo_root().canonicalize().unwrap_or(repo_root())) {
                base = PathBuf::from("/tmp");
            }
        }
    }
    for _ in 0..16 {
        let candidate = base.join(format!("forge-work-pg-{}", uuid::Uuid::new_v4().simple()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("could not create a temporary directory".to_string())
}

fn pg_request(program: PathBuf, args: Vec<String>, timeout_seconds: u64) -> ProcessRequest {
    ProcessRequest {
        argv: std::iter::once(program.to_string_lossy().into_owned())
            .chain(args)
            .collect(),
        cwd: None,
        env: EnvPolicy::Inherit,
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: None,
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(timeout_seconds.max(1))),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

pub fn run_with<P>(
    client: &P,
    binary: &str,
    args: &[String],
    timeout_seconds: u64,
) -> Result<String, String>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    let req = pg_request(
        Path::new(POSTGRES_BIN).join(binary),
        args.to_vec(),
        timeout_seconds,
    );
    let resp = client.execute(req).map_err(|err| match err {
        ProcessError::TimedOut { .. } => format!("{binary} timed out"),
        other => other.to_string(),
    })?;
    if resp.status.success() {
        Ok(String::from_utf8_lossy(&resp.stdout).into_owned())
    } else {
        Err(format!(
            "{binary} exited with {}: {}",
            resp.status,
            String::from_utf8_lossy(&resp.stderr)
        ))
    }
}

/// Run a PostgreSQL fixture binary via the core process facade.
pub fn run_with_facade(
    facade: &FacadeProvider,
    binary: &str,
    args: &[String],
    timeout_seconds: u64,
) -> Result<String, String> {
    let client = facade.process().map_err(|err| err.to_string())?;
    run_with(client.raw().as_ref(), binary, args, timeout_seconds)
}

fn run(binary: &str, args: &[String], timeout_seconds: u64) -> Result<String, String> {
    run_with(
        &SystemProcessClient::new(ProcessConfig::default()),
        binary,
        args,
        timeout_seconds,
    )
}

/// Owns a non-root, socket-only PostgreSQL 16 test cluster outside
/// the repository. Dropping the value stops the cluster and removes
/// its directory, like the Python context manager.
pub struct DisposablePostgresCluster {
    pub root: PathBuf,
    pub data: PathBuf,
    stopped: bool,
}

impl DisposablePostgresCluster {
    pub fn start() -> Result<DisposablePostgresCluster, String> {
        let cluster = Self::start_provisioned()?;
        cluster.apply_and_verify()?;
        cluster.apply_and_verify()?;
        Ok(cluster)
    }

    /// Start a fresh disposable database before applying any versioned migrations.
    pub fn start_provisioned() -> Result<DisposablePostgresCluster, String> {
        let root = outside_repo_tempdir()?;
        let data = root.join("data");
        let mut cluster = DisposablePostgresCluster {
            root: root.clone(),
            data: data.clone(),
            stopped: false,
        };
        let result = (|| -> Result<(), String> {
            run(
                "initdb",
                &[
                    "-D".to_string(),
                    data.to_string_lossy().into_owned(),
                    "--username=postgres".to_string(),
                    "--auth=trust".to_string(),
                    "--no-locale".to_string(),
                    "--encoding=UTF8".to_string(),
                ],
                40,
            )?;
            run(
                "pg_ctl",
                &[
                    "-D".to_string(),
                    data.to_string_lossy().into_owned(),
                    "-l".to_string(),
                    root.join("postgres.log").to_string_lossy().into_owned(),
                    "-o".to_string(),
                    format!("-k {} -c listen_addresses=", root.to_string_lossy()),
                    "-w".to_string(),
                    "start".to_string(),
                ],
                40,
            )?;
            let psql = cluster.psql_args("postgres");
            let mut args = psql.clone();
            args.extend([
                "-d".to_string(),
                "postgres".to_string(),
                "-f".to_string(),
                sql_dir()
                    .join("provision.sql")
                    .to_string_lossy()
                    .into_owned(),
            ]);
            run("psql", &args, 40)?;
            Ok(())
        })();
        if let Err(error) = result {
            cluster.stop();
            return Err(error);
        }
        Ok(cluster)
    }

    fn psql_args(&self, user: &str) -> Vec<String> {
        vec![
            "-h".to_string(),
            self.root.to_string_lossy().into_owned(),
            "-U".to_string(),
            user.to_string(),
            "-X".to_string(),
            "-v".to_string(),
            "ON_ERROR_STOP=1".to_string(),
        ]
    }

    /// Execute all pending DDL using the normal migration root, rolling back at the end.
    pub fn preflight_migrations(&self) -> Result<(), String> {
        let mut args = self.psql_args("postgres");
        args.extend([
            "-d".into(),
            "forge_agent".into(),
            "-v".into(),
            "forge_schema_preflight=on".into(),
            "-c".into(),
            "SET ROLE forge_agent_owner".into(),
            "-f".into(),
            sql_dir().join("apply.sql").to_string_lossy().into_owned(),
        ]);
        run("psql", &args, 40).map(|_| ())
    }

    pub fn apply_and_verify(&self) -> Result<(), String> {
        let sql = sql_dir();
        let mut args = self.psql_args("postgres");
        args.extend([
            "-d".to_string(),
            "forge_agent".to_string(),
            "-c".to_string(),
            "SET ROLE forge_agent_owner".to_string(),
            "-f".to_string(),
            sql.join("apply.sql").to_string_lossy().into_owned(),
            "-f".to_string(),
            sql.join("management/grant-runner.sql")
                .to_string_lossy()
                .into_owned(),
            "-f".to_string(),
            sql.join("management/verify.sql")
                .to_string_lossy()
                .into_owned(),
        ]);
        run("psql", &args, 40)?;
        let mut args = self.psql_args("forge_agent");
        args.extend([
            "-d".to_string(),
            "forge_agent".to_string(),
            "-f".to_string(),
            sql.join("management/verify-runner-privileges.sql")
                .to_string_lossy()
                .into_owned(),
        ]);
        run("psql", &args, 40)?;
        Ok(())
    }

    /// Apply ONLY the cutover through sql/apply-cutover.sql, then
    /// re-run grant-runner.sql (see the Python docstring).
    pub fn apply_cutover(&self) -> Result<(), String> {
        let sql = sql_dir();
        let mut args = self.psql_args("postgres");
        args.extend([
            "-d".to_string(),
            "forge_agent".to_string(),
            "-c".to_string(),
            "SET ROLE forge_agent_owner".to_string(),
            "-f".to_string(),
            sql.join("apply-cutover.sql").to_string_lossy().into_owned(),
            "-f".to_string(),
            sql.join("management/grant-runner.sql")
                .to_string_lossy()
                .into_owned(),
        ]);
        run("psql", &args, 40)?;
        Ok(())
    }

    /// Run `sql/management/enroll-kernel-principals.sql` as `forge_agent_owner`
    /// parameterized by `owner` and `project`.
    pub fn enroll_kernel_principals(&self, owner: &str, project: &str) -> Result<(), String> {
        let sql = sql_dir();
        let mut args = self.psql_args("postgres");
        args.extend([
            "-d".to_string(),
            "forge_agent".to_string(),
            "-v".to_string(),
            format!("forge_owner={owner}"),
            "-v".to_string(),
            format!("forge_project={project}"),
            "-c".to_string(),
            "SET ROLE forge_agent_owner".to_string(),
            "-f".to_string(),
            sql.join("management/enroll-kernel-principals.sql")
                .to_string_lossy()
                .into_owned(),
        ]);
        run("psql", &args, 40)?;
        Ok(())
    }

    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        if self.data.join("postmaster.pid").exists() {
            let _ = run(
                "pg_ctl",
                &[
                    "-D".to_string(),
                    self.data.to_string_lossy().into_owned(),
                    "-m".to_string(),
                    "immediate".to_string(),
                    "-w".to_string(),
                    "stop".to_string(),
                ],
                30,
            );
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }

    /// Connect over the cluster's unix socket (trust auth).
    pub async fn connect(&self, user: &str) -> Result<tokio_postgres::Client, String> {
        let mut config = tokio_postgres::Config::new();
        config
            .host_path(&self.root)
            .dbname("forge_agent")
            .user(user)
            .connect_timeout(Duration::from_secs(2));
        let (client, connection) = crate::io_client::open(&config)
            .await
            .map_err(|error| error.to_string())?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(client)
    }

    pub fn run_sql_script_with<P>(
        &self,
        client: &P,
        script_path: &Path,
        user: &str,
    ) -> Result<(i32, String, String), String>
    where
        P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
            + ?Sized,
    {
        let args = vec![
            "-h".to_string(),
            self.root.to_string_lossy().into_owned(),
            "-U".to_string(),
            user.to_string(),
            "-X".to_string(),
            "-v".to_string(),
            "ON_ERROR_STOP=1".to_string(),
            "-d".to_string(),
            "forge_agent".to_string(),
            "-f".to_string(),
            script_path.to_string_lossy().into_owned(),
        ];
        let req = pg_request(Path::new(POSTGRES_BIN).join("psql"), args, 60);
        let resp = client.execute(req).map_err(|err| err.to_string())?;
        Ok((
            resp.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&resp.stdout).into_owned(),
            String::from_utf8_lossy(&resp.stderr).into_owned(),
        ))
    }

    pub fn run_sql_script(
        &self,
        script_path: &Path,
        user: &str,
    ) -> Result<(i32, String, String), String> {
        self.run_sql_script_with(
            &SystemProcessClient::new(ProcessConfig::default()),
            script_path,
            user,
        )
    }

    pub async fn admin_exec(&self, statements: &[&str], owner: bool) -> Result<(), String> {
        let mut client = self.connect("postgres").await?;
        let tx = client
            .transaction()
            .await
            .map_err(|error| error.to_string())?;
        if owner {
            tx.execute("SET ROLE forge_agent_owner", &[])
                .await
                .map_err(|error| error.to_string())?;
        }
        for statement in statements {
            tx.batch_execute(*statement)
                .await
                .map_err(|error| match error.as_db_error() {
                    Some(db) => format!("db error [{}]: {}", db.code().code(), db.message()),
                    None => format!("db error: {error}"),
                })?;
        }
        tx.commit().await.map_err(|error| error.to_string())
    }

    pub async fn reset_retry_events(&self) -> Result<(), String> {
        self.admin_exec(
            &[r#"DO $reset$ BEGIN
              IF to_regclass('forge_agent.coding_retry_events') IS NOT NULL THEN
                EXECUTE 'TRUNCATE forge_agent.coding_retry_events CASCADE';
              END IF;
            END;$reset$;"#],
            false,
        )
        .await
    }

    pub async fn reset_coding_tables(&self) -> Result<(), String> {
        self.reset_retry_events().await?;
        self.admin_exec(
            &[
                "TRUNCATE forge_agent.coding_tasks, forge_agent.coding_worker_grants, \
               forge_agent.coding_worker_readiness, forge_agent.coding_provider_usage, \
               forge_agent.coding_usage_refresh_requests CASCADE",
            ],
            false,
        )
        .await
    }

    pub async fn grant_worker(
        &self,
        owner_id: &str,
        project_alias: &str,
        agent_profile: &str,
        modes: &[&str],
        worker_role: &str,
    ) -> Result<(), String> {
        let mut client = self.connect("postgres").await?;
        let tx = client
            .transaction()
            .await
            .map_err(|error| error.to_string())?;
        for mode in modes {
            tx.execute(
                "INSERT INTO forge_agent.coding_worker_grants ( \
                 worker_role, owner_id, project_alias, agent_profile, mode) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
                &[
                    &worker_role,
                    &owner_id,
                    &project_alias,
                    &agent_profile,
                    &mode,
                ],
            )
            .await
            .map_err(|error| error.to_string())?;
        }
        tx.commit().await.map_err(|error| error.to_string())
    }
}

impl Drop for DisposablePostgresCluster {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[path = "pg_fixture_checks.rs"]
mod tests;
