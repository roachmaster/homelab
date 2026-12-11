//! Pure and file-backed verifier pipeline configuration (`pipeline.json` / `native-pipeline.json`).

use super::fs::read_owned;
use super::registry::Selection;
use serde_json::{json, Value};
use std::path::Path;

const STATE: &str = "/mnt/data/forge-homelab";
pub const EXACT_CONFIG: &str = "/etc/forge-ci/pipeline.json";
pub const NATIVE_CONFIG: &str = "/etc/forge-ci/native-pipeline.json";
pub const NATIVE_RESULTS: &str = "/var/lib/forge-provisioning/delivery-ci-results";

/// Load or synthesize the baseline verifier pipeline configuration for `operator`.
pub fn pipeline_config(
    operator: &str,
    native: bool,
    registry: Option<&Selection>,
) -> Result<Value, String> {
    let config_path = Path::new(if native { NATIVE_CONFIG } else { EXACT_CONFIG });
    let baseline = if native && !config_path.try_exists().map_err(|e| e.to_string())? {
        Path::new(EXACT_CONFIG)
    } else {
        config_path
    };
    let config = match baseline.symlink_metadata() {
        Ok(_) => {
            forge_ci_common::strict_json::strict_parse(&read_owned(baseline, 0, 65536, 0o022)?)
                .map_err(|e| e.to_string())?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({
            "version": 1,
            "build_user": "forge_ci",
            "submitter_user": operator,
            "projects": ["homelab"],
            "spool_root": format!("{STATE}/external-delivery/submissions"),
            "work_root": format!("{STATE}/ci-work"),
            "results_root": format!("{STATE}/ci-results"),
            "toolchain": "/opt/forge-ci/toolchain",
            "cargo_registry": "/opt/forge-ci/cargo-registry",
            "node_modules": "/opt/forge-ci/node_modules",
            "timeout_seconds": 2700,
            "cargo_cache": {
                "enabled": true,
                "root": format!("{STATE}/ci-cache"),
                "max_total_bytes": 21474836480u64,
                "max_entries": 8,
                "max_age_seconds": 1209600,
                "seed_from_main": true,
                "seed_from_siblings": true
            }
        }),
        Err(e) => return Err(e.to_string()),
    };
    configure_pipeline(config, operator, native, registry)
}

/// Validate and normalize verifier pipeline configuration, enforcing
/// `portal_artifact_export = true` on native `main` pipelines.
pub fn configure_pipeline(
    mut config: Value,
    operator: &str,
    native: bool,
    registry: Option<&Selection>,
) -> Result<Value, String> {
    if config["version"] != 1
        || config["build_user"] != "forge_ci"
        || config["submitter_user"] != operator
        || config["projects"] != json!(["homelab"])
    {
        return Err("Unexpected isolated CI pipeline configuration".into());
    }
    if native {
        config["require_main_ancestor"] = json!(true);
        config["results_root"] = json!(NATIVE_RESULTS);
        config["portal_artifact_export"] = json!(true);
    } else if config.get("portal_artifact_export").is_none() {
        config["portal_artifact_export"] = json!(false);
    }
    if let Some(selection) = registry {
        selection.apply(&mut config)?;
    }
    Ok(config)
}
