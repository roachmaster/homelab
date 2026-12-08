//! Shipping workspace discovery and declared cross-workspace dependency policy.
use crate::ast_graph::run_cargo_metadata;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

const SETS: &[&str] = &[
    "kernel",
    "ci",
    "ui",
    "ide",
    "runtime",
    "game",
    "authoring",
    "infrastructure",
    "interfaces",
    "applications",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    workspaces: Vec<String>,
}

fn violation(path: &Path, message: impl std::fmt::Display) -> RepoToolError {
    RepoToolError::Violation(format!("{}: {message}", path.display()))
}
pub(crate) fn file<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsFile(path.to_owned()))? {
        RepoFsResponse::Bool(yes) => Ok(yes),
        _ => Err(RepoToolError::Io("unexpected IsFile response".into())),
    }
}

/// Cheap layout discovery for bootstrap callers that haven't fetched dependencies yet.
pub fn manifests<F>(fs: &F, root: &Path) -> Result<Vec<PathBuf>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let manifest = root.join("Cargo.toml");
    let path = root.join("workspaces.yaml");
    let legacy = file(fs, &manifest)?;
    if legacy && !file(fs, &path)? {
        return Ok(vec![manifest]);
    }
    let RepoFsResponse::Bytes(bytes) = fs.execute(RepoFsRequest::ReadBytes(path.clone()))? else {
        return Err(violation(&path, "expected workspace index bytes"));
    };
    let index: Index = serde_yaml_ng::from_slice(&bytes).map_err(|e| violation(&path, e))?;
    let mut seen = BTreeSet::new();
    for set in &index.workspaces {
        if !SETS.contains(&set.as_str()) || !seen.insert(set.as_str()) {
            return Err(violation(
                &path,
                format!("unknown or duplicate workspace {set}"),
            ));
        }
    }
    for set in SETS {
        if !seen.contains(set) {
            return Err(violation(&path, format!("missing workspace {set}")));
        }
    }
    if legacy {
        for set in &index.workspaces {
            let peer = root.join(set).join("Cargo.toml");
            if file(fs, &peer)? {
                return Err(violation(
                    &manifest,
                    format!("single-root manifest coexists with {}", peer.display()),
                ));
            }
        }
        return Ok(vec![manifest]);
    }
    let RepoFsResponse::Entries(entries) = fs.execute(RepoFsRequest::ListDir(root.into()))? else {
        return Err(violation(root, "unexpected directory inventory"));
    };
    for name in entries {
        if !seen.contains(name.as_str()) {
            let unindexed = root.join(name).join("Cargo.toml");
            if file(fs, &unindexed)? {
                return Err(violation(
                    &unindexed,
                    "unknown workspace outside shipping index",
                ));
            }
        }
    }
    let mut paths = Vec::new();
    for name in index.workspaces {
        let path = root.join(name).join("Cargo.toml");
        if !file(fs, &path)? {
            return Err(violation(&path, "indexed workspace manifest is missing"));
        }
        paths.push(path);
    }
    Ok(paths)
}

pub(crate) struct Member {
    pub(crate) owner: PathBuf,
    set: String,
    pub(crate) package: Value,
}
pub(crate) struct Inventory {
    pub(crate) members: BTreeMap<String, Member>,
    pub(crate) manifests: Vec<PathBuf>,
    pub(crate) targets: BTreeMap<PathBuf, PathBuf>,
}

impl Inventory {
    pub(crate) fn load<P>(
        proc: &P,
        root: &Path,
        manifests: Vec<PathBuf>,
    ) -> Result<Self, RepoToolError>
    where
        P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
    {
        let mut members = BTreeMap::new();
        let mut targets = BTreeMap::new();
        for manifest in &manifests {
            let meta = run_cargo_metadata(proc, manifest).map_err(|e| violation(manifest, e))?;
            let owner_root = manifest
                .parent()
                .ok_or_else(|| violation(manifest, "missing workspace parent"))?;
            if meta["workspace_root"].as_str().map(Path::new) != Some(owner_root) {
                return Err(violation(manifest, "Cargo returned another workspace root"));
            }
            let directory = meta["target_directory"]
                .as_str()
                .ok_or_else(|| violation(manifest, "missing Cargo target_directory"))?;
            targets.insert(manifest.clone(), PathBuf::from(directory));
            let packages = meta["packages"]
                .as_array()
                .ok_or_else(|| violation(manifest, "missing packages"))?;
            let ids = meta["workspace_members"]
                .as_array()
                .ok_or_else(|| violation(manifest, "missing workspace_members"))?;
            if ids.is_empty() {
                return Err(violation(manifest, "no workspace members"));
            }
            for id in ids {
                let id = id
                    .as_str()
                    .ok_or_else(|| violation(manifest, "invalid member ID"))?;
                let mut records = packages.iter().filter(|p| p["id"].as_str() == Some(id));
                let pkg = records
                    .next()
                    .ok_or_else(|| violation(manifest, format!("missing member {id}")))?;
                if records.next().is_some() {
                    return Err(violation(manifest, format!("ambiguous member {id}")));
                }
                let name = pkg["name"]
                    .as_str()
                    .ok_or_else(|| violation(manifest, "missing package name"))?;
                let path = Path::new(
                    pkg["manifest_path"]
                        .as_str()
                        .ok_or_else(|| violation(manifest, "missing manifest_path"))?,
                );
                let parts = path
                    .strip_prefix(root)
                    .ok()
                    .map(|p| p.components().collect::<Vec<_>>())
                    .unwrap_or_default();
                let [Component::Normal(set), Component::Normal(_), Component::Normal(file)] =
                    parts.as_slice()
                else {
                    return Err(violation(
                        path,
                        "shipping member must belong to an indexed set",
                    ));
                };
                let set = set.to_str().unwrap_or_default();
                if *file != "Cargo.toml"
                    || !SETS.contains(&set)
                    || (owner_root != root && owner_root != root.join(set))
                {
                    return Err(violation(
                        path,
                        format!("foreign or unknown workspace in {}", manifest.display()),
                    ));
                }
                if let Some(old) = members.insert(
                    name.to_owned(),
                    Member {
                        owner: manifest.clone(),
                        set: set.into(),
                        package: pkg.clone(),
                    },
                ) {
                    return Err(violation(
                        path,
                        format!(
                            "duplicate owner of {name}: {} and {}",
                            old.owner.display(),
                            manifest.display()
                        ),
                    ));
                }
            }
        }
        let inventory = Self {
            members,
            manifests,
            targets,
        };
        inventory.validate_edges()?;
        Ok(inventory)
    }
    pub(crate) fn owner(&self, package: &str) -> Result<&Path, RepoToolError> {
        self.members
            .get(package)
            .map(|m| m.owner.as_path())
            .ok_or_else(|| {
                violation(
                    &self.manifests[0],
                    format!("unknown shipping package {package}"),
                )
            })
    }
    fn validate_edges(&self) -> Result<(), RepoToolError> {
        for member in self.members.values() {
            let path = Path::new(
                member.package["manifest_path"]
                    .as_str()
                    .expect("checked member path"),
            );
            for dep in member.package["dependencies"]
                .as_array()
                .ok_or_else(|| violation(path, "missing dependencies"))?
            {
                let Some(local) = dep["path"].as_str() else {
                    continue;
                };
                let to = self
                    .members
                    .get(dep["name"].as_str().unwrap_or(""))
                    .ok_or_else(|| violation(path, format!("unowned local dependency {local}")))?;
                if Path::new(local).join("Cargo.toml")
                    != Path::new(
                        to.package["manifest_path"]
                            .as_str()
                            .expect("checked member path"),
                    )
                {
                    return Err(violation(
                        path,
                        format!("dependency at {local} has a different shipping owner"),
                    ));
                }
                if dep["kind"] == "dev" || member.set == to.set {
                    continue;
                }
                let pair = (member.set.as_str(), to.set.as_str());
                let optional_only = matches!(
                    pair,
                    ("infrastructure", "runtime")
                        | ("interfaces", "ci" | "runtime")
                        | ("applications", "ide" | "runtime")
                );
                let required = to.set == "kernel"
                    || matches!(
                        pair,
                        ("runtime", "ci")
                            | ("game", "ui")
                            | ("authoring", "ide")
                            | ("infrastructure", "ci")
                            | ("applications", "ui" | "game")
                    );
                if !(required || optional_only && dep["optional"].as_bool() == Some(true)) {
                    return Err(violation(
                        path,
                        format!(
                            "{} -> {} is {}",
                            member.set,
                            to.set,
                            if optional_only {
                                "exclusively optional"
                            } else {
                                "a forbidden production edge"
                            }
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Preserve ordinary Cargo behavior for the existing root and older standalone fixtures.
pub(crate) fn peers<F, P>(fs: &F, proc: &P, root: &Path) -> Result<Option<Inventory>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    if file(fs, &root.join("Cargo.toml"))? || !file(fs, &root.join("workspaces.yaml"))? {
        return Ok(None);
    }
    Inventory::load(proc, root, manifests(fs, root)?).map(Some)
}

pub(crate) fn manifest_for(
    peers: Option<&Inventory>,
    root: &Path,
    name: &str,
) -> Result<PathBuf, RepoToolError> {
    match peers {
        Some(index) => index.owner(name).map(Path::to_owned),
        None => Ok(root.join("Cargo.toml")),
    }
}

mod commands;
mod features;
pub(crate) mod locks;
pub(crate) use commands::route_profiles;
pub(crate) use features::validate_rows;

#[cfg(test)]
mod tests;
