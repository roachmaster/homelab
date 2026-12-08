//! Merge exact LCOV source lines across the sealed candidate's shipping workspaces.
use super::workspace_measurement::{counts, measured_path};
use crate::verifier::{filesystem::digest, source::SealedSource, ActionRequest};
use forge_ci_common::{release_inputs::WorkspaceFiles, strict_json::strict_parse};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{self, Write};
use std::path::Path;

type Lines = BTreeMap<u32, bool>;

#[derive(Serialize)]
struct PeerReport {
    manifest_path: String,
    object_inventory_sha256: String,
    raw_profiles_sha256: String,
    summary_sha256: String,
    lcov_sha256: String,
}

pub(super) struct LineUnion<'a> {
    source: &'a Path,
    sources: HashSet<&'a str>,
    manifests: &'a BTreeMap<String, WorkspaceFiles>,
    reports: BTreeMap<String, PeerReport>,
    lines: BTreeMap<&'a str, Lines>,
}

impl<'a> LineUnion<'a> {
    pub(super) fn new(
        layout: &'a SealedSource,
        manifests: &'a BTreeMap<String, WorkspaceFiles>,
    ) -> Self {
        Self::from_checkout(&layout.source, &layout.paths, manifests)
    }

    pub(super) fn from_checkout(
        source: &'a Path,
        paths: &'a [String],
        manifests: &'a BTreeMap<String, WorkspaceFiles>,
    ) -> Self {
        Self {
            source,
            sources: paths.iter().map(String::as_str).collect(),
            manifests,
            reports: BTreeMap::new(),
            lines: BTreeMap::new(),
        }
    }

    /// Both exports come from the same workspace, fresh profiles and unchanged
    /// objects. The JSON identity and file inventory authenticate the LCOV stream
    /// (LCOV by itself does not record an invoking manifest).
    pub(super) fn add(
        &mut self,
        name: &str,
        objects: String,
        profiles: String,
        summary: &[u8],
        lcov: &[u8],
    ) -> Result<(), String> {
        if !self.manifests.contains_key(name) || self.reports.contains_key(name) {
            return Err("unexpected_coverage_workspace".into());
        }
        let manifest_path = format!("src/rust/{name}/Cargo.toml");
        let manifest = self.source.join(&manifest_path);
        let report = strict_parse(summary).map_err(|_| "invalid_llvm_report")?;
        if report["type"] != "llvm.coverage.json.export"
            || report["cargo_llvm_cov"]["version"] != "0.9.2"
            || report["cargo_llvm_cov"]["manifest_path"].as_str() != manifest.to_str()
        {
            return Err("wrong_workspace_report".into());
        }
        let [data] = report["data"]
            .as_array()
            .ok_or("missing_coverage_data")?
            .as_slice()
        else {
            return Err("ambiguous_coverage_data".into());
        };
        let mut files = BTreeMap::new();
        let mut totals = (0_u64, 0_u64);
        for item in data["files"].as_array().ok_or("missing_coverage_files")? {
            let path = self.source(&item["filename"])?;
            let (hit, total) = counts(&item["summary"]["lines"])?;
            if files.insert(path, (hit, total)).is_some() {
                return Err("ambiguous_coverage_source".into());
            }
            totals.0 = totals.0.checked_add(hit).ok_or("coverage_count_overflow")?;
            totals.1 = totals
                .1
                .checked_add(total)
                .ok_or("coverage_count_overflow")?;
        }
        if totals.1 == 0 || counts(&data["totals"]["lines"])? != totals {
            return Err("coverage_totals_disagree".into());
        }
        // Parse and validate the entire export before altering the union.
        let parsed = self.parse_lcov(lcov, files)?;
        for (path, lines) in parsed {
            let combined = self.lines.entry(path).or_default();
            for (line, covered) in lines {
                *combined.entry(line).or_default() |= covered;
            }
        }
        self.reports.insert(
            name.into(),
            PeerReport {
                manifest_path,
                object_inventory_sha256: objects,
                raw_profiles_sha256: profiles,
                summary_sha256: digest(summary),
                lcov_sha256: digest(lcov),
            },
        );
        Ok(())
    }

    fn source(&self, file: &Value) -> Result<&'a str, String> {
        measured_path(
            file.as_str().ok_or("missing_coverage_filename")?,
            self.source,
            &self.sources,
        )
    }

    fn parse_lcov(
        &self,
        lcov: &[u8],
        mut expected: BTreeMap<&'a str, (u64, u64)>,
    ) -> Result<BTreeMap<&'a str, Lines>, String> {
        let mut parsed = BTreeMap::new();
        let mut file = None;
        let mut lines = Lines::new();
        let mut found = None;
        let mut hit = None;
        for row in std::str::from_utf8(lcov)
            .map_err(|_| "invalid_lcov_utf8")?
            .lines()
        {
            if let Some(name) = row.strip_prefix("SF:") {
                if file.is_some() {
                    return Err("unterminated_lcov_record".into());
                }
                let source = measured_path(name, self.source, &self.sources)?;
                if !expected.contains_key(source) {
                    return Err("unexpected_lcov_file".into());
                }
                file = Some(source);
            } else if row == "end_of_record" {
                let path = file.take().ok_or("unexpected_lcov_record")?;
                let summary = expected.remove(path).ok_or("unexpected_lcov_file")?;
                if (hit.take(), found.take()) != (Some(summary.0), Some(summary.1))
                    || (lines.is_empty() && summary.1 != 0)
                {
                    return Err("lcov_summary_disagrees".into());
                }
                // LLVM's LF/LH (and its JSON summary) count lines per function;
                // DA records carry distinct physical source line identities.
                parsed.insert(path, std::mem::take(&mut lines));
            } else {
                if file.is_none() {
                    return Err("unexpected_lcov_record".into());
                }
                let (key, value) = row.split_once(':').ok_or("invalid_lcov_record")?;
                match key {
                    "DA" => {
                        let (line, count) = value.split_once(',').ok_or("invalid_lcov_line")?;
                        let line: u32 = line.parse().map_err(|_| "invalid_lcov_line")?;
                        let count: u64 = count.parse().map_err(|_| "invalid_lcov_line")?;
                        if line == 0 || lines.insert(line, count > 0).is_some() {
                            return Err("ambiguous_lcov_line".into());
                        }
                    }
                    "LF" | "LH" => {
                        let slot = if key == "LF" { &mut found } else { &mut hit };
                        if slot
                            .replace(value.parse().map_err(|_| "invalid_lcov_count")?)
                            .is_some()
                        {
                            return Err("repeated_lcov_count".into());
                        }
                    }
                    "FNF" | "FNH" | "BRF" | "BRH" => {
                        value.parse::<u64>().map_err(|_| "invalid_lcov_count")?;
                    }
                    _ => return Err("unexpected_lcov_field".into()),
                }
            }
        }
        if file.is_some() || !expected.is_empty() {
            return Err("missing_lcov_file".into());
        }
        Ok(parsed)
    }

    pub(super) fn finish(self, request: &ActionRequest) -> Result<(u64, u64, Vec<u8>), String> {
        let (covered, measured, mut evidence) = self.evidence()?;
        evidence["action_id"] = serde_json::json!(request.action_id);
        evidence["candidate_commit"] = serde_json::json!(request.candidate_commit);
        evidence["candidate_tree"] = serde_json::json!(request.candidate_tree);
        let raw = serde_json::to_vec(&evidence).map_err(|_| "coverage_evidence_encode_failed")?;
        Ok((covered, measured, raw))
    }

    pub(super) fn write_lcov(&self, mut output: impl Write) -> io::Result<()> {
        for (path, lines) in &self.lines {
            writeln!(output, "SF:{path}")?;
            for (line, hit) in lines {
                writeln!(output, "DA:{line},{}", u8::from(*hit))?;
            }
            writeln!(output, "LF:{}", lines.len())?;
            writeln!(output, "LH:{}", lines.values().filter(|hit| **hit).count())?;
            writeln!(output, "end_of_record")?;
        }
        output.flush()
    }

    pub(super) fn evidence(self) -> Result<(u64, u64, Value), String> {
        if self.manifests.is_empty() || self.reports.keys().ne(self.manifests.keys()) {
            return Err("missing_peer_coverage_report".into());
        }
        let mut measured = 0u64;
        let mut covered = 0u64;
        #[derive(Serialize)]
        struct SourceLines {
            executable: BTreeSet<u32>,
            covered: BTreeSet<u32>,
        }
        let files: BTreeMap<_, _> = self
            .lines
            .into_iter()
            .map(|(path, lines)| {
                let hits: BTreeSet<_> = lines
                    .iter()
                    .filter_map(|(line, hit)| hit.then_some(*line))
                    .collect();
                covered += hits.len() as u64;
                measured += lines.len() as u64;
                (
                    path,
                    SourceLines {
                        executable: lines.into_keys().collect(),
                        covered: hits,
                    },
                )
            })
            .collect();
        if measured == 0 {
            return Err("empty_repository_coverage".into());
        }
        let evidence = serde_json::json!({
            "version":2, "metric":"tracked-source-executable-line-union-v1",
            "workspaces":self.manifests,"reports":self.reports,"files":files,
            "covered_lines":covered,"measured_lines":measured,
        });
        Ok((covered, measured, evidence))
    }
}
