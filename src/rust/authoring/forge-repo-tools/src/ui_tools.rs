//! Generated UI asset build, two-build reproducibility verification, real WASM ABI/worker
//! checks, and local IDE web-host launcher (port of `ui_tools.py`).

use crate::ast_graph::sha256_hex;
use crate::cargo_tools::split_shell_words;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::workspaces::{manifest_for, peers};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn cargo_cmd(manifest: &Path, subcmd: &str, extra: Vec<String>) -> Vec<String> {
    let mut args = vec![
        subcmd.to_string(),
        "--manifest-path".into(),
        manifest.to_string_lossy().into_owned(),
        "--offline".into(),
        "--locked".into(),
    ];
    args.extend(extra);
    args
}

fn run_checked<P>(proc: &P, program: &str, args: Vec<String>) -> Result<(), RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut req = RepoProcRequest::captured(program, args.clone());
    req.inherit_stdio = true;
    let resp = proc.execute(req)?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "{program} {} failed (exit {})",
            args.join(" "),
            resp.exit_code
        )));
    }
    Ok(())
}

enum AssetTool<'a> {
    Cargo(&'a Path),
    Prebuilt(&'a Path),
}

impl AssetTool<'_> {
    fn run<P>(
        &self,
        proc: &P,
        package: &str,
        feature: &str,
        binary: &str,
        args: Vec<String>,
    ) -> Result<(), RepoToolError>
    where
        P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
    {
        match self {
            Self::Cargo(manifest) => {
                let mut flags = vec![
                    "-p".into(),
                    package.into(),
                    "--features".into(),
                    feature.into(),
                    "--bin".into(),
                    binary.into(),
                    "--".into(),
                ];
                flags.extend(args);
                run_checked(proc, "cargo", cargo_cmd(manifest, "run", flags))
            }
            Self::Prebuilt(target) => run_checked(
                proc,
                &target
                    .join("debug")
                    .join(format!("{binary}{}", std::env::consts::EXE_SUFFIX))
                    .to_string_lossy(),
                args,
            ),
        }
    }
}

/// Build the WASM bundle and generated HTML/CSS/JS UI assets into a fresh directory under
/// `src/rust/target/ui-assets/build-*`, returning `(assets_dir, wasm_path)`.
///
/// Game asset cooking is an explicit separate step ([`cook_game_assets`]); `build_ui_assets`
/// never invokes `forge-scout-cook`.
pub fn build_ui_assets<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
) -> Result<(PathBuf, PathBuf), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let inventory = peers(fs, proc, rust_root)?;
    let manifest = manifest_for(inventory.as_ref(), rust_root, "forge-portal-web")?;
    for package in ["forge-game-scout", "forge-studio"] {
        if manifest_for(inventory.as_ref(), rust_root, package)? != manifest {
            return Err(RepoToolError::Config(format!(
                "{package} must share the Portal applications workspace"
            )));
        }
    }
    run_checked(
        proc,
        "cargo",
        cargo_cmd(
            &manifest,
            "build",
            vec![
                "-p".into(),
                "forge-portal-web".into(),
                "-p".into(),
                "forge-game-scout".into(),
                "-p".into(),
                "forge-studio".into(),
                "--features".into(),
                "forge-game-scout/playtest-wasm".into(),
                "--lib".into(),
                "--example".into(),
                "studio_worker".into(),
                "--release".into(),
                "--no-default-features".into(),
                "--target".into(),
                "wasm32-unknown-unknown".into(),
            ],
        ),
    )?;

    let target_base = inventory
        .as_ref()
        .and_then(|i| i.targets.get(&manifest).cloned())
        .or_else(|| {
            std::env::var("CARGO_TARGET_DIR")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| rust_root.join("target"));
    let target_base = target_base.canonicalize().unwrap_or(target_base);
    let wasm = target_base.join("wasm32-unknown-unknown/release/forge_portal_web.wasm");

    generate_ui_assets(fs, proc, rust_root, wasm, AssetTool::Cargo(&manifest))
}

fn generate_ui_assets<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    wasm: PathBuf,
    tool: AssetTool<'_>,
) -> Result<(PathBuf, PathBuf), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let parent = rust_root.join("target/ui-assets");
    let workspace = match fs.execute(RepoFsRequest::CreateTempDir {
        parent,
        prefix: "build-".into(),
    })? {
        RepoFsResponse::Path(p) => p,
        _ => {
            return Err(RepoToolError::Io(
                "unexpected CreateTempDir response".into(),
            ))
        }
    };
    let output = workspace.join("assets");

    tool.run(
        proc,
        "forge-portal-web",
        "build-assets",
        "forge-ui-assets",
        vec![
            "--wasm".into(),
            wasm.to_string_lossy().into_owned(),
            "--output".into(),
            output.to_string_lossy().into_owned(),
            "--playtest-wasm".into(),
            wasm.with_file_name("forge_game_scout.wasm")
                .to_string_lossy()
                .into_owned(),
            "--studio-wasm".into(),
            wasm.with_file_name("examples")
                .join("studio_worker.wasm")
                .to_string_lossy()
                .into_owned(),
        ],
    )?;
    Ok((output, wasm))
}

/// Cook game assets via `forge-scout-cook` and copy the resolved output (excluding
/// `cook-state.json`) to `out_dir` or a fresh directory under
/// `src/rust/target/game-assets/cook-*/game-assets`.
pub fn cook_game_assets<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    out_dir: Option<&Path>,
    archive: Option<&str>,
) -> Result<PathBuf, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let inventory = peers(fs, proc, rust_root)?;
    let manifest = manifest_for(inventory.as_ref(), rust_root, "forge-game-scout")?;
    cook_assets(
        fs,
        proc,
        rust_root,
        out_dir,
        archive,
        AssetTool::Cargo(&manifest),
    )
}

fn cook_assets<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    out_dir: Option<&Path>,
    archive: Option<&str>,
    tool: AssetTool<'_>,
) -> Result<PathBuf, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let parent = if out_dir.is_some() {
        rust_root.join("target/tmp")
    } else {
        rust_root.join("target/game-assets")
    };
    let workspace = match fs.execute(RepoFsRequest::CreateTempDir {
        parent,
        prefix: "cook-".into(),
    })? {
        RepoFsResponse::Path(p) => p,
        _ => {
            return Err(RepoToolError::Io(
                "unexpected CreateTempDir response".into(),
            ))
        }
    };
    let cooked = workspace.join("cooked-game");
    let mut cook_extra = vec![
        "cook".into(),
        "--out".into(),
        cooked.to_string_lossy().into_owned(),
    ];
    if let Some(arch) = archive.filter(|s| !s.trim().is_empty()) {
        cook_extra.push("--archive".into());
        cook_extra.push(arch.to_string());
    }
    tool.run(
        proc,
        "forge-game-scout",
        "cook",
        "forge-scout-cook",
        cook_extra,
    )?;
    let dest = out_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| workspace.join("game-assets"));
    fs.execute(RepoFsRequest::CopyTreeFollowRoot {
        from: cooked,
        to: dest.clone(),
        skip_names: vec!["cook-state.json".into()],
    })?;

    Ok(dest)
}

/// Compute a deterministic relative-path -> SHA-256 inventory of all files under `root`.
pub fn asset_inventory<F>(fs: &F, root: &Path) -> Result<BTreeMap<String, String>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let paths = match fs.execute(RepoFsRequest::WalkFiles {
        root: root.to_path_buf(),
        skip_dirs: Vec::new(),
    })? {
        RepoFsResponse::Paths(p) => p,
        _ => return Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    };
    let mut inv = BTreeMap::new();
    for path in paths {
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_posix = rel.to_string_lossy().replace('\\', "/");
        let bytes = match fs.execute(RepoFsRequest::ReadBytes(path))? {
            RepoFsResponse::Bytes(b) => b,
            _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
        };
        inv.insert(rel_posix, sha256_hex(&bytes));
    }
    Ok(inv)
}

/// Run two independent UI builds, verify byte-identical SHA-256 inventories, and execute all
/// Node syntax, WASM ABI, playtest-wire, worker glue, and input-presentation checks.
pub fn check_ui_assets<F, P>(fs: &F, proc: &P, rust_root: &Path) -> Result<PathBuf, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let (assets, wasm) = build_ui_assets(fs, proc, rust_root)?;
    let (second, _) = build_ui_assets(fs, proc, rust_root)?;
    verify_ui_assets(fs, proc, rust_root, assets, second, wasm)
}

fn verify_ui_assets<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    assets: PathBuf,
    second: PathBuf,
    wasm: PathBuf,
) -> Result<PathBuf, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    if asset_inventory(fs, &assets)? != asset_inventory(fs, &second)? {
        return Err(RepoToolError::Violation(
            "generated assets are not reproducible".into(),
        ));
    }

    for js_file in ["main.js", "worker.js"] {
        run_checked(
            proc,
            "node",
            vec![
                "--check".into(),
                assets.join(js_file).to_string_lossy().into_owned(),
            ],
        )?;
    }

    let checks = [
        (
            rust_root.join("applications/forge-portal-web/tests/wasm_abi.mjs"),
            wasm.clone(),
        ),
        (
            rust_root.join("applications/forge-game-scout/tests/playtest-wire.mjs"),
            assets.join("scout-playtest.wasm"),
        ),
        (
            rust_root.join("applications/forge-studio/tests/wasm_abi.mjs"),
            assets.join("studio.wasm"),
        ),
        (
            rust_root.join("applications/forge-portal-web/tests/worker_glue.mjs"),
            assets.clone(),
        ),
        (
            rust_root.join("applications/forge-portal-web/tests/input-presentation.mjs"),
            assets.join("main.js"),
        ),
    ];
    for (script, arg) in checks {
        run_checked(
            proc,
            "node",
            vec![
                script.to_string_lossy().into_owned(),
                arg.to_string_lossy().into_owned(),
            ],
        )?;
    }

    Ok(assets)
}

/// Run [`check_ui_assets`] and then [`cook_game_assets`] into `<assets>/game-assets`, returning
/// the verified release assets directory with plain regular game-asset files (no symlinks and
/// excluding `cook-state.json`).
///
/// Only the protected release capture path composes cooked game assets into the emitted UI
/// assets bundle; [`build_ui_assets`] and [`check_ui_assets`] remain free of `forge-scout-cook`.
pub fn build_release_assets<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    archive: Option<&str>,
) -> Result<PathBuf, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let assets = check_ui_assets(fs, proc, rust_root)?;
    cook_game_assets(
        fs,
        proc,
        rust_root,
        Some(&assets.join("game-assets")),
        archive,
    )?;
    Ok(assets)
}

/// Assemble and check the two independently compiled sets of Portal, Scout and Studio WASM using the protected build's native tools.
pub(crate) fn release_assets_prebuilt<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    target: &Path,
    archive: Option<&str>,
) -> Result<PathBuf, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    if !target.is_absolute() {
        return Err(RepoToolError::Config(
            "prebuilt release-assets requires an absolute CARGO_TARGET_DIR".into(),
        ));
    }
    let [a, b] = ["release-wasm-a", "release-wasm-b"]
        .map(|set| target.join(set).join("wasm32-unknown-unknown/release"));
    for name in [
        "forge_portal_web.wasm",
        "forge_game_scout.wasm",
        "examples/studio_worker.wasm",
    ] {
        let first = crate::ast_graph::read_bytes(fs, &a.join(name))?;
        let second = crate::ast_graph::read_bytes(fs, &b.join(name))?;
        if first.is_empty() || first != second {
            return Err(RepoToolError::Violation(format!(
                "independent WASM builds disagree or are empty for {name}"
            )));
        }
    }
    let generate = |dir: &Path| {
        generate_ui_assets(
            fs,
            proc,
            rust_root,
            dir.join("forge_portal_web.wasm"),
            AssetTool::Prebuilt(target),
        )
    };
    let (assets, wasm) = generate(&a)?;
    let (second, _) = generate(&b)?;
    let assets = verify_ui_assets(fs, proc, rust_root, assets, second, wasm)?;
    cook_assets(
        fs,
        proc,
        rust_root,
        Some(&assets.join("game-assets")),
        archive,
        AssetTool::Prebuilt(target),
    )?;
    Ok(assets)
}

/// Launch `forge-ide-web-host` with POSIX-tokenized `ARGS`.
pub fn serve_ui<P>(proc: &P, rust_root: &Path, args_raw: &str) -> Result<i32, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    serve_ui_with_fs(&crate::ports::SystemRepoFs, proc, rust_root, args_raw)
}
pub(crate) fn serve_ui_with_fs<F, P>(
    fs: &F,
    proc: &P,
    rust_root: &Path,
    args_raw: &str,
) -> Result<i32, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let inventory = peers(fs, proc, rust_root)?;
    let manifest = manifest_for(inventory.as_ref(), rust_root, "forge-portal-web")?;
    let user_args = split_shell_words(args_raw)?;
    let mut extra = vec![
        "-p".into(),
        "forge-portal-web".into(),
        "--features".into(),
        "host,playtest-mount,studio-mount".into(),
        "--bin".into(),
        "forge-ide-web-host".into(),
        "--".into(),
    ];
    extra.extend(user_args);
    let mut req = RepoProcRequest::captured("cargo", cargo_cmd(&manifest, "run", extra));
    req.inherit_stdio = true;
    let resp = proc.execute(req)?;
    Ok(if resp.exit_code == 0 {
        0
    } else if resp.exit_code > 0 {
        resp.exit_code
    } else {
        1
    })
}

#[cfg(test)]
#[path = "ui_tools_test.rs"]
mod tests;
