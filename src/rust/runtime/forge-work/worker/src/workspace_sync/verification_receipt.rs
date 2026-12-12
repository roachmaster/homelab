//! Verifier-produced receipt reader for automatic workspace verification -> Publish handoff.
//!
//! Reads immutable, verifier-written result receipts (`<results_dir>/<source_lease>.json`,
//! matching `forge-ci-verifier`'s v4 receipt schema) without ever inventing a digest or
//! verifier identity. Symlinks, oversized files, non-v4 receipts, non-canonical or
//! cross-agent `branch_scope`, invalid `candidate_commit`/`candidate_tree`, stale-main
//! receipts, incomplete phase evidence, unconfirmed cleanup, and non-passing runs fail closed.
//! Extracted `(candidate_commit, candidate_tree)` are carried into PostgreSQL M0089's
//! 8-argument `forge_agent.record_verified_publish_receipt`, which binds them against the
//! stopped `bundle_ready` row in `forge_agent.workspace_verification_inputs`.

use super::coordinator::revision;
use super::{Assignment, BundleVerificationCompletion};
use crate::worker::agent_branch::branch_scope_for_branch;
use forge_ci_common::native_policy::{
    native_coverage, native_gate_contract, verify_passing_phases, NATIVE_PROFILE,
};
use forge_core::io_client::IoClient;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

/// Maximum verifier receipt size read by `FsVerificationReceiptReader` (1 MiB).
pub const MAX_VERIFICATION_RECEIPT_BYTES: usize = 1024 * 1024;

/// Query for a verifier-produced completion receipt matching a fenced workspace lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerificationLookup {
    pub assignment: Assignment,
    pub source_lease: Uuid,
    pub main_revision: String,
}

/// Default no-op verification observer for legacy callers that do not wire automatic handoff.
#[derive(Clone, Copy, Debug, Default)]
pub struct DisabledVerificationObserver;

impl IoClient for DisabledVerificationObserver {
    type Request = VerificationLookup;
    type Response = Option<BundleVerificationCompletion>;
    type Error = String;

    fn execute(
        &self,
        _request: Self::Request,
    ) -> Result<Option<BundleVerificationCompletion>, String> {
        Ok(None)
    }
}

/// Reads verifier-produced `<results_dir>/<source_lease>.json` receipts from a
/// read-only mounted verifier results directory and converts passing receipts into
/// validated [`BundleVerificationCompletion`] inputs using the exact receipt SHA-256
/// and verifier-declared identity.
#[derive(Clone, Debug)]
pub struct FsVerificationReceiptReader {
    results_dir: PathBuf,
}

impl FsVerificationReceiptReader {
    pub fn new(results_dir: PathBuf) -> Result<Self, String> {
        if !results_dir.is_absolute()
            || results_dir == Path::new("/")
            || results_dir
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err("verification results directory must be a clean absolute path".into());
        }
        Ok(Self { results_dir })
    }

    pub fn results_dir(&self) -> &Path {
        &self.results_dir
    }
}

impl IoClient for FsVerificationReceiptReader {
    type Request = VerificationLookup;
    type Response = Option<BundleVerificationCompletion>;
    type Error = String;

    fn execute(
        &self,
        request: Self::Request,
    ) -> Result<Option<BundleVerificationCompletion>, String> {
        request.assignment.validate()?;
        if request.source_lease.is_nil() || !revision(&request.main_revision) {
            return Err("invalid workspace verification lookup identity".into());
        }

        let path = self
            .results_dir
            .join(format!("{}.json", request.source_lease));
        let lmeta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("cannot inspect verification receipt".into()),
        };
        if lmeta.file_type().is_symlink() || !lmeta.file_type().is_file() {
            return Err("refusing non-regular or symlinked verification receipt".into());
        }
        if lmeta.len() == 0 || lmeta.len() > MAX_VERIFICATION_RECEIPT_BYTES as u64 {
            return Err("verification receipt length is out of bounds".into());
        }

        let file = File::open(&path).map_err(|_| "cannot open verification receipt")?;
        let fmeta = file
            .metadata()
            .map_err(|_| "cannot stat open verification receipt")?;
        if !fmeta.file_type().is_file() || fmeta.dev() != lmeta.dev() || fmeta.ino() != lmeta.ino()
        {
            return Err("verification receipt identity changed during open".into());
        }

        let mut raw = Vec::new();
        file.take(MAX_VERIFICATION_RECEIPT_BYTES as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| "cannot read verification receipt")?;
        if raw.is_empty() || raw.len() > MAX_VERIFICATION_RECEIPT_BYTES {
            return Err("verification receipt length is out of bounds".into());
        }

        parse_verifier_receipt(&raw, &request)
    }
}

fn parse_verifier_receipt(
    raw: &[u8],
    request: &VerificationLookup,
) -> Result<Option<BundleVerificationCompletion>, String> {
    let parsed: Value = serde_json::from_slice(raw)
        .map_err(|_| "malformed verification receipt JSON".to_owned())?;
    let Some(obj) = parsed.as_object() else {
        return Err("verification receipt must be a JSON object".into());
    };

    if obj.get("version").and_then(Value::as_u64) != Some(4) {
        return Err("verification receipt version must be 4".into());
    }

    let expected_action = request.source_lease.to_string();
    if obj.get("action_id").and_then(Value::as_str) != Some(expected_action.as_str()) {
        return Err("verification receipt action_id does not match source lease".into());
    }

    let expected_scope = branch_scope_for_branch(&request.assignment.branch)
        .map_err(|_| "cannot derive canonical branch_scope for assigned branch".to_owned())?;
    let expected_gate_contract = native_gate_contract(&expected_scope)?;
    let expected_coverage = native_coverage(&expected_scope)?;

    if obj.get("branch_scope").and_then(Value::as_str) != Some(expected_scope.as_str()) {
        return Err(
            "verification receipt branch_scope does not match canonical assigned branch scope"
                .into(),
        );
    }
    if obj.get("expected_main").and_then(Value::as_str) != Some(request.main_revision.as_str()) {
        return Err(
            "verification receipt expected_main does not match fenced main revision".into(),
        );
    }
    let Some(candidate_commit) = obj.get("candidate_commit").and_then(Value::as_str) else {
        return Err("verification receipt missing candidate_commit".into());
    };
    if !revision(candidate_commit) {
        return Err("verification receipt has invalid candidate_commit".into());
    }
    let Some(candidate_tree) = obj.get("candidate_tree").and_then(Value::as_str) else {
        return Err("verification receipt missing candidate_tree".into());
    };
    if !revision(candidate_tree) {
        return Err("verification receipt has invalid candidate_tree".into());
    }

    let Some(status) = obj.get("status").and_then(Value::as_str) else {
        return Err("verification receipt missing status".into());
    };
    if status != "passed" {
        return Ok(None);
    }

    if obj.get("gate_manifest_sha256").and_then(Value::as_str)
        != Some(expected_gate_contract.as_str())
    {
        return Err(
            "verification receipt gate_manifest_sha256 does not match native gate contract".into(),
        );
    }
    if obj.get("verification_profile").and_then(Value::as_str) != Some(NATIVE_PROFILE) {
        return Err("verification receipt has unexpected verification_profile".into());
    }
    if obj.get("cleanup_confirmed").and_then(Value::as_bool) != Some(true) {
        return Err("passing verification receipt lacks confirmed cleanup".into());
    }
    if obj.get("failure") != Some(&Value::Null) {
        return Err("passing verification receipt still carries a failure".into());
    }
    if obj.get("coverage") != Some(&expected_coverage) {
        return Err("passing verification receipt coverage does not match branch policy".into());
    }
    verify_passing_phases(&expected_scope, &parsed)?;

    for field in ["request_sha256", "log_sha256"] {
        let Some(hex) = obj.get(field).and_then(Value::as_str) else {
            return Err(format!("verification receipt missing {field}"));
        };
        if !is_nonzero_hex64(hex) {
            return Err(format!("verification receipt has invalid {field}"));
        }
    }

    let verified_by = extract_verifier_identity(obj)?;
    let verification_digest = format!("{:x}", Sha256::digest(raw));
    let completion = BundleVerificationCompletion {
        source_lease: request.source_lease,
        verification_digest,
        verified_by,
        candidate_commit: candidate_commit.to_owned(),
        candidate_tree: candidate_tree.to_owned(),
    };
    completion.validate()?;
    Ok(Some(completion))
}

fn extract_verifier_identity(obj: &serde_json::Map<String, Value>) -> Result<String, String> {
    if let Some(raw_actor) = obj.get("verified_by") {
        let actor = raw_actor
            .as_str()
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
            })
            .ok_or_else(|| "verification receipt has invalid verified_by identity".to_owned())?;
        return Ok(actor.to_owned());
    }
    let profile = obj
        .get("verification_profile")
        .and_then(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 96
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
        })
        .ok_or_else(|| "verification receipt missing verifier identity".to_owned())?;
    Ok(format!("forge-ci-verifier:{profile}"))
}

fn is_nonzero_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && !value.bytes().all(|b| b == b'0')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::workspace_sync::SyncScope;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "forge-verify-receipt-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn lookup(lease: Uuid, main: &str) -> VerificationLookup {
        VerificationLookup {
            assignment: Assignment {
                scope: SyncScope {
                    owner: "mission-control".into(),
                    project: "homelab".into(),
                    agent: "agy".into(),
                },
                namespace: "cicd".into(),
                claim: "forge-agy-proxy-smoke-workspace".into(),
                branch: "feature/agy".into(),
            },
            source_lease: lease,
            main_revision: main.into(),
        }
    }

    fn valid_receipt(lease: Uuid, main: &str) -> Value {
        let scope = branch_scope_for_branch("feature/agy").unwrap();
        let phases = forge_ci_common::native_policy::native_phases_for_scope(&scope).unwrap();
        let checks: Vec<Value> = phases
            .iter()
            .enumerate()
            .map(|(index, phase)| json!({"index": index, "argv": phase.argv, "returncode": 0}))
            .collect();
        let evidence =
            forge_ci_common::native_policy::native_stage_evidence(&scope, &json!(checks), None)
                .unwrap();
        let mut receipt = json!({
            "version": 4,
            "action_id": lease.to_string(),
            "workflow_id": Uuid::new_v4().to_string(),
            "candidate_commit": "3".repeat(40),
            "candidate_tree": "4".repeat(40),
            "expected_main": main,
            "gate_manifest_sha256": native_gate_contract(&scope).unwrap(),
            "verification_profile": NATIVE_PROFILE,
            "correlation_id": Uuid::new_v4().to_string(),
            "branch_scope": scope,
            "request_sha256": "1".repeat(64),
            "checks": checks,
            "stages": [{"name": "cleanup", "status": "passed"}],
            "status": "passed",
            "failure": null,
            "cleanup_confirmed": true,
            "log_sha256": "2".repeat(64),
            "elapsed_ms": 1,
            "coverage": native_coverage(&scope).unwrap(),
        });
        for (k, v) in evidence.as_object().unwrap() {
            receipt[k] = v.clone();
        }
        receipt
    }

    #[test]
    fn missing_and_non_passing_receipts_return_none_without_handoff() {
        let dir = TempDir::new("none");
        let reader = FsVerificationReceiptReader::new(dir.0.clone()).unwrap();
        let lease = Uuid::new_v4();
        let main = "a".repeat(40);
        assert_eq!(reader.execute(lookup(lease, &main)).unwrap(), None);

        let mut failed = valid_receipt(lease, &main);
        failed["status"] = json!("failed");
        failed["failure"] = json!("cargo_test_failed");
        fs::write(
            dir.0.join(format!("{lease}.json")),
            serde_json::to_vec(&failed).unwrap(),
        )
        .unwrap();
        assert_eq!(reader.execute(lookup(lease, &main)).unwrap(), None);
    }

    #[test]
    fn passing_verifier_receipt_derives_sha256_and_verifier_identity() {
        let dir = TempDir::new("pass");
        let reader = FsVerificationReceiptReader::new(dir.0.clone()).unwrap();
        let lease = Uuid::new_v4();
        let main = "b".repeat(40);
        let raw = serde_json::to_vec(&valid_receipt(lease, &main)).unwrap();
        let expected_digest = format!("{:x}", Sha256::digest(&raw));
        fs::write(dir.0.join(format!("{lease}.json")), &raw).unwrap();

        let completion = reader.execute(lookup(lease, &main)).unwrap().unwrap();
        assert_eq!(completion.source_lease, lease);
        assert_eq!(completion.verification_digest, expected_digest);
        assert_eq!(
            completion.verified_by,
            "forge-ci-verifier:forge-sdlc-jenkins-v4"
        );
        assert_eq!(completion.candidate_commit, "3".repeat(40));
        assert_eq!(completion.candidate_tree, "4".repeat(40));
    }

    #[test]
    fn rejects_raw_branch_wrong_version_bad_candidate_symlink_stale_main_and_bad_profile() {
        let dir = TempDir::new("reject");
        let reader = FsVerificationReceiptReader::new(dir.0.clone()).unwrap();
        let lease = Uuid::new_v4();
        let main = "c".repeat(40);

        // Symlinked receipt fails closed.
        let target = dir.0.join("real.json");
        fs::write(
            &target,
            serde_json::to_vec(&valid_receipt(lease, &main)).unwrap(),
        )
        .unwrap();
        let link = dir.0.join(format!("{lease}.json"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(reader
            .execute(lookup(lease, &main))
            .unwrap_err()
            .contains("symlinked"));
        fs::remove_file(&link).unwrap();

        // Raw Git branch name (`feature/agy`) is rejected — only canonical `branch/<slug>` passes.
        let mut raw_branch = valid_receipt(lease, &main);
        raw_branch["branch_scope"] = json!("feature/agy");
        fs::write(&link, serde_json::to_vec(&raw_branch).unwrap()).unwrap();
        assert!(reader
            .execute(lookup(lease, &main))
            .unwrap_err()
            .contains("branch_scope"));

        // Cross-agent canonical branch_scope fails closed.
        let mut wrong_branch = valid_receipt(lease, &main);
        wrong_branch["branch_scope"] = json!(branch_scope_for_branch("feature/codex").unwrap());
        fs::write(&link, serde_json::to_vec(&wrong_branch).unwrap()).unwrap();
        assert!(reader
            .execute(lookup(lease, &main))
            .unwrap_err()
            .contains("branch_scope"));

        // Non-v4 receipt fails closed.
        let mut wrong_version = valid_receipt(lease, &main);
        wrong_version["version"] = json!(3);
        fs::write(&link, serde_json::to_vec(&wrong_version).unwrap()).unwrap();
        assert!(reader
            .execute(lookup(lease, &main))
            .unwrap_err()
            .contains("version"));

        // Invalid candidate_commit or candidate_tree fails closed.
        for field in ["candidate_commit", "candidate_tree"] {
            let mut bad_candidate = valid_receipt(lease, &main);
            bad_candidate[field] = json!("not-a-sha");
            fs::write(&link, serde_json::to_vec(&bad_candidate).unwrap()).unwrap();
            assert!(reader
                .execute(lookup(lease, &main))
                .unwrap_err()
                .contains(field));
        }

        // Stale expected_main fails closed.
        let mut stale_main = valid_receipt(lease, &main);
        stale_main["expected_main"] = json!("d".repeat(40));
        fs::write(&link, serde_json::to_vec(&stale_main).unwrap()).unwrap();
        assert!(reader
            .execute(lookup(lease, &main))
            .unwrap_err()
            .contains("expected_main"));

        // Unconfirmed cleanup fails closed.
        let mut unconfirmed = valid_receipt(lease, &main);
        unconfirmed["cleanup_confirmed"] = json!(false);
        fs::write(&link, serde_json::to_vec(&unconfirmed).unwrap()).unwrap();
        assert!(reader
            .execute(lookup(lease, &main))
            .unwrap_err()
            .contains("cleanup"));

        // Missing or unexpected verification_profile fails closed (never invented).
        let mut no_verifier = valid_receipt(lease, &main);
        no_verifier
            .as_object_mut()
            .unwrap()
            .remove("verification_profile");
        fs::write(&link, serde_json::to_vec(&no_verifier).unwrap()).unwrap();
        assert!(reader
            .execute(lookup(lease, &main))
            .unwrap_err()
            .contains("verification_profile"));
    }
}
