//! Declarative ordering of the existing, versioned Mission Control SQL.

use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse, PostgresSchemaBudget};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

struct Phase {
    name: &'static str,
    database: &'static str,
    role: &'static str,
    skip_if_migration: u32,
    preflight_script: &'static str,
    scripts: &'static [&'static str],
}

forge_macros::render_template!(
    "infrastructure/forge-k8s/resources/mission_control_schema.yaml",
    "infrastructure/forge-k8s/templates/mission_control_schema.tmpl",
    "infrastructure/forge-k8s/resources/mission_control_schema.schema.yaml",
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaAction {
    Check,
    Render(String),
    Apply { pod: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaOutcome {
    Checked,
    Rendered,
    Applied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaReport {
    pub postgres_major: u32,
    pub phases: Vec<String>,
    pub migrations: usize,
    pub held_migrations: Vec<String>,
    pub sql: Option<String>,
    pub outcome: SchemaOutcome,
    /// Catalogue head recorded after the migrate phase returns success.
    /// Omitted from check and render reports. `default` keeps that JSON readable
    /// back into this struct.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_version: Option<u32>,
}

struct RenderedPhase {
    name: &'static str,
    database: &'static str,
    sql: String,
    inlined_scripts: u32,
}

pub struct SchemaTask<K> {
    client: K,
    fs: Arc<dyn FsOps>,
}

impl<K> SchemaTask<K> {
    pub fn new(client: K, fs: Arc<dyn FsOps>) -> Self {
        Self { client, fs }
    }
}

impl<K> Task for SchemaTask<K>
where
    K: IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
{
    type Input = (PathBuf, SchemaAction);
    type Output = SchemaReport;
    type Error = K8sError;

    fn run(&self, (root, action): Self::Input) -> Result<SchemaReport, K8sError> {
        let fs = self.fs.as_ref();
        if DECLARATION_VERSION != 1 || PHASES.is_empty() {
            return Err(invalid(
                "schema declaration requires version 1 and at least one phase",
            ));
        }
        let root = root.as_path();
        let held: BTreeSet<_> = HELD_MIGRATIONS
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        if !held.contains("0055_pg_proxy_cutover.sql") || held.len() != HELD_MIGRATIONS.len() {
            return Err(invalid(
                "the proxy cutover must be held and held migrations must be unique",
            ));
        }
        let mut renderer = Renderer {
            fs,
            root,
            held: &held,
            migrations: BTreeSet::new(),
            inlined_files: 0,
        };
        let mut phase_names = BTreeSet::new();
        let mut rendered = Vec::new();
        for phase in PHASES {
            crate::validation::validate_dns_label("phase", phase.name)?;
            if !phase_names.insert(phase.name) || phase.scripts.is_empty() {
                return Err(invalid(format!("duplicate or empty phase {}", phase.name)));
            }
            if !matches!(
                (phase.database, phase.role),
                ("postgres", "postgres") | ("forge_agent", "forge_agent_owner" | "forge_agent")
            ) {
                return Err(invalid(format!(
                    "invalid database or role for phase {}",
                    phase.name
                )));
            }
            let inlined_before = renderer.inlined_files;
            let mut sql = format!(
                "DO $forge_target$ BEGIN IF current_setting('server_version_num')::integer / 10000 <> {POSTGRES_MAJOR} THEN RAISE EXCEPTION 'schema pipeline requires PostgreSQL {POSTGRES_MAJOR}'; END IF; END $forge_target$;\n"
            );
            if phase.database == "postgres" {
                sql.push_str(
                    "DO $forge_locale$ BEGIN IF NOT EXISTS (SELECT FROM pg_catalog.pg_database WHERE datname = 'template1' AND datcollate IN ('C', 'C.UTF-8', 'C.utf8') AND datctype IN ('C', 'C.UTF-8', 'C.utf8')) THEN RAISE EXCEPTION 'Forge database template requires C or C.UTF-8 locale'; END IF; END $forge_locale$;\n",
                );
            }
            let version = phase.skip_if_migration;
            if version != 0 {
                if phase.database != "forge_agent" {
                    return Err(invalid(
                        "migration skip requires a positive version and the Forge database",
                    ));
                }
                sql.push_str(&format!(
                    "SELECT NOT EXISTS (SELECT FROM forge_agent.schema_migrations WHERE version = {version}) AS forge_run_phase\n\\gset\n\\if :forge_run_phase\n"
                ));
            }
            sql.push_str(&format!("SET ROLE {};\n", phase.role));
            if phase.database == "postgres" {
                // CREATE DATABASE needs autocommit; serialize provisioning for this session.
                sql.push_str("SELECT pg_catalog.pg_advisory_lock(20261111, 1);\n");
            }
            if !phase.preflight_script.is_empty()
                && (phase.name != "migrate"
                    || phase.database != "forge_agent"
                    || phase.role != "forge_agent_owner"
                    || phase.scripts.first() != Some(&phase.preflight_script)
                    || phase.skip_if_migration != 0)
            {
                return Err(invalid(
                    "preflight must select the migration transaction before grants",
                ));
            }
            for script in phase.scripts {
                let path = relative(Path::new(""), Path::new(script))?;
                let offset = sql.len();
                renderer.append(&path, &mut Vec::new(), &mut sql)?;
                if *script == phase.preflight_script {
                    let mut preflight = sql[..offset].to_owned();
                    preflight.push_str("\\set forge_schema_preflight on\n");
                    preflight.push_str(&sql[offset..]);
                    rendered.push(RenderedPhase {
                        name: "preflight",
                        database: phase.database,
                        sql: preflight,
                        inlined_scripts: 0,
                    });
                }
            }
            if version != 0 {
                sql.push_str("\\endif\n");
            }
            rendered.push(RenderedPhase {
                name: phase.name,
                database: phase.database,
                sql,
                inlined_scripts: renderer.inlined_files - inlined_before,
            });
        }
        let files: BTreeSet<_> = fs
            .list_dir(root.join("migrations"))?
            .into_iter()
            .filter(|name| name.ends_with(".sql"))
            .collect();
        let inventoried: BTreeSet<_> = renderer.migrations.union(&held).cloned().collect();
        if files != inventoried {
            let missing: Vec<_> = files.difference(&inventoried).collect();
            let unknown: Vec<_> = inventoried.difference(&files).collect();
            return Err(invalid(format!("migration inventory mismatch (undeclared: {missing:?}, missing files: {unknown:?})")));
        }

        let catalogue_head = catalogue_head(&renderer.migrations)?;
        let mut report = SchemaReport {
            postgres_major: POSTGRES_MAJOR,
            phases: rendered.iter().map(|phase| phase.name.to_owned()).collect(),
            migrations: renderer.migrations.len(),
            held_migrations: HELD_MIGRATIONS
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            sql: None,
            outcome: SchemaOutcome::Checked,
            committed_version: None,
        };
        match action {
            SchemaAction::Check => {}
            SchemaAction::Render(name) => {
                report.outcome = SchemaOutcome::Rendered;
                let phase = rendered
                    .into_iter()
                    .find(|phase| phase.name == name)
                    .ok_or_else(|| invalid(format!("unknown schema phase {name:?}")))?;
                report.sql = Some(phase.sql);
            }
            SchemaAction::Apply { pod } => {
                crate::validation::validate_dns_label("PostgreSQL pod", &pod)?;
                let mut committed = None;
                for phase in rendered {
                    let verify = phase.name.starts_with("verify");
                    let budget = if verify {
                        PostgresSchemaBudget::Verify {
                            scripts: phase.inlined_scripts,
                        }
                    } else {
                        PostgresSchemaBudget::Mutate
                    };
                    let response = match self.client.execute(K3sRequest::PostgresSchema {
                        database: phase.database.into(),
                        pod: pod.clone(),
                        sql: phase.sql.into_bytes(),
                        budget,
                    }) {
                        Ok(response) => response,
                        Err(K8sError::Process(detail)) => {
                            if let Some(version) = committed.filter(|_| verify) {
                                return Err(K8sError::SchemaVerifyIncomplete {
                                    committed_version: version,
                                    phase: phase.name.to_owned(),
                                    detail,
                                });
                            }
                            return Err(K8sError::Process(format!(
                                "schema phase {} failed before migrate commit; nothing committed; {detail}",
                                phase.name
                            )));
                        }
                        Err(err) => return Err(err),
                    };
                    if response.exit_code != 0 {
                        let command = if let Some(version) = committed.filter(|_| verify) {
                            format!(
                                "schema phase {} after migrate committed version {version}",
                                phase.name
                            )
                        } else {
                            format!("schema phase {}", phase.name)
                        };
                        return Err(K8sError::CommandFailed {
                            command,
                            exit_code: response.exit_code,
                            stderr: response.stderr,
                        });
                    }
                    if phase.name == "migrate" {
                        committed = Some(catalogue_head);
                    }
                }
                report.outcome = SchemaOutcome::Applied;
                report.committed_version = Some(committed.ok_or_else(|| {
                    invalid("schema apply finished without a committed migrate phase")
                })?);
            }
        }
        Ok(report)
    }
}

struct Renderer<'a> {
    fs: &'a dyn FsOps,
    root: &'a Path,
    held: &'a BTreeSet<String>,
    migrations: BTreeSet<String>,
    inlined_files: u32,
}

impl Renderer<'_> {
    fn append(
        &mut self,
        path: &Path,
        stack: &mut Vec<PathBuf>,
        output: &mut String,
    ) -> Result<(), K8sError> {
        if stack.len() >= 32 || stack.iter().any(|parent| parent == path) {
            return Err(invalid(format!(
                "cyclic or excessive SQL include at {}",
                path.display()
            )));
        }
        let mut source = self.root.to_path_buf();
        for component in path.components() {
            source.push(component);
            if matches!(
                self.fs.execute(FsRequest::IsSymlink(source.clone()))?,
                FsResponse::Bool(true)
            ) {
                return Err(invalid(format!(
                    "symbolic link in SQL source {}",
                    path.display()
                )));
            }
        }
        if let Some(name) = path.strip_prefix("migrations").ok().and_then(Path::to_str) {
            if self.held.contains(name) {
                return Err(invalid(format!(
                    "held migration {name} appears in the schema pipeline"
                )));
            }
            if !self.migrations.insert(name.into()) {
                return Err(invalid(format!("migration {name} appears more than once")));
            }
        }
        let contents = read(self.fs, &source)?;
        self.inlined_files = self.inlined_files.saturating_add(1);
        stack.push(path.to_path_buf());
        for line in contents.lines() {
            let trimmed = line.trim_start();
            if let Some(include) = trimmed.strip_prefix("\\ir ") {
                let include = relative(
                    path.parent().unwrap_or_else(|| Path::new("")),
                    Path::new(include.trim()),
                )?;
                self.append(&include, stack, output)?;
            } else {
                if trimmed.starts_with('\\')
                    && !matches!(
                        trimmed.split_whitespace().next(),
                        Some("\\set" | "\\gset" | "\\gexec" | "\\if" | "\\else" | "\\endif")
                    )
                {
                    return Err(invalid(format!(
                        "unsupported psql directive in {}",
                        path.display()
                    )));
                }
                output.push_str(line);
                output.push('\n');
            }
        }
        stack.pop();
        Ok(())
    }
}

fn relative(parent: &Path, child: &Path) -> Result<PathBuf, K8sError> {
    let mut path = parent.to_path_buf();
    for component in child.components() {
        match component {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            _ => {
                return Err(invalid(
                    "SQL source must stay within the declaration directory",
                ))
            }
        }
    }
    if path.extension().and_then(|ext| ext.to_str()) != Some("sql")
        || path == Path::new("apply-cutover.sql")
    {
        return Err(invalid(format!(
            "unsupported SQL source {}",
            path.display()
        )));
    }
    Ok(path)
}

fn read(fs: &dyn FsOps, path: &Path) -> Result<String, K8sError> {
    if !fs.is_file(path.to_path_buf())? {
        return Err(invalid(format!("expected a file at {}", path.display())));
    }
    String::from_utf8(fs.read_bytes(path.to_path_buf())?)
        .map_err(|err| K8sError::Parse(format!("{}: {err}", path.display())))
}

fn catalogue_head(migrations: &BTreeSet<String>) -> Result<u32, K8sError> {
    let mut head = None;
    for name in migrations {
        let version = migration_version(name)?;
        head = Some(head.map_or(version, |current: u32| current.max(version)));
    }
    head.ok_or_else(|| invalid("schema catalogue contains no migrations"))
}

fn migration_version(name: &str) -> Result<u32, K8sError> {
    let prefix = name.split('_').next().unwrap_or("");
    if prefix.is_empty() || !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid(format!(
            "migration {name} has no numeric version prefix"
        )));
    }
    prefix
        .parse()
        .map_err(|_| invalid(format!("migration {name} has no numeric version prefix")))
}

fn invalid(message: impl Into<String>) -> K8sError {
    K8sError::Validation(message.into())
}
