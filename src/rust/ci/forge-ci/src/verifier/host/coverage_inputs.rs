//! Preserve the pre-execution ELF inventory and accept only fresh, regular LLVM inputs.
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// Device, inode, ctime and size are observed by the privileged supervisor after the
/// entire build UID quiesces. The child cannot restore an inode's kernel change time.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
struct FileIdentity(u64, u64, i64, i64, u64);
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ObjectInventory(BTreeMap<PathBuf, FileIdentity>);

impl ObjectInventory {
    /// Bind the same sorted object names and kernel identities used for the
    /// before/after quiescence checks to the retained workspace report.
    pub(super) fn digest(&self) -> Result<String, String> {
        serde_json::to_vec(&self.0)
            .map(|raw| crate::verifier::filesystem::digest(&raw))
            .map_err(|_| "coverage_inventory_path".into())
    }

    pub(super) fn capture(target: &Path) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        let mut directories = vec![target.to_owned()];
        let mut entries = 0usize;
        while let Some(dir) = directories.pop() {
            for entry in fs::read_dir(&dir).map_err(|_| "coverage_inventory_unavailable")? {
                let path = entry.map_err(|_| "coverage_inventory_unavailable")?.path();
                entries += 1;
                if entries > 1_000_000 {
                    return Err("coverage_inventory_limit".into());
                }
                let relative = path
                    .strip_prefix(target)
                    .map_err(|_| "coverage_inventory_path")?;
                let m =
                    fs::symlink_metadata(&path).map_err(|_| "coverage_inventory_unavailable")?;
                if m.is_dir() {
                    // The pinned exporter skips incremental state, Cargo fingerprints and
                    // v1 build-script OUT_DIR. They can contain arbitrary generated data.
                    let component = path.file_name();
                    if matches!(
                        component.and_then(OsStr::to_str),
                        Some("incremental" | ".fingerprint" | "fingerprint")
                    ) || component == Some(OsStr::new("out"))
                        && relative.starts_with("debug/build")
                    {
                        continue;
                    }
                    directories.push(path);
                    continue;
                }
                if m.file_type().is_symlink() {
                    return Err("symlink_in_coverage_object_tree".into());
                }
                if !m.is_file() {
                    return Err("special_coverage_object".into());
                }
                if m.mode() & 0o111 != 0 {
                    files.insert(
                        relative.to_owned(),
                        FileIdentity(m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len()),
                    );
                }
            }
        }
        if files.is_empty() {
            return Err("empty_coverage_object_inventory".into());
        }
        Ok(Self(files))
    }
}

/// After the test phase quiesces, bind the exact raw inputs used by both
/// reporters. The reporter may create its merged .profdata in the same target.
pub(super) fn raw_identity(target: &Path) -> Result<String, String> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(target).map_err(|_| "coverage_profiles_unavailable")? {
        let entry = entry.map_err(|_| "coverage_profiles_unavailable")?;
        let path = entry.path();
        if path.extension() != Some(OsStr::new("profraw")) {
            continue;
        }
        let m = fs::symlink_metadata(path).map_err(|_| "coverage_profiles_unavailable")?;
        if !m.is_file() {
            return Err("invalid_coverage_profile".into());
        }
        files.insert(
            PathBuf::from(entry.file_name()),
            FileIdentity(m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len()),
        );
    }
    if files.is_empty() {
        return Err("no_coverage_profiles".into());
    }
    ObjectInventory(files).digest()
}

/// The reporter merges all top-level raw profiles or falls back to a prior indexed
/// profile. Remove prebuild profiles and refuse any precomputed index before reporting.
pub(super) fn profiles(target: &Path, uid: u32, discard: bool) -> Result<(), String> {
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in fs::read_dir(target).map_err(|_| "coverage_profiles_unavailable")? {
        let entry = entry.map_err(|_| "coverage_profiles_unavailable")?;
        let path = entry.path();
        if path.extension() == Some(OsStr::new("profdata")) {
            return Err("unexpected_premerged_coverage".into());
        }
        if path.extension() != Some(OsStr::new("profraw")) {
            continue;
        }
        let name = entry.file_name();
        let valid = name
            .to_str()
            .and_then(|n| n.strip_prefix("forge-"))
            .and_then(|n| n.strip_suffix(".profraw"))
            .is_some_and(|n| {
                n.split_once('-').is_some_and(|(pid, signature)| {
                    !pid.is_empty()
                        && pid.bytes().all(|b| b.is_ascii_digit())
                        && signature.split_once('_').is_some_and(|(module, pool)| {
                            !module.is_empty()
                                && !pool.is_empty()
                                && module
                                    .bytes()
                                    .chain(pool.bytes())
                                    .all(|b| b.is_ascii_digit())
                        })
                })
            });
        let m = fs::symlink_metadata(&path).map_err(|_| "coverage_profiles_unavailable")?;
        count += 1;
        bytes = bytes.checked_add(m.len()).ok_or("coverage_profile_limit")?;
        if !valid
            || !m.is_file()
            || m.uid() != uid
            || m.nlink() != 1
            || m.len() == 0
            || count > 65536
            || bytes > 64 * 1024 * 1024 * 1024
        {
            return Err("invalid_coverage_profile".into());
        }
        if discard {
            fs::remove_file(path).map_err(|_| "coverage_profile_cleanup_failed")?;
        }
    }
    if !discard && count == 0 {
        return Err("no_coverage_profiles".into());
    }
    Ok(())
}

/// Keep the Cargo registry paths stable between compilation and execution while
/// giving the next child a fresh home. No candidate-authored configuration survives.
pub(super) fn retire(path: &Path) -> Result<(), String> {
    match fs::rename(path, path.with_extension("spent")) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("coverage_scratch_rotation_failed".into()),
    }
}
