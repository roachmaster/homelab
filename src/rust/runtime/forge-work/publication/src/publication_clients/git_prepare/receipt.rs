use crate::worker::review_ports::ReviewSnapshot;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::super::git_repo::*;
use super::super::snapshot::*;
use super::super::*;
use super::platform::nix_uid;

impl GitRepositoryProvider {
    /// The branch-first receipt path: an existing prepared
    /// source is re-verified, never silently upgraded into
    /// another candidate.
    pub(in crate::publication::publication_clients) fn prepared_receipt(
        &mut self,
        directory: &Path,
        prepared: &Path,
        identity: &Value,
        snapshot: &ReviewSnapshot,
    ) -> ProviderResult<(PathBuf, String)> {
        let raw = crate::publication::durable_files::read_private(prepared, 65536, Some(nix_uid()))
            .map_err(ProviderError::Other)?;
        let receipt: Value = crate::publication::strict_json::strict_parse(&raw)
            .map_err(|error| ProviderError::Other(error.to_string()))?;
        let state_changed =
            || ProviderError::from(PublicationError::new("publication_state_changed"));
        if receipt.get("identity") != Some(identity) {
            return Err(state_changed());
        }
        let head = text_of(&receipt, "candidate_commit").to_string();
        let main = text_of(&receipt, "expected_main").to_string();
        if !is_sha(&head) || !is_sha(&main) {
            return Err(state_changed());
        }
        let repository = directory.join("repository");
        let tested = directory.join("repository.tested");
        let selected = if directory.join("local-seed-install.json").exists() && tested.exists() {
            tested
        } else {
            repository
        };
        if is_symlink(&selected) || !selected.is_dir() {
            return Err(state_changed());
        }
        self.verify(&selected, &head)?;
        let mut expected: BTreeMap<String, [String; 2]> = BTreeMap::new();
        for entry in &snapshot.files {
            let mode = if entry.kind == "link" {
                "120000"
            } else if entry.executable {
                "100755"
            } else {
                "100644"
            };
            let mut blob = Vec::new();
            blob.extend_from_slice(format!("blob {}\0", entry.data.len()).as_bytes());
            blob.extend_from_slice(&entry.data);
            expected.insert(
                entry.path.clone(),
                [
                    mode.to_string(),
                    crate::worker::review_candidate::sha1_hex(&blob),
                ],
            );
        }
        let version = receipt.get("version").cloned().unwrap_or(Value::Null);
        let version_number = version.as_i64();
        let authored = if version_number == Some(1) {
            head.clone()
        } else {
            text_of(&receipt, "authored_commit").to_string()
        };
        if !matches!(version_number, Some(1) | Some(2)) || !is_sha(&authored) {
            return Err(state_changed());
        }
        let actual = self.tree_entries(&selected, &authored)?;
        if actual != expected
            || self.git_text(Some(&selected), &["rev-parse", "FETCH_HEAD"], false, 60.0)? != main
        {
            return Err(state_changed());
        }
        if version_number == Some(2) {
            let integration = text_of(&receipt, "integration");
            if !["current-main-three-way-v1", "trunk-rebase-v1"].contains(&integration)
                || self.git_text(
                    Some(&selected),
                    &["rev-parse", &format!("{authored}^{{tree}}")],
                    false,
                    60.0,
                )? != text_of(&receipt, "authored_tree")
                || self.git_text(
                    Some(&selected),
                    &["rev-parse", &format!("{head}^{{tree}}")],
                    false,
                    60.0,
                )? != text_of(&receipt, "candidate_tree")
            {
                return Err(state_changed());
            }
            if integration == "current-main-three-way-v1" {
                self.git(
                    Some(&selected),
                    &["merge-base", "--is-ancestor", &authored, &head],
                    false,
                    60.0,
                )?;
            }
            self.git(
                Some(&selected),
                &["merge-base", "--is-ancestor", &main, &head],
                false,
                60.0,
            )?;
            let paths_value = receipt
                .get("conflict_paths")
                .and_then(Value::as_array)
                .ok_or_else(state_changed)?;
            if paths_value.len() > 32 || paths_value.iter().any(|path| !path.is_string()) {
                return Err(state_changed());
            }
            let paths: Vec<String> = paths_value
                .iter()
                .map(|path| path.as_str().unwrap_or_default().to_string())
                .collect();
            for path in &paths {
                safe_relative(path)?;
            }
            if !paths.is_empty() {
                return Err(PublicationError::Conflict(SourceConflict {
                    repository: selected,
                    candidate_commit: head,
                    authored_commit: authored,
                    integration_base: main,
                    conflict_paths: paths,
                })
                .into());
            }
        }
        Ok((selected, head))
    }

    pub(in crate::publication::publication_clients) fn tree_entries(
        &mut self,
        repository: &Path,
        head: &str,
    ) -> ProviderResult<BTreeMap<String, [String; 2]>> {
        let raw = self.git(
            Some(repository),
            &["ls-tree", "-r", "-z", "--full-tree", head],
            false,
            60.0,
        )?;
        let mut result = BTreeMap::new();
        for row in raw.split(|byte| *byte == 0) {
            if row.is_empty() {
                continue;
            }
            let tab = row
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| ProviderError::Other("malformed ls-tree row".to_string()))?;
            let descriptor = std::str::from_utf8(&row[..tab])
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            let mut parts = descriptor.split(' ');
            let mode = parts.next().unwrap_or_default().to_string();
            let kind = parts.next().unwrap_or_default();
            let blob = parts.next().unwrap_or_default().to_string();
            if kind != "blob" {
                return Err(PublicationError::new("publication_state_changed").into());
            }
            let path = String::from_utf8(row[tab + 1..].to_vec())
                .map_err(|error| ProviderError::Other(error.to_string()))?;
            result.insert(path, [mode, blob]);
        }
        Ok(result)
    }
}
