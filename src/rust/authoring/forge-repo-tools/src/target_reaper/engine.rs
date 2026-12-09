//! Synchronous four-tier Cargo target reaper execution engine over `TargetReapFsRequest`.

use super::policy::{
    is_authentic_cargo_target_header, is_candidate_target_dir_name, is_coverage_scratch_dir_name,
    is_hashed_linked_test_binary, is_source_module_target_path, ReapActionRecord, ReapMode,
    ReapTier, SkippedTargetReason, SkippedTargetRecord, TargetReapConfig, TargetReapReport,
};
use super::port::{
    ReapEntryKind, ReapEntryStat, TargetReapFsRequest, TargetReapFsResponse,
};
use crate::error::RepoToolError;
use forge_core::io_client::IoClient;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const MAX_DISCOVERY_DEPTH: usize = 6;
const KNOWN_PROFILES: &[&str] = &["debug", "release", "test", "bench"];
const PROTECTED_ROOT_ENTRIES: &[&str] = &["CACHEDIR.TAG", ".rustc_info.json", ".cargo-lock"];

#[derive(Clone, Debug)]
struct FileNode {
    path: PathBuf,
    rel_components: Vec<String>,
    len: u64,
    mtime_secs: u64,
    executable: bool,
}

#[derive(Clone, Debug)]
struct TreeSnapshot {
    root: PathBuf,
    is_coverage_scratch: bool,
    total_bytes: u64,
    newest_mtime_secs: u64,
    files: Vec<FileNode>,
}

#[derive(Clone, Debug)]
struct EvictUnit {
    path: PathBuf,
    bytes: u64,
    mtime_secs: u64,
    is_dir: bool,
}

/// Execute the four-tier Cargo target cache reaper over an injected `IoClient`.
pub fn reap_cargo_targets<F>(
    fs: &F,
    config: &TargetReapConfig,
) -> Result<TargetReapReport, RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    config.validate()?;
    let now_secs = now_unix_secs(fs)?;

    let mut candidate_paths = BTreeSet::new();
    let mut skipped = Vec::new();
    for root in &config.scan_roots {
        discover_candidates(
            fs,
            root,
            0,
            true,
            &mut candidate_paths,
            &mut skipped,
        )?;
    }

    let mut verified_candidates = Vec::new();
    for candidate in &candidate_paths {
        let stat = inspect_entry(fs, candidate)?;
        if stat.kind == ReapEntryKind::Symlink {
            skipped.push(SkippedTargetRecord {
                path: candidate.clone(),
                reason: SkippedTargetReason::SymlinkRejected,
            });
            continue;
        }
        if stat.kind != ReapEntryKind::Directory {
            continue;
        }
        if is_source_module_target_path(candidate) {
            skipped.push(SkippedTargetRecord {
                path: candidate.clone(),
                reason: SkippedTargetReason::SourceModuleDirectory,
            });
            continue;
        }
        let dir_name = candidate
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let is_scratch = is_coverage_scratch_dir_name(dir_name);
        match classify_authenticity(fs, candidate, is_scratch)? {
            Authenticity::Authentic => {
                verified_candidates.push((candidate.clone(), is_scratch, stat.mtime_secs));
            }
            Authenticity::SourceModule => {
                skipped.push(SkippedTargetRecord {
                    path: candidate.clone(),
                    reason: SkippedTargetReason::SourceModuleDirectory,
                });
            }
            Authenticity::Unverified => {
                let has_nested_candidate = candidate_paths
                    .iter()
                    .any(|other| other != candidate && other.starts_with(candidate));
                if !has_nested_candidate {
                    skipped.push(SkippedTargetRecord {
                        path: candidate.clone(),
                        reason: SkippedTargetReason::MissingCargoSignature,
                    });
                }
            }
        }
    }

    let authentic_roots: BTreeSet<PathBuf> = verified_candidates
        .iter()
        .map(|(p, _, _)| p.clone())
        .collect();
    let targets_discovered = verified_candidates.len();
    let mut quiescent_trees = Vec::new();
    let mut bytes_before = 0u64;

    for (candidate, is_scratch, root_mtime) in verified_candidates {
        let snapshot = measure_tree(fs, &candidate, is_scratch, root_mtime, &authentic_roots)?;
        bytes_before = bytes_before.saturating_add(snapshot.total_bytes);

        if config.active_grace_secs > 0
            && snapshot.newest_mtime_secs > 0
            && now_secs.saturating_sub(snapshot.newest_mtime_secs) < config.active_grace_secs
        {
            skipped.push(SkippedTargetRecord {
                path: candidate,
                reason: SkippedTargetReason::ActiveBuildWithinGrace,
            });
            continue;
        }
        quiescent_trees.push(snapshot);
    }

    let mut actions = Vec::new();
    let mut removed_paths = BTreeSet::new();
    let mut bytes_reclaimed = 0u64;
    let mut files_removed = 0usize;
    let mut dirs_removed = 0usize;
    let mut reaped_roots = BTreeSet::new();
    let mut surviving_trees = Vec::new();

    // Tier 1: Coverage scratch directories and redundant sub-workspace `target/` trees.
    for tree in quiescent_trees {
        if tree.is_coverage_scratch {
            apply_remove_dir(
                fs,
                config.mode,
                &tree.root,
                ReapTier::CoverageScratch,
                tree.total_bytes,
                &mut actions,
            )?;
            bytes_reclaimed = bytes_reclaimed.saturating_add(tree.total_bytes);
            dirs_removed += 1;
            reaped_roots.insert(tree.root);
            continue;
        }
        let is_redundant = config.reap_redundant_targets
            && config
                .canonical_target
                .as_ref()
                .is_some_and(|canon| &tree.root != canon);
        if is_redundant {
            apply_remove_dir(
                fs,
                config.mode,
                &tree.root,
                ReapTier::RedundantTargetDir,
                tree.total_bytes,
                &mut actions,
            )?;
            bytes_reclaimed = bytes_reclaimed.saturating_add(tree.total_bytes);
            dirs_removed += 1;
            reaped_roots.insert(tree.root);
            continue;
        }
        surviving_trees.push(tree);
    }

    // Tier 2 & Tier 3: Linked test binaries, `incremental/` caches, and TTL-expired artifacts.
    let mut high_water_pool = Vec::new();
    for tree in &surviving_trees {
        reap_within_target(
            fs,
            config,
            now_secs,
            tree,
            &mut removed_paths,
            &mut actions,
            &mut bytes_reclaimed,
            &mut files_removed,
            &mut dirs_removed,
            &mut reaped_roots,
            &mut high_water_pool,
        )?;
    }

    // Tier 4: High-water -> low-water deterministic byte ceiling enforcement.
    let mut current_bytes = bytes_before.saturating_sub(bytes_reclaimed);
    if current_bytes > config.max_total_bytes {
        high_water_pool.sort_by_key(|u| (u.mtime_secs, Reverse(u.bytes), u.path.clone()));
        for unit in high_water_pool {
            if current_bytes <= config.low_water_bytes {
                break;
            }
            if is_already_covered(&removed_paths, &unit.path) {
                continue;
            }
            if unit.is_dir {
                apply_remove_dir(
                    fs,
                    config.mode,
                    &unit.path,
                    ReapTier::HighWaterEviction,
                    unit.bytes,
                    &mut actions,
                )?;
                dirs_removed += 1;
            } else {
                apply_remove_file(
                    fs,
                    config.mode,
                    &unit.path,
                    ReapTier::HighWaterEviction,
                    unit.bytes,
                    &mut actions,
                )?;
                files_removed += 1;
            }
            removed_paths.insert(unit.path.clone());
            if let Some(tree) = surviving_trees.iter().find(|t| unit.path.starts_with(&t.root)) {
                reaped_roots.insert(tree.root.clone());
            }
            bytes_reclaimed = bytes_reclaimed.saturating_add(unit.bytes);
            current_bytes = bytes_before.saturating_sub(bytes_reclaimed);
        }
    }

    let bytes_after = bytes_before.saturating_sub(bytes_reclaimed);
    Ok(TargetReapReport {
        mode: config.mode,
        max_total_bytes: config.max_total_bytes,
        low_water_bytes: config.low_water_bytes,
        targets_discovered,
        targets_reaped: reaped_roots.len(),
        skipped,
        actions,
        bytes_before,
        bytes_reclaimed,
        bytes_after,
        files_removed,
        dirs_removed,
        within_ceiling: bytes_after <= config.max_total_bytes,
    })
}

enum Authenticity {
    Authentic,
    SourceModule,
    Unverified,
}

fn classify_authenticity<F>(
    fs: &F,
    candidate: &Path,
    is_scratch: bool,
) -> Result<Authenticity, RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    let entries = list_dir(fs, candidate)?;
    if entries.iter().any(|name| name.ends_with(".rs")) {
        return Ok(Authenticity::SourceModule);
    }
    let tag_path = candidate.join("CACHEDIR.TAG");
    if inspect_entry(fs, &tag_path)?.kind == ReapEntryKind::File {
        let header = read_header(fs, &tag_path, 128)?;
        if is_authentic_cargo_target_header(&header) {
            return Ok(Authenticity::Authentic);
        }
    }
    for marker in [".rustc_info.json", ".cargo-lock"] {
        if inspect_entry(fs, &candidate.join(marker))?.kind == ReapEntryKind::File {
            return Ok(Authenticity::Authentic);
        }
    }
    if is_scratch
        && entries
            .iter()
            .any(|e| matches!(e.as_str(), "debug" | "release" | "x86_64-unknown-linux-gnu"))
    {
        return Ok(Authenticity::Authentic);
    }
    Ok(Authenticity::Unverified)
}

fn discover_candidates<F>(
    fs: &F,
    dir: &Path,
    depth: usize,
    is_scan_root: bool,
    out: &mut BTreeSet<PathBuf>,
    skipped: &mut Vec<SkippedTargetRecord>,
) -> Result<(), RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    let stat = inspect_entry(fs, dir)?;
    if stat.kind == ReapEntryKind::Symlink {
        if is_scan_root
            || dir
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_candidate_target_dir_name)
        {
            skipped.push(SkippedTargetRecord {
                path: dir.to_path_buf(),
                reason: SkippedTargetReason::SymlinkRejected,
            });
        }
        return Ok(());
    }
    if stat.kind != ReapEntryKind::Directory {
        return Ok(());
    }
    if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
        if is_candidate_target_dir_name(name) {
            out.insert(dir.to_path_buf());
            discover_nested_peer_targets(fs, dir, out)?;
            return Ok(());
        }
        if !is_scan_root && matches!(name, ".git" | "node_modules") {
            return Ok(());
        }
    }
    if depth >= MAX_DISCOVERY_DEPTH {
        return Ok(());
    }
    for name in list_dir(fs, dir)? {
        if matches!(name.as_str(), ".git" | "node_modules") {
            continue;
        }
        let child = dir.join(&name);
        if is_candidate_target_dir_name(&name) {
            out.insert(child.clone());
            discover_nested_peer_targets(fs, &child, out)?;
        } else {
            discover_candidates(fs, &child, depth + 1, false, out, skipped)?;
        }
    }
    Ok(())
}

fn discover_nested_peer_targets<F>(
    fs: &F,
    target_dir: &Path,
    out: &mut BTreeSet<PathBuf>,
) -> Result<(), RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    if inspect_entry(fs, target_dir)?.kind != ReapEntryKind::Directory {
        return Ok(());
    }
    for sub in list_dir(fs, target_dir)? {
        if matches!(
            sub.as_str(),
            "debug" | "release" | "test" | "bench" | "doc" | "tmp" | ".git"
        ) {
            continue;
        }
        let child = target_dir.join(&sub);
        if inspect_entry(fs, &child)?.kind != ReapEntryKind::Directory {
            continue;
        }
        for marker in PROTECTED_ROOT_ENTRIES {
            if inspect_entry(fs, &child.join(marker))?.kind == ReapEntryKind::File {
                out.insert(child);
                break;
            }
        }
    }
    Ok(())
}

fn measure_tree<F>(
    fs: &F,
    root: &Path,
    is_coverage_scratch: bool,
    root_mtime: u64,
    authentic_roots: &BTreeSet<PathBuf>,
) -> Result<TreeSnapshot, RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    let mut newest_mtime_secs = root_mtime;
    walk_target_files(
        fs,
        root,
        root,
        authentic_roots,
        &mut files,
        &mut total_bytes,
        &mut newest_mtime_secs,
    )?;
    Ok(TreeSnapshot {
        root: root.to_path_buf(),
        is_coverage_scratch,
        total_bytes,
        newest_mtime_secs,
        files,
    })
}

fn walk_target_files<F>(
    fs: &F,
    root: &Path,
    current: &Path,
    authentic_roots: &BTreeSet<PathBuf>,
    files: &mut Vec<FileNode>,
    total_bytes: &mut u64,
    newest_mtime_secs: &mut u64,
) -> Result<(), RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    for name in list_dir(fs, current)? {
        let path = current.join(&name);
        if path != root && authentic_roots.contains(&path) {
            continue;
        }
        let stat = inspect_entry(fs, &path)?;
        match stat.kind {
            ReapEntryKind::Symlink | ReapEntryKind::Missing | ReapEntryKind::Other => continue,
            ReapEntryKind::Directory => {
                *newest_mtime_secs = (*newest_mtime_secs).max(stat.mtime_secs);
                walk_target_files(
                    fs,
                    root,
                    &path,
                    authentic_roots,
                    files,
                    total_bytes,
                    newest_mtime_secs,
                )?;
            }
            ReapEntryKind::File => {
                *total_bytes = total_bytes.saturating_add(stat.len);
                *newest_mtime_secs = (*newest_mtime_secs).max(stat.mtime_secs);
                let rel_components = path
                    .strip_prefix(root)
                    .ok()
                    .map(|rel| {
                        rel.components()
                            .filter_map(|c| c.as_os_str().to_str().map(str::to_owned))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                files.push(FileNode {
                    path,
                    rel_components,
                    len: stat.len,
                    mtime_secs: stat.mtime_secs,
                    executable: stat.executable,
                });
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn reap_within_target<F>(
    fs: &F,
    config: &TargetReapConfig,
    now_secs: u64,
    tree: &TreeSnapshot,
    removed_paths: &mut BTreeSet<PathBuf>,
    actions: &mut Vec<ReapActionRecord>,
    bytes_reclaimed: &mut u64,
    files_removed: &mut usize,
    dirs_removed: &mut usize,
    reaped_roots: &mut BTreeSet<PathBuf>,
    high_water_pool: &mut Vec<EvictUnit>,
) -> Result<(), RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    // Group `<profile>/incremental` directories first.
    let mut incremental_dirs = BTreeSet::new();
    for file in &tree.files {
        if let Some(inc_dir) = incremental_root_for(&tree.root, &file.rel_components) {
            incremental_dirs.insert(inc_dir);
        }
    }
    for inc_dir in incremental_dirs {
        let (inc_bytes, inc_newest) = tree
            .files
            .iter()
            .filter(|f| f.path.starts_with(&inc_dir))
            .fold((0u64, 0u64), |(b, m), f| {
                (b.saturating_add(f.len), m.max(f.mtime_secs))
            });
        if inc_bytes == 0 {
            continue;
        }
        if now_secs.saturating_sub(inc_newest) >= config.incremental_ttl_secs {
            apply_remove_dir(
                fs,
                config.mode,
                &inc_dir,
                ReapTier::IncrementalCache,
                inc_bytes,
                actions,
            )?;
            removed_paths.insert(inc_dir);
            reaped_roots.insert(tree.root.clone());
            *bytes_reclaimed = bytes_reclaimed.saturating_add(inc_bytes);
            *dirs_removed += 1;
        } else {
            high_water_pool.push(EvictUnit {
                path: inc_dir,
                bytes: inc_bytes,
                mtime_secs: inc_newest,
                is_dir: true,
            });
        }
    }

    // Evaluate individual files in `<profile>/deps/` and other profile subtrees.
    let file_by_path: BTreeSet<PathBuf> = tree.files.iter().map(|f| f.path.clone()).collect();
    for file in &tree.files {
        if is_already_covered(removed_paths, &file.path) {
            continue;
        }
        if file.rel_components.len() == 1
            && PROTECTED_ROOT_ENTRIES.contains(&file.rel_components[0].as_str())
        {
            continue;
        }
        let file_name = file
            .rel_components
            .last()
            .map(String::as_str)
            .unwrap_or_default();
        if file_name == ".cargo-lock" {
            continue;
        }

        let in_deps = is_profile_subdir(&file.rel_components, "deps");
        if in_deps
            && is_hashed_linked_test_binary(file_name, file.executable)
            && now_secs.saturating_sub(file.mtime_secs) >= config.test_bin_ttl_secs
        {
            apply_remove_file(
                fs,
                config.mode,
                &file.path,
                ReapTier::LinkedTestBinary,
                file.len,
                actions,
            )?;
            removed_paths.insert(file.path.clone());
            reaped_roots.insert(tree.root.clone());
            *bytes_reclaimed = bytes_reclaimed.saturating_add(file.len);
            *files_removed += 1;

            let dep_companion = file.path.with_extension("d");
            if file_by_path.contains(&dep_companion)
                && !is_already_covered(removed_paths, &dep_companion)
            {
                if let Some(companion_node) = tree.files.iter().find(|n| n.path == dep_companion) {
                    apply_remove_file(
                        fs,
                        config.mode,
                        &companion_node.path,
                        ReapTier::LinkedTestBinary,
                        companion_node.len,
                        actions,
                    )?;
                    removed_paths.insert(companion_node.path.clone());
                    *bytes_reclaimed = bytes_reclaimed.saturating_add(companion_node.len);
                    *files_removed += 1;
                }
            }
            continue;
        }

        if now_secs.saturating_sub(file.mtime_secs) >= config.max_age_secs {
            apply_remove_file(
                fs,
                config.mode,
                &file.path,
                ReapTier::ExpiredArtifact,
                file.len,
                actions,
            )?;
            removed_paths.insert(file.path.clone());
            reaped_roots.insert(tree.root.clone());
            *bytes_reclaimed = bytes_reclaimed.saturating_add(file.len);
            *files_removed += 1;
            continue;
        }

        high_water_pool.push(EvictUnit {
            path: file.path.clone(),
            bytes: file.len,
            mtime_secs: file.mtime_secs,
            is_dir: false,
        });
    }
    Ok(())
}

fn incremental_root_for(root: &Path, rel: &[String]) -> Option<PathBuf> {
    if rel.len() >= 2 && KNOWN_PROFILES.contains(&rel[0].as_str()) && rel[1] == "incremental" {
        return Some(root.join(&rel[0]).join("incremental"));
    }
    if rel.len() >= 3 && KNOWN_PROFILES.contains(&rel[1].as_str()) && rel[2] == "incremental" {
        return Some(root.join(&rel[0]).join(&rel[1]).join("incremental"));
    }
    None
}

fn is_profile_subdir(rel: &[String], subdir: &str) -> bool {
    (rel.len() == 3 && KNOWN_PROFILES.contains(&rel[0].as_str()) && rel[1] == subdir)
        || (rel.len() == 4 && KNOWN_PROFILES.contains(&rel[1].as_str()) && rel[2] == subdir)
}

fn is_already_covered(removed: &BTreeSet<PathBuf>, candidate: &Path) -> bool {
    removed.iter().any(|r| candidate.starts_with(r))
}

fn apply_remove_file<F>(
    fs: &F,
    mode: ReapMode,
    path: &Path,
    tier: ReapTier,
    bytes: u64,
    actions: &mut Vec<ReapActionRecord>,
) -> Result<(), RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    if mode == ReapMode::Enforce {
        match fs.execute(TargetReapFsRequest::RemoveFile(path.to_path_buf()))? {
            TargetReapFsResponse::Unit => {}
            other => {
                return Err(RepoToolError::Io(format!(
                    "unexpected RemoveFile response: {other:?}"
                )))
            }
        }
    }
    actions.push(ReapActionRecord {
        path: path.to_path_buf(),
        tier,
        reclaimed_bytes: bytes,
        is_dir: false,
    });
    Ok(())
}

fn apply_remove_dir<F>(
    fs: &F,
    mode: ReapMode,
    path: &Path,
    tier: ReapTier,
    bytes: u64,
    actions: &mut Vec<ReapActionRecord>,
) -> Result<(), RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    if mode == ReapMode::Enforce {
        match fs.execute(TargetReapFsRequest::RemoveDirAll(path.to_path_buf()))? {
            TargetReapFsResponse::Unit => {}
            other => {
                return Err(RepoToolError::Io(format!(
                    "unexpected RemoveDirAll response: {other:?}"
                )))
            }
        }
    }
    actions.push(ReapActionRecord {
        path: path.to_path_buf(),
        tier,
        reclaimed_bytes: bytes,
        is_dir: true,
    });
    Ok(())
}

fn now_unix_secs<F>(fs: &F) -> Result<u64, RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    match fs.execute(TargetReapFsRequest::NowUnixSecs)? {
        TargetReapFsResponse::UnixSecs(s) => Ok(s),
        other => Err(RepoToolError::Io(format!(
            "unexpected NowUnixSecs response: {other:?}"
        ))),
    }
}

fn inspect_entry<F>(fs: &F, path: &Path) -> Result<ReapEntryStat, RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    match fs.execute(TargetReapFsRequest::InspectEntry(path.to_path_buf()))? {
        TargetReapFsResponse::Stat(stat) => Ok(stat),
        other => Err(RepoToolError::Io(format!(
            "unexpected InspectEntry response: {other:?}"
        ))),
    }
}

fn read_header<F>(fs: &F, path: &Path, max_bytes: usize) -> Result<Vec<u8>, RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    match fs.execute(TargetReapFsRequest::ReadHeader {
        path: path.to_path_buf(),
        max_bytes,
    })? {
        TargetReapFsResponse::Bytes(bytes) => Ok(bytes),
        other => Err(RepoToolError::Io(format!(
            "unexpected ReadHeader response: {other:?}"
        ))),
    }
}

fn list_dir<F>(fs: &F, path: &Path) -> Result<Vec<String>, RepoToolError>
where
    F: IoClient<
        Request = TargetReapFsRequest,
        Response = TargetReapFsResponse,
        Error = RepoToolError,
    >,
{
    match fs.execute(TargetReapFsRequest::ListDir(path.to_path_buf()))? {
        TargetReapFsResponse::Entries(entries) => Ok(entries),
        other => Err(RepoToolError::Io(format!(
            "unexpected ListDir response: {other:?}"
        ))),
    }
}
