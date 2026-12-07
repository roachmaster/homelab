use super::super::cache::*;
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
struct Fixture {
    root: PathBuf,
    cache: NativeCargoCache,
    layout: CacheLayout,
    key: CacheKey,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("native-cache-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let layout = CacheLayout {
            source: root.join("source"),
            target: root.join("target"),
            package_targets: root.join("package-targets"),
        };
        for p in [&layout.source, &layout.target, &layout.package_targets] {
            fs::create_dir(p).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(
            layout.source.join("Cargo.toml"),
            b"[package]\nname='real'\n",
        )
        .unwrap();
        fs::create_dir(layout.target.join("debug")).unwrap();
        fs::write(layout.target.join("debug/output"), b"actual compiled bytes").unwrap();
        fs::create_dir(layout.target.join("debug/.fingerprint")).unwrap();
        fs::write(
            layout.target.join("debug/.fingerprint/build"),
            b"fingerprint",
        )
        .unwrap();
        for p in [
            layout.source.join("Cargo.toml"),
            layout.target.join("debug/output"),
            layout.target.join("debug/.fingerprint/build"),
        ] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        }
        for p in [
            layout.target.join("debug"),
            layout.target.join("debug/.fingerprint"),
        ] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let cache = NativeCargoCache {
            config: CargoCacheConfig {
                enabled: true,
                root: root.join("cache"),
                max_total_bytes: 1024 * 1024,
                max_entries: 8,
                max_age_seconds: 100,
                seed_from_main: true,
                seed_from_siblings: true,
            },
            owner: nix::unistd::geteuid().as_raw(),
            group: nix::unistd::getegid().as_raw(),
        };
        Self {
            root,
            layout,
            cache,
            key: CacheKey {
                project_alias: "homelab".into(),
                branch_scope: "main".into(),
                compat_key: "a".repeat(64),
                compat_inputs: serde_json::json!({"native_format":1}),
            },
        }
    }
    fn sources(&self) -> SourceInventory {
        capture_sources(
            &self.layout.source,
            &["Cargo.toml".into()],
            self.cache.owner,
        )
        .unwrap()
    }
    fn stage(&self) -> Result<StagedSnapshot, String> {
        self.cache.stage_snapshot(
            &self.key,
            &self.layout,
            self.sources(),
            self.cache.owner,
            &AtomicBool::new(false),
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
#[test]
fn snapshot_captures_actual_bytes_and_rejects_corruption_and_extra_inventory() {
    let f = Fixture::new();
    let staged = f.stage().unwrap();
    let meta = f.cache.read_snapshot(&staged.path).unwrap();
    assert_eq!(meta.file_count, 2);
    assert_eq!(
        fs::read(staged.path.join("target/debug/output")).unwrap(),
        b"actual compiled bytes"
    );
    fs::write(staged.path.join("target/extra"), b"not listed").unwrap();
    fs::set_permissions(
        staged.path.join("target/extra"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert_eq!(
        validate_snapshot(&staged.path, &meta, f.cache.owner).unwrap_err(),
        "snapshot_inventory_changed"
    );
    fs::remove_file(staged.path.join("target/extra")).unwrap();
    fs::write(staged.path.join("target/debug/output"), b"changed").unwrap();
    assert!(validate_snapshot(&staged.path, &meta, f.cache.owner).is_err());
}
#[test]
fn snapshot_rejects_symlinks_future_times_cancellation_and_budget_overflow() {
    let f = Fixture::new();
    symlink("output", f.layout.target.join("debug/alias")).unwrap();
    assert_eq!(f.stage().unwrap_err(), "unsafe_cache_entry");
    fs::remove_file(f.layout.target.join("debug/alias")).unwrap();
    let artifact = OpenOptions::new()
        .write(true)
        .open(f.layout.target.join("debug/output"))
        .unwrap();
    set_time(&artifact, now_ns().unwrap() + 10_000_000_000).unwrap();
    assert_eq!(f.stage().unwrap_err(), "future_artifact_timestamp");
    set_time(&artifact, now_ns().unwrap() - 1_000_000).unwrap();
    assert_eq!(
        f.cache
            .stage_snapshot(
                &f.key,
                &f.layout,
                f.sources(),
                f.cache.owner,
                &AtomicBool::new(true)
            )
            .unwrap_err(),
        "cache_cancelled"
    );
    let mut tiny = f.cache.clone();
    tiny.config.max_total_bytes = 1;
    assert!(tiny
        .stage_snapshot(
            &f.key,
            &f.layout,
            f.sources(),
            f.cache.owner,
            &AtomicBool::new(false)
        )
        .is_err());
    assert!(fs::read_dir(&f.cache.config.root).unwrap().next().is_none());
}
#[test]
fn validation_covers_manifest_times_owner_links_modes_and_strict_json() {
    let f = Fixture::new();
    let staged = f.stage().unwrap();
    let mut changed = staged.metadata.clone();
    changed
        .source_inventory
        .get_mut("Cargo.toml")
        .unwrap()
        .sha256 = "bad".into();
    assert_eq!(
        validate_snapshot(&staged.path, &changed, f.cache.owner).unwrap_err(),
        "invalid_snapshot_metadata"
    );
    assert!(validate_snapshot(&staged.path, &staged.metadata, f.cache.owner + 1).is_err());
    let file = staged.path.join("target/debug/output");
    let link = f.root.join("alias");
    fs::hard_link(&file, &link).unwrap();
    assert!(validate_snapshot(&staged.path, &staged.metadata, f.cache.owner).is_err());
    fs::remove_file(link).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(validate_snapshot(&staged.path, &staged.metadata, f.cache.owner).is_err());
    assert!(strict::<Value>(br#"{"version":1,"version":1}"#).is_err());
}
#[test]
fn ordered_restore_rejects_future_and_non_older_snapshot_before_source_alignment() {
    let f = Fixture::new();
    let staged = f.stage().unwrap();
    let meta = staged.metadata;
    let later = meta.published_at_ns + 1;
    validate_timestamp_order(&meta, later, later).unwrap();
    assert_eq!(
        validate_timestamp_order(&meta, meta.published_at_ns - 1, later).unwrap_err(),
        "future_published_at"
    );
    assert_eq!(
        validate_timestamp_order(&meta, later, meta.published_at_ns).unwrap_err(),
        "snapshot_not_older_than_checkout"
    );
    let mut bad = meta;
    bad.max_fingerprint_mtime_ns = bad.max_artifact_mtime_ns + 1;
    assert_eq!(
        validate_timestamp_order(&bad, later, later).unwrap_err(),
        "fingerprint_after_artifact"
    );
}
#[test]
fn build_hardlinks_become_independent_snapshot_files_and_excluded_outputs_are_absent() {
    let f = Fixture::new();
    fs::hard_link(
        f.layout.target.join("debug/output"),
        f.layout.target.join("debug/output-alias"),
    )
    .unwrap();
    fs::create_dir(f.layout.target.join("incremental")).unwrap();
    fs::write(f.layout.target.join("incremental/skip"), b"excluded").unwrap();
    let staged = f.stage().unwrap();
    assert_eq!(staged.metadata.file_count, 3);
    assert_eq!(
        fs::symlink_metadata(staged.path.join("target/debug/output"))
            .unwrap()
            .nlink(),
        1
    );
    assert!(!staged.path.join("target/incremental").exists());
}

#[test]
fn restore_aligns_only_unchanged_sources_after_real_copy_and_rolls_back_cancelled_copy() {
    let f = Fixture::new();
    let staged = f.stage().unwrap();
    let original = staged.metadata.source_inventory["Cargo.toml"].mtime_ns;
    let fresh_time = staged.metadata.published_at_ns + 1_000_000;
    let source = File::open(f.layout.source.join("Cargo.toml")).unwrap();
    set_time(&source, fresh_time).unwrap();
    for root in [&f.layout.target, &f.layout.package_targets] {
        fs::remove_dir_all(root).unwrap();
        fs::create_dir(root).unwrap();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let restored = f
        .cache
        .restore_snapshot(
            &staged.path,
            &f.key,
            &f.layout,
            (f.cache.owner, f.cache.group),
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(restored.status, "restored");
    assert_eq!(restored.files, 2);
    assert_eq!(timestamp(&source.metadata().unwrap()).unwrap(), original);
    assert_eq!(
        fs::read(f.layout.target.join("debug/output")).unwrap(),
        b"actual compiled bytes"
    );
    for root in [&f.layout.target, &f.layout.package_targets] {
        fs::remove_dir_all(root).unwrap();
        fs::create_dir(root).unwrap();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(f.layout.source.join("Cargo.toml"), b"changed source").unwrap();
    set_time(&source, fresh_time).unwrap();
    f.cache
        .restore_snapshot(
            &staged.path,
            &f.key,
            &f.layout,
            (f.cache.owner, f.cache.group),
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(
        timestamp(&source.metadata().unwrap()).unwrap(),
        fresh_time,
        "changed content must retain genuine fresh time"
    );
    for root in [&f.layout.target, &f.layout.package_targets] {
        fs::remove_dir_all(root).unwrap();
        fs::create_dir(root).unwrap();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(
        f.cache
            .restore_snapshot(
                &staged.path,
                &f.key,
                &f.layout,
                (f.cache.owner, f.cache.group),
                &AtomicBool::new(true)
            )
            .unwrap_err(),
        "cache_cancelled"
    );
    assert!(fs::read_dir(&f.layout.target).unwrap().next().is_none());
    assert_eq!(timestamp(&source.metadata().unwrap()).unwrap(), fresh_time);
}
