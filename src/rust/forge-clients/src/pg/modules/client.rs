//! Bounded `PgClient<P>` over `forge-clients::process`.

use crate::process::{
    self, DynProcessIo, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use crate::tool::{
    build_bounded_request, default_tool_teardown, validate_extra_args, validate_flag_safe_token,
    validate_non_empty_arg, validate_non_empty_path, validate_program, validate_tool_bounds,
    BoundedText, DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT,
};
use forge_core::io_client::IoClient;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const DEFAULT_PSQL_PROGRAM: &str = "psql";
pub const DEFAULT_INITDB_PROGRAM: &str = "initdb";
pub const DEFAULT_PG_CTL_PROGRAM: &str = "pg_ctl";

/// Execution policy for `PgClient` (`psql`, `initdb`, `pg_ctl`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgPolicy {
    pub psql_program: String,
    pub initdb_program: String,
    pub pg_ctl_program: String,
    pub max_stdout: usize,
    pub max_stderr: usize,
    pub discard_stderr: bool,
    pub env: EnvPolicy,
    pub teardown: TeardownPolicy,
}

impl Default for PgPolicy {
    fn default() -> Self {
        Self {
            psql_program: DEFAULT_PSQL_PROGRAM.to_string(),
            initdb_program: DEFAULT_INITDB_PROGRAM.to_string(),
            pg_ctl_program: DEFAULT_PG_CTL_PROGRAM.to_string(),
            max_stdout: DEFAULT_TOOL_MAX_STDOUT,
            max_stderr: DEFAULT_TOOL_MAX_STDERR,
            discard_stderr: false,
            env: EnvPolicy::Inherit,
            teardown: default_tool_teardown(),
        }
    }
}

impl PgPolicy {
    /// Point `psql`, `initdb`, and `pg_ctl` at executables inside `bin_dir`.
    pub fn with_bin_dir(mut self, bin_dir: &Path) -> Self {
        self.psql_program = bin_dir
            .join(DEFAULT_PSQL_PROGRAM)
            .to_string_lossy()
            .into_owned();
        self.initdb_program = bin_dir
            .join(DEFAULT_INITDB_PROGRAM)
            .to_string_lossy()
            .into_owned();
        self.pg_ctl_program = bin_dir
            .join(DEFAULT_PG_CTL_PROGRAM)
            .to_string_lossy()
            .into_owned();
        self
    }

    pub fn with_psql_program(mut self, program: impl Into<String>) -> Self {
        self.psql_program = program.into();
        self
    }

    pub fn with_initdb_program(mut self, program: impl Into<String>) -> Self {
        self.initdb_program = program.into();
        self
    }

    pub fn with_pg_ctl_program(mut self, program: impl Into<String>) -> Self {
        self.pg_ctl_program = program.into();
        self
    }

    pub fn with_max_stdout(mut self, max_stdout: usize) -> Self {
        self.max_stdout = max_stdout;
        self
    }

    pub fn with_max_stderr(mut self, max_stderr: usize) -> Self {
        self.max_stderr = max_stderr;
        self
    }

    pub fn with_env(mut self, env: EnvPolicy) -> Self {
        self.env = env;
        self
    }

    pub fn with_teardown(mut self, teardown: TeardownPolicy) -> Self {
        self.teardown = teardown;
        self
    }

    /// Pure freeze-time policy validation against the underlying `process::Config`.
    pub fn validate(&self, proc_cfg: &process::Config) -> Result<(), String> {
        validate_program("pg.policy.psql_program", &self.psql_program)?;
        validate_program("pg.policy.initdb_program", &self.initdb_program)?;
        validate_program("pg.policy.pg_ctl_program", &self.pg_ctl_program)?;
        validate_tool_bounds(
            "pg",
            proc_cfg,
            self.max_stdout,
            self.max_stderr,
            self.teardown,
        )
    }
}

/// Typed PostgreSQL connection target for `psql`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PgConnection {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub dbname: Option<String>,
}

/// SQL source for `psql` execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PsqlInput {
    Sql(String),
    File(PathBuf),
}

/// Typed options for `psql`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsqlOptions {
    pub connection: PgConnection,
    pub input: PsqlInput,
    pub no_psqlrc: bool,
    pub on_error_stop: bool,
    pub tuples_only: bool,
    pub unaligned: bool,
    pub extra_args: Vec<String>,
}

impl PsqlOptions {
    pub fn sql(connection: PgConnection, sql: impl Into<String>) -> Self {
        Self {
            connection,
            input: PsqlInput::Sql(sql.into()),
            no_psqlrc: true,
            on_error_stop: true,
            tuples_only: false,
            unaligned: false,
            extra_args: Vec::new(),
        }
    }

    pub fn file(connection: PgConnection, file: impl Into<PathBuf>) -> Self {
        Self {
            connection,
            input: PsqlInput::File(file.into()),
            no_psqlrc: true,
            on_error_stop: true,
            tuples_only: false,
            unaligned: false,
            extra_args: Vec::new(),
        }
    }
}

/// Typed options for `initdb`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitDbOptions {
    pub data_dir: PathBuf,
    pub username: Option<String>,
    pub auth: Option<String>,
    pub encoding: Option<String>,
    pub no_locale: bool,
    pub extra_args: Vec<String>,
}

/// Typed options for `pg_ctl start`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgCtlStartOptions {
    pub data_dir: PathBuf,
    pub log_file: Option<PathBuf>,
    pub server_options: Vec<String>,
    pub wait: bool,
    pub extra_args: Vec<String>,
}

/// Shutdown mode passed to `pg_ctl -m <mode> stop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PgCtlStopMode {
    Smart,
    Fast,
    Immediate,
}

impl PgCtlStopMode {
    fn as_flag(self) -> &'static str {
        match self {
            Self::Smart => "smart",
            Self::Fast => "fast",
            Self::Immediate => "immediate",
        }
    }
}

/// Typed options for `pg_ctl stop`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgCtlStopOptions {
    pub data_dir: PathBuf,
    pub mode: Option<PgCtlStopMode>,
    pub wait: bool,
    pub extra_args: Vec<String>,
}

/// Typed options for `pg_ctl status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgCtlStatusOptions {
    pub data_dir: PathBuf,
    pub extra_args: Vec<String>,
}

/// Bounded `pg` client decorating any `forge-clients::process` `IoClient`.
#[derive(Clone, Debug)]
pub struct PgClient<P = SystemProcessClient> {
    client: P,
    policy: PgPolicy,
}

impl Default for PgClient<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::default(), PgPolicy::default())
    }
}

impl PgClient<SharedProcessIo> {
    pub fn from_shared_io(io: Arc<DynProcessIo>, policy: PgPolicy) -> Self {
        Self::new(SharedProcessIo::new(io), policy)
    }
}

impl<P> PgClient<P> {
    pub fn new(client: P, policy: PgPolicy) -> Self {
        Self { client, policy }
    }

    pub fn with_default_policy(client: P) -> Self {
        Self::new(client, PgPolicy::default())
    }

    pub fn policy(&self) -> &PgPolicy {
        &self.policy
    }

    pub fn client(&self) -> &P {
        &self.client
    }

    pub fn build_psql_request(
        &self,
        options: &PsqlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        if let Some(host) = &options.connection.host {
            validate_flag_safe_token("pg.connection.host", host)?;
        }
        if options.connection.port == Some(0) {
            return Err(ProcessError::InvalidRequest(
                "pg.connection.port must be non-zero".into(),
            ));
        }
        if let Some(user) = &options.connection.user {
            validate_flag_safe_token("pg.connection.user", user)?;
        }
        if let Some(dbname) = &options.connection.dbname {
            validate_flag_safe_token("pg.connection.dbname", dbname)?;
        }
        match &options.input {
            PsqlInput::Sql(sql) => validate_non_empty_arg("pg.psql.sql", sql)?,
            PsqlInput::File(path) => validate_non_empty_path("pg.psql.file", path)?,
        }
        validate_extra_args("pg.psql.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.psql_program.clone());
        if let Some(host) = &options.connection.host {
            argv.push("-h".to_string());
            argv.push(host.clone());
        }
        if let Some(port) = options.connection.port {
            argv.push("-p".to_string());
            argv.push(port.to_string());
        }
        if let Some(user) = &options.connection.user {
            argv.push("-U".to_string());
            argv.push(user.clone());
        }
        if let Some(dbname) = &options.connection.dbname {
            argv.push("-d".to_string());
            argv.push(dbname.clone());
        }
        if options.no_psqlrc {
            argv.push("-X".to_string());
        }
        if options.on_error_stop {
            argv.push("-v".to_string());
            argv.push("ON_ERROR_STOP=1".to_string());
        }
        if options.tuples_only {
            argv.push("-t".to_string());
        }
        if options.unaligned {
            argv.push("-A".to_string());
        }
        match &options.input {
            PsqlInput::Sql(sql) => {
                argv.push("-c".to_string());
                argv.push(sql.clone());
            }
            PsqlInput::File(path) => {
                argv.push("-f".to_string());
                argv.push(path.to_string_lossy().into_owned());
            }
        }
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_initdb_request(
        &self,
        options: &InitDbOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("pg.initdb.data_dir", &options.data_dir)?;
        if let Some(user) = &options.username {
            validate_flag_safe_token("pg.initdb.username", user)?;
        }
        if let Some(auth) = &options.auth {
            validate_flag_safe_token("pg.initdb.auth", auth)?;
        }
        if let Some(encoding) = &options.encoding {
            validate_flag_safe_token("pg.initdb.encoding", encoding)?;
        }
        validate_extra_args("pg.initdb.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.initdb_program.clone());
        argv.push("-D".to_string());
        argv.push(options.data_dir.to_string_lossy().into_owned());
        if let Some(user) = &options.username {
            argv.push("--username".to_string());
            argv.push(user.clone());
        }
        if let Some(auth) = &options.auth {
            argv.push("--auth".to_string());
            argv.push(auth.clone());
        }
        if let Some(encoding) = &options.encoding {
            argv.push("--encoding".to_string());
            argv.push(encoding.clone());
        }
        if options.no_locale {
            argv.push("--no-locale".to_string());
        }
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_pg_ctl_start_request(
        &self,
        options: &PgCtlStartOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("pg.pg_ctl.start.data_dir", &options.data_dir)?;
        if let Some(log_file) = &options.log_file {
            validate_non_empty_path("pg.pg_ctl.start.log_file", log_file)?;
        }
        for opt in &options.server_options {
            validate_non_empty_arg("pg.pg_ctl.start.server_options", opt)?;
        }
        validate_extra_args("pg.pg_ctl.start.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.pg_ctl_program.clone());
        argv.push("-D".to_string());
        argv.push(options.data_dir.to_string_lossy().into_owned());
        if let Some(log_file) = &options.log_file {
            argv.push("-l".to_string());
            argv.push(log_file.to_string_lossy().into_owned());
        }
        for opt in &options.server_options {
            argv.push("-o".to_string());
            argv.push(opt.clone());
        }
        if options.wait {
            argv.push("-w".to_string());
        }
        argv.push("start".to_string());
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_pg_ctl_stop_request(
        &self,
        options: &PgCtlStopOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("pg.pg_ctl.stop.data_dir", &options.data_dir)?;
        validate_extra_args("pg.pg_ctl.stop.extra_args", &options.extra_args)?;

        let mut argv = Vec::new();
        argv.push(self.policy.pg_ctl_program.clone());
        argv.push("-D".to_string());
        argv.push(options.data_dir.to_string_lossy().into_owned());
        if let Some(mode) = options.mode {
            argv.push("-m".to_string());
            argv.push(mode.as_flag().to_string());
        }
        if options.wait {
            argv.push("-w".to_string());
        }
        argv.push("stop".to_string());
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }

    pub fn build_pg_ctl_status_request(
        &self,
        options: &PgCtlStatusOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessRequest, ProcessError> {
        validate_non_empty_path("pg.pg_ctl.status.data_dir", &options.data_dir)?;
        validate_extra_args("pg.pg_ctl.status.extra_args", &options.extra_args)?;

        let mut argv = vec![
            self.policy.pg_ctl_program.clone(),
            "-D".to_string(),
            options.data_dir.to_string_lossy().into_owned(),
            "status".to_string(),
        ];
        argv.extend(options.extra_args.iter().cloned());

        Ok(build_bounded_request(
            argv,
            None,
            self.policy.env.clone(),
            self.policy.max_stdout,
            self.policy.max_stderr,
            self.policy.discard_stderr,
            timeout,
            self.policy.teardown,
        ))
    }
}

impl<P> PgClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>,
{
    pub fn psql(
        &self,
        options: &PsqlOptions,
        timeout: TimeoutPolicy,
    ) -> Result<BoundedText, ProcessError> {
        let req = self.build_psql_request(options, timeout)?;
        self.client.execute(req).map(BoundedText::from)
    }

    pub fn initdb(
        &self,
        options: &InitDbOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_initdb_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn pg_ctl_start(
        &self,
        options: &PgCtlStartOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_pg_ctl_start_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn pg_ctl_stop(
        &self,
        options: &PgCtlStopOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_pg_ctl_stop_request(options, timeout)?;
        self.client.execute(req)
    }

    pub fn pg_ctl_status(
        &self,
        options: &PgCtlStatusOptions,
        timeout: TimeoutPolicy,
    ) -> Result<ProcessResponse, ProcessError> {
        let req = self.build_pg_ctl_status_request(options, timeout)?;
        self.client.execute(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;
    use crate::process::ExitStatus;
    use std::time::Duration;

    #[test]
    fn builds_exact_argv_for_psql_initdb_and_pg_ctl_lifecycle() {
        let mem = MemoryProcessClient::new();
        mem.push_exit(0, b"1\n", b"");
        mem.push_exit(0, b"file-ok\n", b"");
        mem.push_exit(0, b"init ok\n", b"");
        mem.push_exit(0, b"started\n", b"");
        mem.push_exit(0, b"running\n", b"");
        mem.push_exit(0, b"stopped\n", b"");

        let policy = PgPolicy::default().with_bin_dir(Path::new("/usr/lib/postgresql/16/bin"));
        let client = PgClient::new(mem.clone(), policy);
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(40));

        let conn = PgConnection {
            host: Some("/tmp/pg_sock".into()),
            port: Some(5433),
            user: Some("postgres".into()),
            dbname: Some("forge_agent".into()),
        };

        let text = client
            .psql(
                &PsqlOptions {
                    connection: conn.clone(),
                    input: PsqlInput::Sql("SELECT 1".into()),
                    no_psqlrc: true,
                    on_error_stop: true,
                    tuples_only: true,
                    unaligned: true,
                    extra_args: vec!["--quiet".into()],
                },
                timeout,
            )
            .unwrap();
        assert_eq!(text.status, ExitStatus::Exited(0));
        assert_eq!(text.stdout, "1\n");

        client
            .psql(&PsqlOptions::file(conn, "sql/provision.sql"), timeout)
            .unwrap();

        client
            .initdb(
                &InitDbOptions {
                    data_dir: PathBuf::from("/tmp/pgdata"),
                    username: Some("postgres".into()),
                    auth: Some("trust".into()),
                    encoding: Some("UTF8".into()),
                    no_locale: true,
                    extra_args: vec!["--data-checksums".into()],
                },
                timeout,
            )
            .unwrap();

        client
            .pg_ctl_start(
                &PgCtlStartOptions {
                    data_dir: PathBuf::from("/tmp/pgdata"),
                    log_file: Some(PathBuf::from("/tmp/postgres.log")),
                    server_options: vec!["-k /tmp/pg_sock -c listen_addresses=".into()],
                    wait: true,
                    extra_args: vec!["-t".into(), "30".into()],
                },
                timeout,
            )
            .unwrap();

        client
            .pg_ctl_status(
                &PgCtlStatusOptions {
                    data_dir: PathBuf::from("/tmp/pgdata"),
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();

        client
            .pg_ctl_stop(
                &PgCtlStopOptions {
                    data_dir: PathBuf::from("/tmp/pgdata"),
                    mode: Some(PgCtlStopMode::Immediate),
                    wait: true,
                    extra_args: Vec::new(),
                },
                timeout,
            )
            .unwrap();

        let reqs = mem.recorded_requests();
        assert_eq!(reqs.len(), 6);
        assert_eq!(
            reqs[0].argv,
            vec![
                "/usr/lib/postgresql/16/bin/psql",
                "-h",
                "/tmp/pg_sock",
                "-p",
                "5433",
                "-U",
                "postgres",
                "-d",
                "forge_agent",
                "-X",
                "-v",
                "ON_ERROR_STOP=1",
                "-t",
                "-A",
                "-c",
                "SELECT 1",
                "--quiet",
            ]
        );
        assert_eq!(
            reqs[1].argv,
            vec![
                "/usr/lib/postgresql/16/bin/psql",
                "-h",
                "/tmp/pg_sock",
                "-p",
                "5433",
                "-U",
                "postgres",
                "-d",
                "forge_agent",
                "-X",
                "-v",
                "ON_ERROR_STOP=1",
                "-f",
                "sql/provision.sql",
            ]
        );
        assert_eq!(
            reqs[2].argv,
            vec![
                "/usr/lib/postgresql/16/bin/initdb",
                "-D",
                "/tmp/pgdata",
                "--username",
                "postgres",
                "--auth",
                "trust",
                "--encoding",
                "UTF8",
                "--no-locale",
                "--data-checksums",
            ]
        );
        assert_eq!(
            reqs[3].argv,
            vec![
                "/usr/lib/postgresql/16/bin/pg_ctl",
                "-D",
                "/tmp/pgdata",
                "-l",
                "/tmp/postgres.log",
                "-o",
                "-k /tmp/pg_sock -c listen_addresses=",
                "-w",
                "start",
                "-t",
                "30",
            ]
        );
        assert_eq!(
            reqs[4].argv,
            vec![
                "/usr/lib/postgresql/16/bin/pg_ctl",
                "-D",
                "/tmp/pgdata",
                "status"
            ]
        );
        assert_eq!(
            reqs[5].argv,
            vec![
                "/usr/lib/postgresql/16/bin/pg_ctl",
                "-D",
                "/tmp/pgdata",
                "-m",
                "immediate",
                "-w",
                "stop",
            ]
        );
    }

    #[test]
    fn rejects_zero_port_and_empty_sql_or_data_dir_purely() {
        let mem = MemoryProcessClient::new();
        let client = PgClient::with_default_policy(mem.clone());
        let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

        assert!(matches!(
            client.psql(
                &PsqlOptions::sql(
                    PgConnection {
                        port: Some(0),
                        ..PgConnection::default()
                    },
                    "SELECT 1",
                ),
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.psql(&PsqlOptions::sql(PgConnection::default(), "   "), timeout),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(matches!(
            client.initdb(
                &InitDbOptions {
                    data_dir: PathBuf::new(),
                    username: None,
                    auth: None,
                    encoding: None,
                    no_locale: false,
                    extra_args: Vec::new(),
                },
                timeout,
            ),
            Err(ProcessError::InvalidRequest(_))
        ));
        assert!(mem.recorded_requests().is_empty());
    }
}
