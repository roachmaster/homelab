//! Prepare and install a pinned PostgreSQL release through the Helm and filesystem ports.

use crate::config::HelmConfig;
use crate::error::K8sError;
use crate::helm::parse::parse_rendered_documents;
use crate::port::{HelmInstallMode, HelmRequest, HelmResponse};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::{io_client::IoClient, task::Task};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const POSTGRES_NAMESPACE: &str = "database";
const RELEASE: &str = "postgres";
const REPO_NAME: &str = "cloudpirates";
const REPO_URL: &str = "https://cloudpirates-io.github.io/helm-charts";
const CHART: &str = "cloudpirates/postgres";
const DIRECTORY: &str = "postgres-release";
const DATA_FILE: &str = "data.yaml";
const LOCK_FILE: &str = "chart.lock.yaml";
const MANIFEST_FILE: &str = "rendered.yaml";
const DEFAULT_DATA: &str = "\
# PostgreSQL chart overrides for the single-node Homelab cluster.
# The chart generates credentials in a Kubernetes Secret.
auth:
  database: homelab
persistence:
  enabled: true
  storageClass: local-path
  size: 8Gi
service:
  type: ClusterIP
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PostgresAction {
    Plan,
    Install,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostgresReport {
    pub chart: String,
    pub repository: String,
    pub version: String,
    pub app_version: String,
    pub archive_sha256: String,
    pub data_sha256: String,
    pub rendered_sha256: String,
}

#[derive(Deserialize)]
struct SearchResult {
    name: String,
    version: String,
    app_version: String,
}

type Yaml = serde_yaml_ng::Value;

/// One task owns chart selection, staged artifacts, and the ordered preflight.
pub struct PostgresTask<H> {
    config: HelmConfig,
    helm: H,
    fs: Arc<dyn FsOps>,
}

impl<H> PostgresTask<H> {
    pub fn new(config: HelmConfig, helm: H, fs: Arc<dyn FsOps>) -> Self {
        Self { config, helm, fs }
    }
}

impl<H> Task for PostgresTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    type Input = PostgresAction;
    type Output = PostgresReport;
    type Error = K8sError;

    fn run(&self, action: PostgresAction) -> Result<PostgresReport, K8sError> {
        if !self
            .config
            .allowed_namespaces
            .iter()
            .any(|ns| ns == POSTGRES_NAMESPACE)
        {
            return Err(K8sError::Admission(
                "PostgreSQL requires the database namespace".into(),
            ));
        }
        let directory = self.config.chart_root.join(DIRECTORY);
        // Keep paths relative to chart_root for chart requests and use real paths for filesystem IO.
        let FsResponse::Path(stage) = self.fs.execute(FsRequest::CreateTempDir {
            parent: Some(directory.clone()),
            prefix: ".forge-postgres".into(),
        })?
        else {
            return Err(K8sError::Io("expected PostgreSQL staging directory".into()));
        };

        let result = match action {
            PostgresAction::Plan => self.plan(&directory, &stage),
            PostgresAction::Install => self.install(&directory, &stage),
        };
        let cleanup = self.fs.execute(FsRequest::RemoveDirAll(stage));
        let report = result?;
        cleanup?;
        Ok(report)
    }
}

impl<H> PostgresTask<H>
where
    H: IoClient<Request = HelmRequest, Response = HelmResponse, Error = K8sError>,
{
    fn plan(&self, directory: &Path, stage: &Path) -> Result<PostgresReport, K8sError> {
        self.add_repository(stage)?;
        let search = self.helm(
            "helm search repo",
            HelmRequest::SearchRepo {
                chart: CHART.into(),
                workspace: stage.to_path_buf(),
            },
        )?;
        let releases: Vec<SearchResult> = serde_json::from_str(&search)
            .map_err(|err| K8sError::Parse(format!("Helm search results: {err}")))?;
        let release = releases
            .into_iter()
            .find(|entry| entry.name == CHART)
            .ok_or_else(|| {
                K8sError::NotReady(format!("Helm found no stable release for {CHART}"))
            })?;
        let archive = self.pull(stage, &release.version)?;
        let chart = self.chart_path(&archive)?;
        self.helm_install(&chart, None, HelmInstallMode::Inspect)?;
        let defaults = self.helm(
            "helm show values",
            HelmRequest::ShowValues {
                chart: chart.clone(),
            },
        )?;
        let defaults: Yaml = yaml(defaults.as_bytes(), "upstream chart values")?;

        let data_path = directory.join(DATA_FILE);
        let existing_data = self.fs.exists(data_path.clone())?;
        let data = if existing_data {
            self.fs.read_bytes(data_path.clone())?
        } else {
            DEFAULT_DATA.as_bytes().to_vec()
        };
        validate_data(&data, &defaults)?;
        let staged_data = stage.join(DATA_FILE);
        self.fs.write_bytes(staged_data.clone(), data.clone())?;

        let rendered = self.helm(
            "helm template",
            HelmRequest::Template {
                release: RELEASE.into(),
                chart_dir: chart,
                namespace: POSTGRES_NAMESPACE.into(),
                values_files: vec![staged_data],
                set_values: Default::default(),
                set_string_values: Default::default(),
            },
        )?;
        let manifest = public_manifest(&rendered)?;
        let report = PostgresReport {
            chart: CHART.into(),
            repository: REPO_URL.into(),
            version: release.version,
            app_version: release.app_version,
            archive_sha256: hash(&self.fs.read_bytes(archive.clone())?),
            data_sha256: hash(&data),
            rendered_sha256: hash(manifest.as_bytes()),
        };

        if !existing_data {
            self.fs.execute(FsRequest::Rename {
                from: stage.join(DATA_FILE),
                to: data_path,
            })?;
        }
        self.fs.execute(FsRequest::Rename {
            from: archive,
            to: directory.join(archive_name(&report.version)?),
        })?;
        self.publish(stage, directory, MANIFEST_FILE, manifest.into_bytes())?;
        let lock = serde_yaml_ng::to_string(&report)
            .map_err(|err| K8sError::Parse(format!("serialize chart lock: {err}")))?;
        self.publish(stage, directory, LOCK_FILE, lock.into_bytes())?;
        Ok(report)
    }

    fn install(&self, directory: &Path, stage: &Path) -> Result<PostgresReport, K8sError> {
        let report: PostgresReport =
            yaml(&self.fs.read_bytes(directory.join(LOCK_FILE))?, LOCK_FILE)?;
        if report.chart != CHART || report.repository != REPO_URL {
            return Err(K8sError::Validation(
                "unexpected PostgreSQL source in chart lock".into(),
            ));
        }
        let data = self.fs.read_bytes(directory.join(DATA_FILE))?;
        check_hash(DATA_FILE, &data, &report.data_sha256)?;
        let manifest = self.fs.read_bytes(directory.join(MANIFEST_FILE))?;
        check_hash(MANIFEST_FILE, &manifest, &report.rendered_sha256)?;

        let name = archive_name(&report.version)?;
        let cached = directory.join(&name);
        let archive = stage.join(name);
        if self.fs.exists(cached.clone())? {
            self.fs.execute(FsRequest::CopyFile {
                from: cached,
                to: archive.clone(),
            })?;
        } else {
            self.add_repository(stage)?;
            self.pull(stage, &report.version)?;
        }
        check_hash(
            "chart archive",
            &self.fs.read_bytes(archive.clone())?,
            &report.archive_sha256,
        )?;
        let chart = self.chart_path(&archive)?;
        let defaults = self.helm(
            "helm show values",
            HelmRequest::ShowValues {
                chart: chart.clone(),
            },
        )?;
        validate_data(&data, &yaml(defaults.as_bytes(), "upstream chart values")?)?;
        let staged_data = stage.join(DATA_FILE);
        self.fs.write_bytes(staged_data.clone(), data)?;
        let values = self.chart_path(&staged_data)?;
        self.helm_install(&chart, Some(values.clone()), HelmInstallMode::Preflight)?;
        self.helm_install(&chart, Some(values), HelmInstallMode::Apply)?;
        Ok(report)
    }

    fn add_repository(&self, stage: &Path) -> Result<(), K8sError> {
        self.helm(
            "helm repo add",
            HelmRequest::RepoAdd {
                name: REPO_NAME.into(),
                url: REPO_URL.into(),
                workspace: stage.to_path_buf(),
            },
        )?;
        Ok(())
    }

    fn pull(&self, stage: &Path, version: &str) -> Result<PathBuf, K8sError> {
        let name = archive_name(version)?;
        self.helm(
            "helm pull",
            HelmRequest::Pull {
                chart: CHART.into(),
                version: version.into(),
                workspace: stage.to_path_buf(),
            },
        )?;
        Ok(stage.join(name))
    }

    fn chart_path(&self, path: &Path) -> Result<PathBuf, K8sError> {
        path.strip_prefix(&self.config.chart_root)
            .map(Path::to_path_buf)
            .map_err(|_| K8sError::Validation("chart artifact is outside chart_root".into()))
    }

    fn helm_install(
        &self,
        chart: &Path,
        values_file: Option<PathBuf>,
        mode: HelmInstallMode,
    ) -> Result<(), K8sError> {
        self.helm(
            "helm install",
            HelmRequest::Install {
                release: RELEASE.into(),
                chart: chart.to_path_buf(),
                namespace: POSTGRES_NAMESPACE.into(),
                values_file,
                mode,
            },
        )?;
        Ok(())
    }

    fn helm(&self, command: &str, request: HelmRequest) -> Result<String, K8sError> {
        let response = self.helm.execute(request)?;
        if response.exit_code != 0 {
            return Err(K8sError::CommandFailed {
                command: command.into(),
                exit_code: response.exit_code,
                stderr: response.stderr,
            });
        }
        Ok(response.stdout)
    }

    fn publish(
        &self,
        stage: &Path,
        directory: &Path,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<(), K8sError> {
        let from = stage.join(name);
        self.fs.write_bytes(from.clone(), bytes)?;
        self.fs.execute(FsRequest::Rename {
            from,
            to: directory.join(name),
        })?;
        Ok(())
    }
}

fn archive_name(version: &str) -> Result<String, K8sError> {
    let segment = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if version.len() > 64 || version.split('.').count() != 3 || !version.split('.').all(segment) {
        return Err(K8sError::Validation(format!(
            "invalid stable chart version {version:?}"
        )));
    }
    Ok(format!("postgres-{version}.tgz"))
}

fn yaml<T: serde::de::DeserializeOwned>(bytes: &[u8], name: &str) -> Result<T, K8sError> {
    serde_yaml_ng::from_slice(bytes).map_err(|err| K8sError::Parse(format!("{name}: {err}")))
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn check_hash(name: &str, bytes: &[u8], expected: &str) -> Result<(), K8sError> {
    if hash(bytes) != expected {
        return Err(K8sError::Validation(format!(
            "{name} does not match the chart lock; run postgres-plan to review new inputs"
        )));
    }
    Ok(())
}

fn validate_data(data: &[u8], defaults: &Yaml) -> Result<(), K8sError> {
    let data: Yaml = yaml(data, DATA_FILE)?;
    // Only publish non-secret overrides supported by this deployment profile.
    let keys = [
        ("auth", &["database"][..]),
        ("persistence", &["enabled", "storageClass", "size"][..]),
        ("service", &["type"][..]),
    ];
    if data.as_mapping().map(|map| map.len()) != Some(keys.len()) {
        return Err(K8sError::Validation(
            "unexpected sections in PostgreSQL data.yaml".into(),
        ));
    }
    for (section, fields) in keys {
        let values = &data[section];
        if values.as_mapping().map(|map| map.len()) != Some(fields.len()) {
            return Err(K8sError::Validation(format!(
                "unexpected overrides in {section}"
            )));
        }
        for field in fields {
            let upstream = &defaults[section][*field];
            let value = &values[*field];
            if !(upstream.is_string() && value.is_string() || upstream.is_bool() && value.is_bool())
            {
                return Err(K8sError::Validation(format!(
                    "unsupported PostgreSQL chart value {section}.{field}"
                )));
            }
        }
    }
    if data["persistence"]["enabled"].as_bool() != Some(true)
        || data["service"]["type"].as_str() != Some("ClusterIP")
    {
        return Err(K8sError::Validation(
            "PostgreSQL requires persistence and a ClusterIP service".into(),
        ));
    }
    if ["password", "existingSecret"]
        .iter()
        .any(|key| defaults["auth"][*key].as_str() != Some(""))
    {
        return Err(K8sError::Validation(
            "chart must generate its own PostgreSQL credentials".into(),
        ));
    }
    Ok(())
}

fn public_manifest(rendered: &str) -> Result<String, K8sError> {
    let mut manifest =
        "# Rendered by forge-k8s. Kubernetes Secret documents are omitted.\n".to_string();
    let mut stateful_set = false;
    for doc in parse_rendered_documents(rendered)? {
        match doc["kind"].as_str() {
            Some("Secret") => continue,
            Some("StatefulSet") => stateful_set = true,
            _ => {}
        }
        manifest.push_str("---\n");
        manifest.push_str(
            &serde_yaml_ng::to_string(&doc).map_err(|err| K8sError::Parse(err.to_string()))?,
        );
    }
    if !stateful_set {
        return Err(K8sError::Validation(
            "chart did not render a PostgreSQL StatefulSet".into(),
        ));
    }
    Ok(manifest)
}

#[cfg(test)]
#[path = "postgres_test.rs"]
mod tests;
