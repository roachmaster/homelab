//! Compatibility reflects both fixed phase graphs, the selected toolchain,
//! compiler environment and actual repository build config, not candidate SHA.
use crate::verifier::cargo_cache::CacheKey;
use crate::verifier::filesystem::{
    canonical, digest, directory, no_symlink_components, read_owned,
};
use crate::verifier::source::{observe, SealedSource};
use crate::verifier::{ActionRequest, Config, ExecutionRequest, ExecutionResult};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Instant;

fn trusted_toolchain(path: &Path) -> Result<(), String> {
    no_symlink_components(path)?;
    for ancestor in path.ancestors() {
        directory(ancestor, 0)?;
    }
    Ok(())
}
pub(crate) fn compatibility<
    P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String>,
>(
    config: &Config,
    request: &ActionRequest,
    source: &SealedSource,
    process: &P,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
) -> Result<CacheKey, String> {
    trusted_toolchain(&config.toolchain)?;
    let mut binaries = BTreeMap::new();
    for name in ["rustc", "cargo", "clippy-driver"] {
        let path = config.toolchain.join("bin").join(name);
        if name == "clippy-driver" && !path.symlink_metadata().is_ok() {
            continue;
        }
        binaries.insert(name, digest(&read_owned(&path, 0, 256 * 1024 * 1024)?));
    }
    let rustlib = config.toolchain.join("lib/rustlib");
    let mut manifests = BTreeMap::new();
    if rustlib.symlink_metadata().is_ok() {
        trusted_toolchain(&rustlib)?;
        let mut count = 0;
        for item in fs::read_dir(&rustlib).map_err(|_| "cache_toolchain_unavailable")? {
            count += 1;
            if count > 10000 {
                return Err("cache_toolchain_bound".into());
            }
            let path = item.map_err(|_| "cache_toolchain_unavailable")?.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("cache_toolchain_unavailable")?;
            if name == "components" || name.starts_with("manifest-") {
                manifests.insert(
                    name.to_string(),
                    digest(&read_owned(&path, 0, 16 * 1024 * 1024)?),
                );
            }
        }
    }
    let version = |argv: Vec<String>| -> Result<String, String> {
        let raw = observe(process, argv, deadline, cancelled.clone())?;
        if raw.len() > 65536 {
            return Err("cache_toolchain_bound".into());
        }
        Ok(std::str::from_utf8(&raw)
            .map_err(|_| "cache_toolchain_unavailable")?
            .trim()
            .into())
    };
    let rustc_vv = version(vec![
        config
            .toolchain
            .join("bin/rustc")
            .to_str()
            .ok_or("invalid_toolchain_path")?
            .into(),
        "-vV".into(),
    ])?;
    let cargo_v = version(vec![
        config
            .toolchain
            .join("bin/cargo")
            .to_str()
            .ok_or("invalid_toolchain_path")?
            .into(),
        "-V".into(),
    ])?;
    let host = version(vec!["/usr/bin/uname".into(), "-srm".into()])?;
    let compiler: BTreeMap<_, _> = source
        .environment
        .iter()
        .filter(|(k, _)| {
            [
                "RUSTFLAGS",
                "CARGO_ENCODED_RUSTFLAGS",
                "RUSTDOCFLAGS",
                "CARGO_INCREMENTAL",
                "CC",
                "CFLAGS",
            ]
            .contains(&k.as_str())
                || k.starts_with("CARGO_PROFILE_")
                || k.starts_with("CARGO_BUILD_")
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut repo = BTreeMap::<String, Value>::new();
    for name in [
        ".cargo/config",
        ".cargo/config.toml",
        "src/rust/.cargo/config",
        "src/rust/.cargo/config.toml",
        "rust-toolchain",
        "rust-toolchain.toml",
    ] {
        let path = source.source.join(name);
        if path.symlink_metadata().is_ok() {
            repo.insert(
                name.into(),
                json!({"sha256":digest(&read_owned(&path,0,256*1024*1024)?)}),
            );
        }
    }
    let peer_policy = config.policy_sha256 == forge_ci_common::native_policy::peer_policy_sha256();
    if peer_policy {
        // Cargo also discovers configuration relative to the working directory of nested
        // package builds. Bind tracked peer and member overrides, including their paths.
        for path in source.paths.iter().filter(|path| peer_build_config(path)) {
            let bytes = read_owned(&source.source.join(path), 0, 256 * 1024 * 1024)?;
            repo.insert(path.clone(), json!({"sha256": digest(&bytes)}));
        }
    }
    let branch: Vec<_> =
        forge_ci_common::native_policy::native_phases_for_scope("branch/compatibility")?
            .into_iter()
            .map(|p| p.argv)
            .collect();
    let main: Vec<_> = forge_ci_common::native_policy::native_phases_for_scope("main")?
        .into_iter()
        .map(|p| p.argv)
        .collect();
    let mut inputs = json!({"cache_schema_version":1,"native_format":1,"project_alias":request.project_alias,"verification_profile":config.verification_profile,"branch_checks":branch,"main_checks":main,"toolchain":{"rustc_vv":rustc_vv,"cargo_v":cargo_v,"binaries":binaries,"rustlib_manifests":manifests},"host_platform":host,"compiler_and_feature_env":compiler,"repo_build_config":repo,"canonical_build_root":source.source});
    if peer_policy {
        inputs["policy_sha256"] = json!(config.policy_sha256);
        let files = forge_ci_common::release_inputs::workspace_file_map(|path| {
            read_owned(&source.source.join(path), 0, 16 * 1024 * 1024)
                .map_err(|err| format!("{path}: {err}"))
        })?;
        inputs["workspace_map_sha256"] = json!(
            forge_ci_common::release_inputs::workspace_map_sha256(&files)
        );
    }
    Ok(CacheKey {
        project_alias: request.project_alias.clone(),
        branch_scope: request.branch_scope.clone(),
        compat_key: digest(&canonical(&inputs)),
        compat_inputs: inputs,
    })
}

fn peer_build_config(path: &str) -> bool {
    let Some(relative) = path.strip_prefix("src/rust/") else {
        return false;
    };
    let Some((root, rest)) = relative.split_once('/') else {
        return false;
    };
    forge_ci_common::release_inputs::PEER_WORKSPACES.contains(&root)
        && [
            ".cargo/config",
            ".cargo/config.toml",
            "rust-toolchain",
            "rust-toolchain.toml",
        ]
        .iter()
        .any(|name| Path::new(rest).ends_with(name))
}

#[cfg(test)]
mod peer_tests {
    use super::peer_build_config;

    #[test]
    fn cache_tracks_cargo_and_toolchain_overrides_for_every_peer() {
        for root in forge_ci_common::release_inputs::PEER_WORKSPACES {
            for path in [
                ".cargo/config",
                ".cargo/config.toml",
                "member/.cargo/config.toml",
                "member/rust-toolchain.toml",
            ] {
                assert!(peer_build_config(&format!("src/rust/{root}/{path}")));
            }
        }
        for path in [
            "src/rust/kernel/not.cargo/config",
            "src/rust/docs/.cargo/config.toml",
            "src/rust/kernel/src/config",
            "src/rust/kernel/README.md",
        ] {
            assert!(!peer_build_config(path));
        }
    }
}
