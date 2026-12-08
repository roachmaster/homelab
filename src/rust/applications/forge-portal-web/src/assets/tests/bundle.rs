use crate::assets::bundle::Assets;
#[cfg(feature = "playtest-mount")]
use crate::assets::scout_mount::{JSON_MIME, REPLAY_ROUTE};
use crate::HostError;
use forge_web_host::assets::UI_ASSET_NAMES as NAMES;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Bundle(PathBuf);

impl Bundle {
    fn new() -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "forge-cooked-test-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let files: Vec<_> = NAMES
            .iter()
            .map(|(name, _)| {
                fs::write(path.join(name), name).unwrap();
                json!({"path": name, "sha256": format!("{:x}", Sha256::digest(name))})
            })
            .collect();
        fs::write(
            path.join("manifest.json"),
            serde_json::to_vec(&json!({"format_version": 1, "abi_version": 19, "files": files}))
                .unwrap(),
        )
        .unwrap();
        Self(path)
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.0.join("game-assets").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn entry(
        &self,
        path: &str,
        kind: &str,
        bytes: &[u8],
        dependencies: &[&str],
        optional_dependencies: &[&str],
    ) -> Value {
        self.write(path, bytes);
        json!({
            "path": path,
            "kind": kind,
            "sha256": format!("{:x}", Sha256::digest(bytes)),
            "dependencies": dependencies,
            "optional_dependencies": optional_dependencies,
        })
    }

    fn populate(&self) -> Value {
        let manifest = json!({
            "version": 1,
            "entries": {
                "room-one": self.entry(
                    "levels/room-one.json", "level", b"room one", &[], &["scout-atlas"],
                ),
                "traversal-yard": self.entry(
                    "levels/traversal-yard.json", "level", b"yard", &[], &["scout-atlas"],
                ),
                "scout-atlas": self.entry(
                    "atlas/manifest.json", "atlas", b"atlas", &["scout-atlas-image"], &[],
                ),
                "scout-atlas-image": self.entry(
                    "atlas/sheet.png", "image", b"image bytes", &[], &[],
                ),
            }
        });
        self.write("manifest.json", &serde_json::to_vec(&manifest).unwrap());
        manifest
    }

    fn load(&self) -> Result<Assets, HostError> {
        Assets::load(&self.0, None)
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn current_ui_abi_assets_are_admitted_with_their_hashes_verified() {
    let bundle = Bundle::new();
    assert!(Assets::load(&bundle.0, None).is_ok());
    fs::write(bundle.0.join("app.wasm"), b"modified bytes").unwrap();
    assert!(matches!(
        Assets::load(&bundle.0, None),
        Err(HostError::Configuration("asset hash/duplicate"))
    ));
}

#[cfg(feature = "playtest-mount")]
#[test]
fn cooked_routes_serve_only_verified_startup_bytes() {
    let bundle = Bundle::new();
    assert!(bundle
        .load()
        .unwrap()
        .get("/playtest/assets/manifest.json")
        .is_none());
    bundle.populate();
    let assets = bundle.load().unwrap();
    bundle.write("levels/room-one.json", b"modified after startup");
    assert_eq!(
        assets.get("/playtest/assets/levels/room-one.json"),
        Some((JSON_MIME, b"room one".as_slice()))
    );
    assert_eq!(
        assets.get("/playtest/assets/atlas/sheet.png"),
        Some(("image/png", b"image bytes".as_slice()))
    );
    for route in [
        "/playtest/assets/levels/../atlas/sheet.png",
        "/playtest/assets/cook-state.json",
        "/game-assets/manifest.json",
    ] {
        assert!(assets.get(route).is_none(), "{route}");
    }
    let after = bundle.load().unwrap();
    assert!(after.get("/playtest/assets/levels/room-one.json").is_none());
    assert!(after
        .get("/playtest/assets/levels/traversal-yard.json")
        .is_some());
    assert!(after.get("/playtest/assets/manifest.json").is_some());
    // The required Forge application assets still reject damage.
    fs::write(bundle.0.join("index.html"), b"bad app bytes").unwrap();
    assert!(bundle.load().is_err());
}

#[cfg(feature = "playtest-mount")]
#[test]
fn replay_archive_requires_matching_manifest_and_level_digests() {
    let bundle = Bundle::new();
    let mut current = bundle.populate();
    let archive = bundle.0.join("archive");
    let previous = serde_json::to_vec(&current).unwrap();
    let digest = format!("{:x}", Sha256::digest(&previous));
    let old = archive.join(&digest);
    fs::create_dir_all(old.join("levels")).unwrap();
    fs::write(old.join("manifest.json"), &previous).unwrap();
    fs::write(old.join("levels/room-one.json"), b"room one").unwrap();
    current["entries"]["room-one"] = bundle.entry(
        "levels/room-one.json",
        "level",
        b"updated room",
        &[],
        &["scout-atlas"],
    );
    bundle.write("manifest.json", &serde_json::to_vec(&current).unwrap());
    let assets = bundle
        .load()
        .unwrap()
        .with_replay_archive(Some(&archive))
        .unwrap();
    let route = |name| format!("{REPLAY_ROUTE}{digest}/{name}");
    assert_eq!(
        assets.archived_level(&route("manifest.json")),
        Some(previous)
    );
    let level = route("levels/room-one.json");
    assert_eq!(
        assets.archived_level(&level).as_deref(),
        Some(b"room one".as_slice())
    );
    assert!(assets
        .archived_level(&route("levels/../manifest.json"))
        .is_none());
    fs::write(old.join("levels/room-one.json"), b"corrupt").unwrap();
    assert!(assets.archived_level(&level).is_none());
    fs::write(old.join("manifest.json"), b"{}").unwrap();
    assert!(assets.archived_level(&route("manifest.json")).is_none());
}

#[cfg(feature = "playtest-mount")]
#[test]
fn invalid_optional_art_is_hidden_and_bad_manifests_omit_only_game_routes() {
    let bundle = Bundle::new();
    let mut manifest = bundle.populate();
    bundle.write("atlas/sheet.png", b"different bytes");
    let fallback = bundle.load().unwrap();
    assert!(fallback.get("/playtest/assets/manifest.json").is_some());
    assert!(fallback
        .get("/playtest/assets/levels/traversal-yard.json")
        .is_some());
    assert!(fallback
        .get("/playtest/assets/atlas/manifest.json")
        .is_none());
    assert!(fallback.get("/playtest/assets/atlas/sheet.png").is_none());

    manifest["entries"]["room-one"]["path"] = json!("../index.html");
    bundle.write("manifest.json", &serde_json::to_vec(&manifest).unwrap());
    let fallback = bundle.load().unwrap();
    assert!(fallback.get("/").is_some());
    assert!(fallback.get("/playtest/assets/manifest.json").is_none());
    assert!(fallback
        .get("/playtest/assets/levels/traversal-yard.json")
        .is_none());
}

#[cfg(feature = "playtest-mount")]
#[test]
fn alternate_cooked_assets_fill_only_verified_missing_files() {
    let primary = Bundle::new();
    let alternate = Bundle::new();
    let manifest = primary.populate();
    let alternate_root = alternate.0.join("game-assets");
    let load = || Assets::load(&primary.0, Some(&alternate_root)).unwrap();
    alternate.write("manifest.json", b"ignore the alternate manifest");
    alternate.write("levels/room-one.json", b"room one");
    alternate.write("levels/traversal-yard.json", b"different yard");
    alternate.write("atlas/sheet.png", b"image bytes");
    fs::remove_file(primary.0.join("game-assets/levels/room-one.json")).unwrap();
    fs::remove_file(primary.0.join("game-assets/atlas/sheet.png")).unwrap();

    let assets = load();
    assert_eq!(
        assets.get("/playtest/assets/manifest.json"),
        Some((JSON_MIME, serde_json::to_vec(&manifest).unwrap().as_slice()))
    );
    assert_eq!(
        assets.get("/playtest/assets/levels/room-one.json"),
        Some((JSON_MIME, b"room one".as_slice()))
    );
    assert_eq!(
        assets.get("/playtest/assets/levels/traversal-yard.json"),
        Some((JSON_MIME, b"yard".as_slice()))
    );
    assert_eq!(
        assets.get("/playtest/assets/atlas/sheet.png"),
        Some(("image/png", b"image bytes".as_slice()))
    );

    primary.write("levels/room-one.json", b"damaged primary");
    alternate.write("atlas/sheet.png", b"wrong alternate digest");
    let assets = load();
    assert!(assets
        .get("/playtest/assets/levels/room-one.json")
        .is_none());
    assert!(assets.get("/playtest/assets/atlas/manifest.json").is_none());
    assert!(assets.get("/playtest/assets/atlas/sheet.png").is_none());

    let alternate_manifest = alternate.populate();
    fs::remove_file(primary.0.join("game-assets/manifest.json")).unwrap();
    assert_eq!(alternate_manifest, manifest);
    let assets = load();
    assert!(assets.get("/").is_some());
    assert!(assets.get("/playtest/assets/manifest.json").is_none());
    assert!(assets
        .get("/playtest/assets/levels/room-one.json")
        .is_none());
}

#[cfg(feature = "playtest-mount")]
#[test]
fn unavailable_alternate_preserves_primary_routes() {
    let primary = Bundle::new();
    primary.populate();
    let alternate_root = primary.0.join("no-alternate");
    let assets = Assets::load(&primary.0, Some(&alternate_root)).unwrap();
    assert!(assets.get("/").is_some());
    assert!(assets
        .get("/playtest/assets/levels/room-one.json")
        .is_some());
}

#[cfg(feature = "playtest-mount")]
#[test]
fn scout_wasm_is_separately_verified_and_served_only_at_the_mount() {
    let bundle = Bundle::new();
    let file = bundle.0.join("scout-playtest.wasm");
    let digest = bundle.0.join("scout-playtest.wasm.sha256");
    let wasm = b"\0asm\x01\0\0\0";
    fs::write(&file, wasm).unwrap();
    assert!(bundle
        .load()
        .unwrap()
        .get(forge_playtest_web::WASM_ROUTE)
        .is_none());
    fs::write(&digest, format!("{:x}", Sha256::digest(wasm))).unwrap();
    let assets = bundle.load().unwrap();
    assert_eq!(
        assets.get(forge_playtest_web::WASM_ROUTE),
        Some(("application/wasm", wasm.as_slice()))
    );
    assert!(assets.get("/scout-playtest.wasm").is_none());
    fs::write(&file, b"modified").unwrap();
    let assets = bundle.load().unwrap();
    assert!(assets.get(forge_playtest_web::WASM_ROUTE).is_none());
    assert!(assets.get("/app.wasm").is_some());
}

#[cfg(not(feature = "playtest-mount"))]
#[test]
fn host_omits_playtest_routes_even_when_cooked_files_exist() {
    let bundle = Bundle::new();
    bundle.populate();
    let assets = bundle.load().unwrap();
    for path in [
        "/playtest",
        "/playtest/game.wasm",
        "/playtest/assets/manifest.json",
    ] {
        assert!(assets.get(path).is_none());
        let request = forge_web_host::http::Request {
            method: "GET".into(),
            path: path.into(),
            body: vec![],
            headers: std::collections::BTreeMap::from([(
                "accept".to_owned(),
                "text/html".to_owned(),
            )]),
        };
        assert_eq!(assets.serve_request(&request).status, 404);
    }
}

#[cfg(feature = "studio-mount")]
#[test]
fn studio_wasm_requires_a_matching_digest_and_nonempty_module_at_the_mounted_route() {
    let bundle = Bundle::new();
    let file = bundle.0.join("studio.wasm");
    let digest = bundle.0.join("studio.wasm.sha256");
    let route = "/studio/app.wasm";
    let header = b"\0asm\x01\0\0\0";
    fs::write(&file, header).unwrap();
    fs::write(&digest, format!("{:x}", Sha256::digest(header))).unwrap();
    assert!(bundle.load().unwrap().get(route).is_none());
    let module = b"\0asm\x01\0\0\0\0\x02\x01x";
    fs::write(&file, module).unwrap();
    assert!(bundle.load().unwrap().get(route).is_none());
    fs::write(&digest, format!("{:x}", Sha256::digest(module))).unwrap();
    let mounted = bundle.load().unwrap();
    assert_eq!(
        mounted.get(route),
        Some(("application/wasm", module.as_slice()))
    );
    assert!(mounted.get("/studio.wasm").is_none());
    assert_ne!(mounted.get("/app.wasm"), mounted.get(route));
}
