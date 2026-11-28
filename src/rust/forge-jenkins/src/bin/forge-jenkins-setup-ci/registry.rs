//! Explicit root-only selection of an immutable, content-named offline registry.
//! No job or live selector is changed by loading this input.
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const PREFIX: &str = "cargo-registry-v4-";
const MAX_ENTRIES: usize = 200000;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
#[derive(Serialize)]
#[serde(untagged)]
enum Entry {
    Directory {
        mode: u32,
        path: String,
        #[serde(rename = "type")]
        kind: &'static str,
    },
    File {
        bytes: u64,
        mode: u32,
        path: String,
        sha256: String,
        #[serde(rename = "type")]
        kind: &'static str,
    },
}
impl Entry {
    fn path(&self) -> &str {
        match self {
            Self::Directory { path, .. } | Self::File { path, .. } => path,
        }
    }
}
fn same(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.gid() == b.gid()
        && a.nlink() == b.nlink()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
struct Inventory {
    rows: Vec<Entry>,
    bytes: u64,
    owner: u32,
    group: u32,
}
impl Inventory {
    fn walk(&mut self, root: &Path, here: &Path, depth: usize) -> Result<(), String> {
        if depth > 64 {
            return Err("Registry depth bound exceeded".into());
        }
        let before = fs::symlink_metadata(here).map_err(|_| "Registry directory unavailable")?;
        if !before.is_dir()
            || before.uid() != self.owner
            || before.gid() != self.group
            || before.mode() & 0o7777 != 0o555
        {
            return Err("Registry directory is not sealed with its intended owner/group".into());
        }
        let mut children = Vec::new();
        for item in fs::read_dir(here).map_err(|_| "Registry inventory unavailable")? {
            if children.len() >= MAX_ENTRIES {
                return Err("Registry entry bound exceeded".into());
            }
            children.push(item.map_err(|_| "Registry inventory unavailable")?.path());
        }
        children.sort();
        for path in children {
            if self.rows.len() >= MAX_ENTRIES {
                return Err("Registry entry bound exceeded".into());
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| "Registry path escaped")?
                .to_str()
                .ok_or("Non-UTF8 registry path")?
                .to_string();
            if relative.len() > 2048 || relative.chars().any(char::is_control) {
                return Err("Invalid registry path".into());
            }
            let info = fs::symlink_metadata(&path).map_err(|_| "Registry entry unavailable")?;
            if info.is_dir() {
                self.rows.push(Entry::Directory {
                    mode: 0o555,
                    path: relative,
                    kind: "directory",
                });
                self.walk(root, &path, depth + 1)?;
            } else {
                let mut input = OpenOptions::new()
                    .read(true)
                    .custom_flags(
                        nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC,
                    )
                    .open(&path)
                    .map_err(|_| "Registry file unavailable")?;
                let before = input.metadata().map_err(|_| "Registry file unavailable")?;
                let mode = before.mode() & 0o7777;
                if !before.is_file()
                    || before.uid() != self.owner
                    || before.gid() != self.group
                    || before.nlink() != 1
                    || !matches!(mode, 0o444 | 0o555)
                    || before.len() > 256 * 1024 * 1024
                {
                    return Err("Registry file is not sealed with its intended owner/group".into());
                }
                self.bytes = self
                    .bytes
                    .checked_add(before.len())
                    .ok_or("Registry byte bound exceeded")?;
                if self.bytes > MAX_BYTES {
                    return Err("Registry byte bound exceeded".into());
                }
                let mut hash = Sha256::new();
                let mut length = 0u64;
                let mut buffer = vec![0u8; 1024 * 1024];
                loop {
                    let count = input
                        .read(&mut buffer)
                        .map_err(|_| "Registry file read failed")?;
                    if count == 0 {
                        break;
                    }
                    length = length
                        .checked_add(count as u64)
                        .ok_or("Registry byte bound exceeded")?;
                    if length > before.len() {
                        return Err("Registry file changed".into());
                    }
                    hash.update(&buffer[..count]);
                }
                if length != before.len()
                    || !same(
                        &before,
                        &input.metadata().map_err(|_| "Registry file unavailable")?,
                    )
                    || !same(
                        &before,
                        &fs::symlink_metadata(&path).map_err(|_| "Registry file unavailable")?,
                    )
                {
                    return Err("Registry file changed".into());
                }
                self.rows.push(Entry::File {
                    bytes: length,
                    mode,
                    path: relative,
                    sha256: format!("{:x}", hash.finalize()),
                    kind: "file",
                });
            }
        }
        if !same(
            &before,
            &fs::symlink_metadata(here).map_err(|_| "Registry directory unavailable")?,
        ) {
            return Err("Registry directory changed".into());
        }
        Ok(())
    }
    fn seal(mut self, root: &Path) -> Result<String, String> {
        self.walk(root, root, 0)?;
        if self.rows.is_empty() {
            return Err("Registry is empty".into());
        }
        self.rows.sort_by(|a, b| a.path().cmp(b.path()));
        Ok(format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&self.rows).map_err(|_| "Registry seal encoding failed")?
            )
        ))
    }
}

#[derive(Debug)]
pub(super) struct Selection {
    path: PathBuf,
}
impl Selection {
    pub(super) fn load(path: &Path) -> Result<Self, String> {
        if !nix::unistd::geteuid().is_root() {
            return Err("Registry selection requires root".into());
        }
        super::bundle::trusted_directory(Path::new("/opt/forge-ci"))?;
        Self::load_under(path, Path::new("/opt/forge-ci"), 0, 0)
    }
    fn load_under(path: &Path, parent: &Path, owner: u32, group: u32) -> Result<Self, String> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("Invalid registry selection path")?;
        let suffix = name
            .strip_prefix(PREFIX)
            .ok_or("Registry needs a content-named v4 sibling")?;
        if suffix.len() != 16
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || path.as_os_str() != parent.join(name).as_os_str()
        {
            return Err("Registry needs an exact canonical v4 sibling path".into());
        }
        let parent_metadata =
            fs::symlink_metadata(parent).map_err(|_| "Registry parent unavailable")?;
        if !parent_metadata.is_dir()
            || parent_metadata.uid() != owner
            || parent_metadata.gid() != group
            || parent_metadata.mode() & 0o022 != 0
        {
            return Err("Untrusted registry parent".into());
        }
        for required in ["cache", "src", "index"] {
            let info = fs::symlink_metadata(path.join(required))
                .map_err(|_| "Registry cache/src/index input missing")?;
            if !info.is_dir() {
                return Err("Registry cache/src/index input missing".into());
            }
        }
        let seal = Inventory {
            rows: Vec::new(),
            bytes: 0,
            owner,
            group,
        }
        .seal(path)?;
        if !seal.starts_with(suffix) {
            return Err("Registry content seal mismatch".into());
        }
        Ok(Self { path: path.into() })
    }
    pub(super) fn apply(&self, config: &mut Value) -> Result<(), String> {
        let object = config.as_object_mut().ok_or("Expected pipeline object")?;
        object.insert("cargo_registry".into(), serde_json::json!(self.path));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    struct Fixture {
        root: PathBuf,
        path: PathBuf,
        uid: u32,
        gid: u32,
    }
    impl Fixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "registry-selection-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            let path = root.join("staging");
            fs::create_dir(&path).unwrap();
            for name in ["cache", "src", "index"] {
                fs::create_dir(path.join(name)).unwrap();
                fs::set_permissions(path.join(name), fs::Permissions::from_mode(0o555)).unwrap();
            }
            fs::set_permissions(path.join("cache"), fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(path.join("cache/package.crate"), b"actual fixture archive").unwrap();
            fs::set_permissions(
                path.join("cache/package.crate"),
                fs::Permissions::from_mode(0o444),
            )
            .unwrap();
            fs::set_permissions(path.join("cache"), fs::Permissions::from_mode(0o555)).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
            let uid = nix::unistd::geteuid().as_raw();
            let gid = nix::unistd::getegid().as_raw();
            let seal = Inventory {
                rows: Vec::new(),
                bytes: 0,
                owner: uid,
                group: gid,
            }
            .seal(&path)
            .unwrap();
            // Independent canonical inventory golden from the operator's
            // staging format, including directory rows and executable modes.
            assert_eq!(
                seal,
                "1e5bf9bc1d068cd870013afa6c3ac6a7a031c5116ce12b1baafcded92f58a002"
            );
            let final_path = root.join(format!("{PREFIX}{}", &seal[..16]));
            fs::rename(path, &final_path).unwrap();
            Self {
                root,
                path: final_path,
                uid,
                gid,
            }
        }
        fn load(&self) -> Result<Selection, String> {
            Selection::load_under(&self.path, &self.root, self.uid, self.gid)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fn writable(path: &Path) {
                if let Ok(m) = path.symlink_metadata() {
                    if m.is_dir() {
                        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
                        if let Ok(children) = fs::read_dir(path) {
                            for c in children.flatten() {
                                writable(&c.path());
                            }
                        }
                    }
                }
            }
            writable(&self.root);
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn real_config_input_selects_both_scopes_without_changing_other_fields() {
        let f = Fixture::new();
        let selection = f.load().unwrap();
        for native in [false, true] {
            let before = serde_json::json!({"version":1,"build_user":"forge_ci","submitter_user":"fixture","projects":["homelab"],"cargo_registry":"/prior/registry","timeout_seconds":4321,"cargo_cache":{"enabled":true,"max_entries":9},"work_root":"/preserved/work","portal_artifact_export":false});
            let default =
                super::super::configure_pipeline(before.clone(), "fixture", native, None).unwrap();
            assert_eq!(default["cargo_registry"], "/prior/registry");
            let selected = super::super::configure_pipeline(
                before.clone(),
                "fixture",
                native,
                Some(&selection),
            )
            .unwrap();
            assert_eq!(selected["cargo_registry"], serde_json::json!(f.path));
            for key in [
                "timeout_seconds",
                "cargo_cache",
                "work_root",
                "portal_artifact_export",
            ] {
                assert_eq!(selected[key], before[key]);
            }
            assert_eq!(selected["version"], default["version"]);
        }
    }
    #[test]
    fn sealed_path_owner_group_and_content_are_required() {
        let f = Fixture::new();
        assert!(f.load().is_ok());
        assert!(Selection::load_under(&f.path, &f.root, f.uid + 1, f.gid).is_err());
        assert!(Selection::load_under(&f.path, &f.root, f.uid, f.gid + 1).is_err());
        assert!(Selection::load_under(
            &f.root.join(".").join(f.path.file_name().unwrap()),
            &f.root,
            f.uid,
            f.gid
        )
        .is_err());
        fs::set_permissions(
            f.path.join("cache/package.crate"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(f.load().is_err());
        fs::write(f.path.join("cache/package.crate"), b"tampered content").unwrap();
        fs::set_permissions(
            f.path.join("cache/package.crate"),
            fs::Permissions::from_mode(0o444),
        )
        .unwrap();
        assert!(f.load().unwrap_err().contains("seal mismatch"));
    }
    #[test]
    fn links_and_unsealed_directories_are_rejected() {
        let f = Fixture::new();
        fs::set_permissions(f.path.join("cache"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(f.load().is_err());
        fs::remove_file(f.path.join("cache/package.crate")).unwrap();
        symlink("/etc/passwd", f.path.join("cache/package.crate")).unwrap();
        fs::set_permissions(f.path.join("cache"), fs::Permissions::from_mode(0o555)).unwrap();
        assert!(f.load().is_err());
    }
}
