//! Exercise real inode changes, path replacement and raw profile selection on owned storage.
use super::super::workspace_measurement::inputs::{profiles, ObjectInventory};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use uuid::Uuid;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("forge-coverage-inputs-{}", Uuid::new_v4()));
        fs::create_dir(&p).unwrap();
        fs::create_dir(p.join("debug")).unwrap();
        Self(p)
    }
    fn executable(&self, name: &str) {
        let p = self.0.join("debug").join(name);
        fs::write(&p, b"fixture object").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn removing_adding_replacing_and_modifying_objects_change_the_precompiled_inventory() {
    let root = Fixture::new();
    assert!(ObjectInventory::capture(&root.0).is_err());
    root.executable("a");
    root.executable("b");
    let original = ObjectInventory::capture(&root.0).unwrap();
    assert_eq!(ObjectInventory::capture(&root.0).unwrap(), original);
    fs::write(root.0.join("debug/a"), b"different").unwrap();
    assert_ne!(ObjectInventory::capture(&root.0).unwrap(), original);
    fs::remove_file(root.0.join("debug/a")).unwrap();
    assert_ne!(ObjectInventory::capture(&root.0).unwrap(), original);
    root.executable("a");
    root.executable("c");
    assert_ne!(ObjectInventory::capture(&root.0).unwrap(), original);
    symlink(root.0.join("debug/a"), root.0.join("debug/link")).unwrap();
    assert!(ObjectInventory::capture(&root.0).is_err());
}
#[test]
fn only_fresh_scoped_single_link_profiles_can_reach_the_reporter() {
    let root = Fixture::new();
    let uid = nix::unistd::getuid().as_raw();
    assert!(profiles(&root.0, uid, false).is_err());
    let raw = root.0.join("forge-123-456_0.profraw");
    fs::write(&raw, b"profile").unwrap();
    profiles(&root.0, uid, false).unwrap();
    let other = root.0.join("other.profraw");
    fs::hard_link(&raw, &other).unwrap();
    assert!(profiles(&root.0, uid, false).is_err());
    fs::remove_file(&other).unwrap();
    symlink(&raw, &other).unwrap();
    assert!(profiles(&root.0, uid, false).is_err());
    fs::remove_file(other).unwrap();
    fs::write(root.0.join("stale.profdata"), b"stale").unwrap();
    assert!(profiles(&root.0, uid, false).is_err());
    fs::remove_file(root.0.join("stale.profdata")).unwrap();
    profiles(&root.0, uid, true).unwrap();
    assert!(!raw.exists());
}
