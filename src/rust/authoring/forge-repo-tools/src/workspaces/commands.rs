//! Preserve each compiler profile's flags while routing package selectors to their owners.
use super::Inventory;
use crate::{CompilerProfile, RepoToolError};
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) fn route_profiles(
    profiles: Vec<CompilerProfile>,
    inventory: Option<&Inventory>,
) -> Result<Vec<CompilerProfile>, RepoToolError> {
    let Some(inventory) = inventory else {
        return Ok(profiles);
    };
    let mut result = Vec::new();
    for profile in profiles {
        let args = &profile.command;
        let boundary = args.iter().position(|s| s == "--").unwrap_or(args.len());
        let mut common = Vec::new();
        let mut groups = BTreeMap::<&Path, Vec<&str>>::new();
        let mut pos = 0;
        while pos < boundary {
            if args[pos] == "-p" {
                let name = args.get(pos + 1).ok_or_else(|| {
                    RepoToolError::Config("missing compiler profile package".into())
                })?;
                groups.entry(inventory.owner(name)?).or_default().push(name);
                pos += 2;
            } else {
                common.push(args[pos].clone());
                pos += 1;
            }
        }
        if groups.is_empty() {
            for manifest in &inventory.manifests {
                groups.insert(manifest, Vec::new());
            }
        }
        let manifest = common
            .iter()
            .position(|s| s == "--manifest-path")
            .ok_or_else(|| RepoToolError::Config("missing compiler profile manifest".into()))?
            + 1;
        for (owner, pkgs) in groups {
            let mut command = common.clone();
            command[manifest] = owner.display().to_string();
            for pkg in pkgs {
                command.extend(["-p".into(), pkg.into()]);
            }
            command.extend_from_slice(&args[boundary..]);
            let set = owner
                .parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            result.push(CompilerProfile {
                name: format!("{set}/{}", profile.name),
                command,
            });
        }
    }
    Ok(result)
}
