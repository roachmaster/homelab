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
            super::super::pipeline::configure_pipeline(before.clone(), "fixture", native, None)
                .unwrap();
        assert_eq!(default["cargo_registry"], "/prior/registry");
        let selected = super::super::pipeline::configure_pipeline(
            before.clone(),
            "fixture",
            native,
            Some(&selection),
        )
        .unwrap();
        assert_eq!(selected["cargo_registry"], serde_json::json!(f.path));
        for key in ["timeout_seconds", "cargo_cache", "work_root"] {
            assert_eq!(selected[key], before[key]);
        }
        assert_eq!(
            selected["portal_artifact_export"],
            serde_json::json!(native)
        );
        assert_eq!(default["portal_artifact_export"], serde_json::json!(native));
        assert_eq!(selected["version"], default["version"]);
    }
}

#[test]
fn native_setup_upgrades_stale_disabled_portal_artifact_export() {
    let f = Fixture::new();
    let selection = f.load().unwrap();
    let stale_false = serde_json::json!({"version":1,"build_user":"forge_ci","submitter_user":"fixture","projects":["homelab"],"portal_artifact_export":false});
    let omitted = serde_json::json!({"version":1,"build_user":"forge_ci","submitter_user":"fixture","projects":["homelab"]});
    for input in [&stale_false, &omitted] {
        let native_cfg = super::super::pipeline::configure_pipeline(
            input.clone(),
            "fixture",
            true,
            Some(&selection),
        )
        .unwrap();
        assert_eq!(
            native_cfg["portal_artifact_export"],
            serde_json::json!(true),
            "native pipeline must enforce portal_artifact_export=true"
        );
    }
    let non_native =
        super::super::pipeline::configure_pipeline(omitted, "fixture", false, Some(&selection))
            .unwrap();
    assert_eq!(
        non_native["portal_artifact_export"],
        serde_json::json!(false)
    );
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
