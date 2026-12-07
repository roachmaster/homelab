use super::super::session::*;
use crate::verifier::cargo_cache::{
    capture_sources, CacheKey, CacheLayout, CacheOutcome, CargoCacheConfig, NativeCargoCache,
};
use crate::verifier::filesystem::write_new;
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
struct Fixture {
    root: PathBuf,
    cache: NativeCargoCache,
    uid: u32,
    gid: u32,
}
impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("native-cache-session-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = nix::unistd::geteuid().as_raw();
        let gid = nix::unistd::getegid().as_raw();
        Self {
            cache: NativeCargoCache {
                config: CargoCacheConfig {
                    enabled: true,
                    root: root.join("cache"),
                    max_total_bytes: 64 * 1024 * 1024,
                    max_entries: 8,
                    max_age_seconds: 86400,
                    seed_from_main: true,
                    seed_from_siblings: true,
                },
                owner: uid,
                group: gid,
            },
            root,
            uid,
            gid,
        }
    }
    fn key(&self, scope: &str) -> CacheKey {
        CacheKey {
            project_alias: "homelab".into(),
            branch_scope: scope.into(),
            compat_key: "a".repeat(64),
            compat_inputs: json!({"native_format":1}),
        }
    }
    fn layout(&self, name: &str, compiled: bool) -> CacheLayout {
        let base = self.root.join(name);
        fs::create_dir(&base).unwrap();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).unwrap();
        let layout = CacheLayout {
            source: base.join("source"),
            target: base.join("target"),
            package_targets: base.join("package-targets"),
        };
        for path in [&layout.source, &layout.target, &layout.package_targets] {
            fs::create_dir(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(layout.source.join("Cargo.toml"), b"real source").unwrap();
        fs::set_permissions(
            layout.source.join("Cargo.toml"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        fs::create_dir(layout.package_targets.join("per-manifest")).unwrap();
        fs::set_permissions(
            layout.package_targets.join("per-manifest"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        if compiled {
            fs::write(layout.target.join("built"), b"compiled bytes").unwrap();
            fs::set_permissions(
                layout.target.join("built"),
                fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        layout
    }
    fn lease(&self) -> CacheLease {
        CacheLease::open(
            self.cache.clone(),
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
        )
        .unwrap()
    }
    fn publish(&self, lease: &CacheLease, scope: &str, layout: &CacheLayout) -> CacheOutcome {
        let action = uuid::Uuid::new_v4().to_string();
        let source = capture_sources(&layout.source, &["Cargo.toml".into()], self.uid).unwrap();
        let (publication, outcome) = lease
            .stage(
                &self.key(scope),
                layout,
                source,
                self.uid,
                &action,
                &AtomicBool::new(false),
            )
            .unwrap();
        let result = json!({"action_id":action,"status":"passed","cleanup_confirmed":true,"cache":{"publish_status":"published"}});
        publication
            .finish(
                &self.root.join(format!("{action}.json")),
                &result,
                self.gid,
                &AtomicBool::new(false),
                &self.root.join("cancelled"),
            )
            .unwrap();
        outcome
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
#[test]
fn real_main_publication_seeds_branch_without_touching_main_and_owned_restore_updates_lru() {
    let f = Fixture::new();
    let lease = f.lease();
    let main = f.layout("main", true);
    let published = f.publish(&lease, "main", &main);
    assert_eq!(published.status, "published");
    let entry = lease.ensure_entry(&f.key("main")).unwrap();
    let before = fs::read(entry.join("last_used.json")).unwrap();
    std::thread::sleep(Duration::from_millis(2));
    let fresh = f.layout("branch", false);
    let outcome = lease
        .restore(
            &f.key("branch/feature-codex"),
            &fresh,
            (f.uid, f.gid),
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(outcome.status, "hit_main_seed");
    assert_eq!(outcome.source_scope.as_deref(), Some("main"));
    assert_eq!(
        fs::read(fresh.target.join("built")).unwrap(),
        b"compiled bytes"
    );
    assert_eq!(fs::read(entry.join("last_used.json")).unwrap(), before);
    let branch = f.publish(&lease, "branch/feature-codex", &fresh);
    assert_eq!(branch.status, "published");
    std::thread::sleep(Duration::from_millis(2));
    let next = f.layout("next", false);
    assert_eq!(
        lease
            .restore(
                &f.key("branch/feature-codex"),
                &next,
                (f.uid, f.gid),
                &AtomicBool::new(false)
            )
            .unwrap()
            .status,
        "hit_branch"
    );
}
#[test]
fn entry_bound_evicts_lru_but_preserves_an_unknown_pending_transaction() {
    let mut f = Fixture::new();
    f.cache.config.max_entries = 1;
    let lease = f.lease();
    let first = f.layout("first", true);
    f.publish(&lease, "main", &first);
    let main_entry = lease.ensure_entry(&f.key("main")).unwrap();
    write_new(
        &main_entry.join(PENDING),
        b"{\"unrecognized\":true}",
        f.uid,
        f.gid,
        0o600,
    )
    .unwrap();
    let next = f.layout("next", true);
    let source = capture_sources(&next.source, &["Cargo.toml".into()], f.uid).unwrap();
    assert!(
        matches!(lease.stage(&f.key("branch/new"),&next,source,f.uid,&uuid::Uuid::new_v4().to_string(),&AtomicBool::new(false)),Err(e) if e=="cache_capacity_exceeded")
    );
    assert_eq!(
        fs::read(main_entry.join(PENDING)).unwrap(),
        b"{\"unrecognized\":true}"
    );
    fs::remove_file(main_entry.join(PENDING)).unwrap();
    f.publish(&lease, "branch/new", &next);
    assert!(!main_entry.exists());
}
#[test]
fn main_never_seeds_branch_and_branches_prefer_compatible_sibling_before_main() {
    let f = Fixture::new();
    let lease = f.lease();
    let branch = f.layout("branch", true);
    f.publish(&lease, "branch/feature-codex", &branch);
    std::thread::sleep(Duration::from_millis(2));
    let main = f.layout("main", false);
    assert_eq!(
        lease
            .restore(
                &f.key("main"),
                &main,
                (f.uid, f.gid),
                &AtomicBool::new(false)
            )
            .unwrap()
            .status,
        "miss"
    );
    assert!(fs::read_dir(&main.target).unwrap().next().is_none());
    let actual_main = f.layout("actual-main", true);
    f.publish(&lease, "main", &actual_main);
    std::thread::sleep(Duration::from_millis(2));
    let fresh = f.layout("fresh-branch", false);
    let selected = lease
        .restore(
            &f.key("branch/new"),
            &fresh,
            (f.uid, f.gid),
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(selected.status, "hit_sibling_seed");
    assert_eq!(
        selected.source_scope.as_deref(),
        Some("branch/feature-codex")
    );
}
#[test]
fn same_cache_lease_is_exclusive_and_cancelled_restore_preserves_manifest_directories() {
    let f = Fixture::new();
    let lease = f.lease();
    let first = f.layout("first", true);
    f.publish(&lease, "main", &first);
    assert!(
        matches!(CacheLease::open(f.cache.clone(),Instant::now()+Duration::from_millis(20),&AtomicBool::new(false)),Err(e) if e=="cache_lock_cancelled")
    );
    std::thread::sleep(Duration::from_millis(2));
    let fresh = f.layout("fresh", false);
    assert!(
        matches!(lease.restore(&f.key("main"),&fresh,(f.uid,f.gid),&AtomicBool::new(true)),Err(e) if e=="cache_cancelled")
    );
    assert!(fresh.package_targets.join("per-manifest").is_dir());
    assert!(fs::read_dir(&fresh.target).unwrap().next().is_none());
}

#[test]
fn actual_cargo_reuses_unchanged_snapshot_and_recompiles_changed_source() {
    use crate::verifier::{ExecutionRequest, NativeProcess, ProcessAuthority};
    use forge_core::io_client::IoClient;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    fn secure(path: &Path) {
        let info = fs::symlink_metadata(path).unwrap();
        if info.is_dir() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            for item in fs::read_dir(path).unwrap().flatten() {
                secure(&item.path());
            }
        } else {
            assert!(info.is_file());
            let mode = if info.mode() & 0o111 != 0 {
                0o700
            } else {
                0o600
            };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
    let f = Fixture::new();
    let lease = f.lease();
    let layout = f.layout("actual", false);
    fs::write(
        layout.source.join("Cargo.toml"),
        b"[package]\nname=\"native_cache_probe\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
    )
    .unwrap();
    fs::create_dir(layout.source.join("src")).unwrap();
    fs::write(
        layout.source.join("src/main.rs"),
        b"fn main(){println!(\"old\");}\n",
    )
    .unwrap();
    let cargo = PathBuf::from(env!("CARGO"));
    let bin = cargo.parent().unwrap();
    let home = f.root.join("cargo-home");
    fs::create_dir(&home).unwrap();
    let execute = |argv: Vec<String>| {
        let log_path = f.root.join(format!("{}.log", uuid::Uuid::new_v4()));
        let log = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&log_path)
            .unwrap();
        let env = BTreeMap::from([
            ("PATH".into(), format!("{}:/usr/bin:/bin", bin.display())),
            ("CARGO_HOME".into(), home.to_string_lossy().into_owned()),
            ("HOME".into(), home.to_string_lossy().into_owned()),
            ("CARGO_INCREMENTAL".into(), "0".into()),
        ]);
        let result = NativeProcess
            .execute(ExecutionRequest {
                argv,
                cwd: Some(layout.source.clone()),
                env,
                deadline: Instant::now() + Duration::from_secs(120),
                max_output: 1024 * 1024,
                cancellation: Arc::new(AtomicBool::new(false)),
                cancellation_file: None,
                log: Some(log),
                authority: ProcessAuthority::TrustedObservation,
            })
            .unwrap();
        let text = String::from_utf8(fs::read(log_path).unwrap()).unwrap();
        assert_eq!(result.code, 0, "{text}");
        (result.stdout, text)
    };
    let command = || {
        vec![
            cargo.to_string_lossy().into_owned(),
            "build".into(),
            "--offline".into(),
            "--verbose".into(),
            "--target-dir".into(),
            layout.target.to_string_lossy().into_owned(),
        ]
    };
    execute(command());
    secure(&layout.source);
    secure(&layout.target);
    let paths = vec![
        "Cargo.toml".into(),
        "Cargo.lock".into(),
        "src/main.rs".into(),
    ];
    let inventory = capture_sources(&layout.source, &paths, f.uid).unwrap();
    let action = uuid::Uuid::new_v4().to_string();
    let (pending, _) = lease
        .stage(
            &f.key("main"),
            &layout,
            inventory,
            f.uid,
            &action,
            &AtomicBool::new(false),
        )
        .unwrap();
    pending.finish(&f.root.join(format!("{action}.json")),&json!({"action_id":action,"status":"passed","cleanup_confirmed":true,"cache":{"publish_status":"published"}}),f.gid,&AtomicBool::new(false),&f.root.join("cancelled")).unwrap();
    let fresh = || {
        for target in [&layout.target, &layout.package_targets] {
            fs::remove_dir_all(target).unwrap();
            fs::create_dir(target).unwrap();
            fs::set_permissions(target, fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(2));
        for path in &paths {
            let path = layout.source.join(path);
            let data = fs::read(&path).unwrap();
            fs::write(path, data).unwrap();
        }
    };
    fresh();
    lease
        .restore(
            &f.key("main"),
            &layout,
            (f.uid, f.gid),
            &AtomicBool::new(false),
        )
        .unwrap();
    let (_, log) = execute(command());
    assert!(log.contains("Fresh native_cache_probe"), "{log}");
    let executable = layout
        .target
        .join("debug/native_cache_probe")
        .to_string_lossy()
        .into_owned();
    assert_eq!(execute(vec![executable.clone()]).0, b"old\n");
    fresh();
    fs::write(
        layout.source.join("src/main.rs"),
        b"fn main(){println!(\"new\");}\n",
    )
    .unwrap();
    lease
        .restore(
            &f.key("main"),
            &layout,
            (f.uid, f.gid),
            &AtomicBool::new(false),
        )
        .unwrap();
    let (_, log) = execute(command());
    assert!(log.contains("Compiling native_cache_probe"), "{log}");
    assert_eq!(execute(vec![executable]).0, b"new\n");
}
