//! Route explicit Cargo feature selectors across virtual workspaces.
use super::{violation, Inventory, Member};
use crate::{RepoProcRequest, RepoProcResponse, RepoToolError};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn dependency_alias(dep: &Value) -> Option<&str> {
    dep["rename"].as_str().or_else(|| dep["name"].as_str())
}

fn matches_dependency(member: &Member, name: &str, optional_only: bool) -> bool {
    member.package["dependencies"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|dep| {
            dependency_alias(dep) == Some(name) && (!optional_only || dep["optional"] == true)
        })
}

impl Inventory {
    pub(crate) fn feature_rows(
        &self,
        input: &str,
    ) -> Result<Vec<(PathBuf, String)>, RepoToolError> {
        let mut rows = BTreeMap::<&Path, BTreeSet<String>>::new();
        for token in input
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
        {
            let mut matched = false;
            if let Some((dependency, feature)) = token.split_once('/') {
                let name = dependency.strip_suffix('?').unwrap_or(dependency);
                if name.is_empty() || feature.is_empty() || feature.contains('/') {
                    return Err(RepoToolError::Config(format!(
                        "invalid Cargo feature selector {token:?}"
                    )));
                }
                // Cargo also interprets member/feature as a dependency feature in any
                // selected package declaring that alias. Preserve weak '?' exactly.
                for (package, member) in &self.members {
                    if (package == name
                        && (member.package["features"].get(feature).is_some()
                            || matches_dependency(member, feature, true)))
                        || matches_dependency(member, name, false)
                    {
                        rows.entry(&member.owner)
                            .or_default()
                            .insert(token.to_owned());
                        matched = true;
                    }
                }
            } else {
                let mut matches = BTreeMap::<&Path, Vec<&str>>::new();
                for (name, member) in &self.members {
                    if member.package["features"].get(token).is_some() {
                        matches.entry(&member.owner).or_default().push(name);
                    } else if matches_dependency(member, token, true) {
                        // dep:alias suppresses Cargo's implicit same-name feature. Cargo
                        // reports that error even if a different member declares the name.
                        return Err(violation(
                            &member.owner,
                            format!("package {name} has no public feature {token:?}"),
                        ));
                    }
                }
                for (owner, names) in matches {
                    matched = true;
                    let row = rows.entry(owner).or_default();
                    // Replacing a bare selector with pkg/feature can enable an
                    // otherwise inactive dependency named pkg. Keep the bare spelling
                    // when any selected package in this peer declares such an alias.
                    let collision = self
                        .members
                        .values()
                        .filter(|m| m.owner == owner)
                        .any(|m| names.iter().any(|name| matches_dependency(m, name, false)));
                    if collision {
                        row.insert(token.to_owned());
                    } else {
                        row.extend(names.into_iter().map(|name| format!("{name}/{token}")));
                    }
                }
            }
            if !matched {
                return Err(RepoToolError::Config(format!(
                    "no shipping package or dependency matches Cargo feature {token:?}"
                )));
            }
        }
        Ok(self
            .manifests
            .iter()
            .map(|manifest| {
                let features = rows
                    .remove(manifest.as_path())
                    .unwrap_or_default()
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join(",");
                (manifest.clone(), features)
            })
            .collect())
    }
}

/// Cargo validates selected versions and dependency features, including weak features
/// on optional dependencies. No build commands run until every row has validated.
pub(crate) fn validate_rows<P>(proc: &P, rows: &[(PathBuf, String)]) -> Result<(), RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    for (manifest, features) in rows.iter().filter(|(_, features)| !features.is_empty()) {
        let args = [
            "tree",
            "--manifest-path",
            manifest
                .to_str()
                .ok_or_else(|| violation(manifest, "not a UTF-8 manifest path"))?,
            "--workspace",
            "--offline",
            "--locked",
            "--no-default-features",
            "--depth",
            "0",
            "--features",
            features,
        ];
        let response = proc.execute(RepoProcRequest::captured(
            "cargo",
            args.into_iter().map(String::from).collect(),
        ))?;
        if response.exit_code != 0 {
            return Err(violation(
                manifest,
                format!(
                    "Cargo rejected features {features:?}: {}",
                    response.stderr_str().trim()
                ),
            ));
        }
    }
    Ok(())
}
