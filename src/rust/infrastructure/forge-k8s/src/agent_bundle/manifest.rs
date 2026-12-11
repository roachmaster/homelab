//! Validate publisher-selected paths before copying anything into the agent PVC.
use crate::{error::K8sError, mcp_release::invalid};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path};

pub(super) fn token(value: &str) -> bool {
    value.len() <= 128
        && value
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
pub(super) fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Codex client and `codex-code-mode-host` ship as one pair.
/// The live distribution pair is 0.175.0; a client-only tree is not a bundle.
pub(super) const CODEX_PAIR_VERSION: &str = "0.175.0";
pub(super) const CODEX_COMPANION: &str = "bin/codex-code-mode-host";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub path: String,
    pub sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub version: String,
    pub agent: String,
    pub files: Vec<Entry>,
}
impl Manifest {
    pub fn parse(bytes: &[u8], agent: &str) -> Result<Self, K8sError> {
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|_| invalid("invalid proxy bundle manifest"))?;
        if manifest.agent != agent || !token(&manifest.version) || manifest.files.len() > 256 {
            return Err(invalid(
                "invalid proxy version, file count or agent identity",
            ));
        }
        let mut names = BTreeSet::new();
        for f in &manifest.files {
            if f.path.len() > 512
                || !f.path.starts_with("bin/")
                || !f.path.split('/').all(token)
                || !digest(&f.sha256)
                || !names.insert(f.path.as_str())
            {
                return Err(invalid("invalid or duplicate bundle entry"));
            }
        }
        let codex_pair_incomplete = agent == "codex"
            && (CODEX_PAIR_VERSION != "0.175.0" || !names.contains(CODEX_COMPANION));
        if !names.contains("bin/forge-workspace-job")
            || !names.contains("bin/forge-agent-proxy")
            || !names.contains(format!("bin/{agent}").as_str())
            || codex_pair_incomplete
            || names.iter().any(|name| {
                Path::new(name)
                    .ancestors()
                    .skip(1)
                    .any(|p| names.contains(p.to_str().unwrap()))
            })
        {
            return Err(invalid(
                "bundle has missing executables or overlapping paths",
            ));
        }
        Ok(manifest)
    }
}
