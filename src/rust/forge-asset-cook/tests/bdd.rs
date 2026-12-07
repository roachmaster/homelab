//! `forge-scene` BDD bindings for `forge-asset-cook`.

use forge_asset_cook::{
    export_sprites, parse_level_json, parse_png_dimensions, parse_recipe_json,
    register_asset_cook_with, AssetCookConfig, AssetFsRequest, AssetFsResponse, CookError,
    CookOptions, CookReport, RasterProcRequest, RasterProcResponse, SpriteExport,
};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    dirs: Arc<Mutex<BTreeSet<PathBuf>>>,
    symlinks: Arc<Mutex<BTreeMap<PathBuf, PathBuf>>>,
    exes: Arc<Mutex<BTreeMap<String, PathBuf>>>,
    temp_seq: Arc<AtomicUsize>,
    calls: Arc<AtomicUsize>,
}

impl MemFs {
    fn put(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
        let p = path.into();
        let mut cur = p.parent();
        let mut dirs = self.dirs.lock().unwrap();
        while let Some(d) = cur {
            if d.as_os_str().is_empty() {
                break;
            }
            dirs.insert(d.to_path_buf());
            cur = d.parent();
        }
        self.files.lock().unwrap().insert(p, bytes.into());
    }
    fn put_exe(&self, name: &str, path: &str) {
        self.put(path, format!("bin-{name}").into_bytes());
        self.exes
            .lock()
            .unwrap()
            .insert(name.into(), PathBuf::from(path));
    }
    fn get(&self, p: &Path) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(p).cloned()
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
    fn resolve(&self, path: &Path) -> PathBuf {
        let symlinks = self.symlinks.lock().unwrap();
        for (link, target) in symlinks.iter() {
            if let Ok(rest) = path.strip_prefix(link) {
                let base = link.parent().unwrap_or_else(|| Path::new("/")).join(target);
                return if rest.as_os_str().is_empty() {
                    base
                } else {
                    base.join(rest)
                };
            }
        }
        path.to_path_buf()
    }
}

impl IoClient for MemFs {
    type Request = AssetFsRequest;
    type Response = AssetFsResponse;
    type Error = CookError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        match request {
            AssetFsRequest::ReadBytes(p) => {
                let r = self.resolve(&p);
                self.files
                    .lock()
                    .unwrap()
                    .get(&r)
                    .cloned()
                    .map(AssetFsResponse::Bytes)
                    .ok_or_else(|| CookError::Io(format!("missing {}", p.display())))
            }
            AssetFsRequest::WriteBytes { path, bytes } => {
                self.put(path, bytes);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CopyFile { from, to } => {
                let r = self.resolve(&from);
                let data = self
                    .files
                    .lock()
                    .unwrap()
                    .get(&r)
                    .cloned()
                    .ok_or_else(|| CookError::Io("missing".into()))?;
                self.put(to, data);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CreateDirAll(p) => {
                let mut cur = Some(p.as_path());
                let mut dirs = self.dirs.lock().unwrap();
                while let Some(d) = cur {
                    if d.as_os_str().is_empty() {
                        break;
                    }
                    dirs.insert(d.to_path_buf());
                    cur = d.parent();
                }
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::ListDir(p) => {
                let r = self.resolve(&p);
                let mut out = BTreeSet::new();
                for k in self.files.lock().unwrap().keys() {
                    if k.parent() == Some(r.as_path()) {
                        if let Some(n) = k.file_name().and_then(|s| s.to_str()) {
                            out.insert(n.to_string());
                        }
                    }
                }
                Ok(AssetFsResponse::Entries(out.into_iter().collect()))
            }
            AssetFsRequest::IsDir(p) => {
                let r = self.resolve(&p);
                Ok(AssetFsResponse::Bool(
                    self.dirs.lock().unwrap().contains(&r),
                ))
            }
            AssetFsRequest::IsSymlink(p) => Ok(AssetFsResponse::Bool(
                self.symlinks.lock().unwrap().contains_key(&p),
            )),
            AssetFsRequest::Exists(p) => Ok(AssetFsResponse::Bool(
                self.symlinks.lock().unwrap().contains_key(&p)
                    || self.files.lock().unwrap().contains_key(&p)
                    || self.dirs.lock().unwrap().contains(&p),
            )),
            AssetFsRequest::ReadLink(p) => self
                .symlinks
                .lock()
                .unwrap()
                .get(&p)
                .cloned()
                .map(AssetFsResponse::Path)
                .ok_or_else(|| CookError::Io("not symlink".into())),
            AssetFsRequest::SymlinkDir { target, link } => {
                self.symlinks.lock().unwrap().insert(link, target);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::Rename { from, to } => {
                let sym = self.symlinks.lock().unwrap().remove(&from);
                if let Some(target) = sym {
                    self.symlinks.lock().unwrap().insert(to, target);
                    return Ok(AssetFsResponse::Unit);
                }
                let file_bytes = self.files.lock().unwrap().remove(&from);
                if let Some(b) = file_bytes {
                    self.put(to, b);
                    return Ok(AssetFsResponse::Unit);
                }
                let is_src_dir = self.dirs.lock().unwrap().contains(&from);
                if is_src_dir {
                    let mut files = self.files.lock().unwrap();
                    let moving: Vec<(PathBuf, Vec<u8>)> = files
                        .iter()
                        .filter(|(k, _)| k.starts_with(&from))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    for (k, _) in &moving {
                        files.remove(k);
                    }
                    for (k, v) in moving {
                        files.insert(to.join(k.strip_prefix(&from).unwrap()), v);
                    }
                    let mut dirs = self.dirs.lock().unwrap();
                    let md: Vec<PathBuf> = dirs
                        .iter()
                        .filter(|d| d.starts_with(&from))
                        .cloned()
                        .collect();
                    for d in &md {
                        dirs.remove(d);
                    }
                    for d in md {
                        let rel = d.strip_prefix(&from).unwrap();
                        dirs.insert(if rel.as_os_str().is_empty() {
                            to.clone()
                        } else {
                            to.join(rel)
                        });
                    }
                    return Ok(AssetFsResponse::Unit);
                }
                Err(CookError::Io("missing rename source".into()))
            }
            AssetFsRequest::RemoveDir(p) => {
                self.dirs.lock().unwrap().remove(&p);
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::RemoveDirAll(p) => {
                self.files.lock().unwrap().retain(|k, _| !k.starts_with(&p));
                self.dirs.lock().unwrap().retain(|d| !d.starts_with(&p));
                Ok(AssetFsResponse::Unit)
            }
            AssetFsRequest::CreateTempDir { parent, prefix } => {
                let n = self.temp_seq.fetch_add(1, Ordering::Relaxed);
                let dir = parent.join(format!("{prefix}{n}"));
                self.dirs.lock().unwrap().insert(dir.clone());
                Ok(AssetFsResponse::Path(dir))
            }
            AssetFsRequest::ResolveExecutable(name) => Ok(AssetFsResponse::OptionalPath(
                self.exes.lock().unwrap().get(&name).cloned(),
            )),
        }
    }
}

#[derive(Clone, Default)]
struct FakeProc {
    fs: MemFs,
    calls: Arc<AtomicUsize>,
}

impl FakeProc {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

fn fake_png_dims(w: u32, h: u32) -> Vec<u8> {
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = Vec::with_capacity(12 + data.len());
        c.extend_from_slice(&(data.len() as u32).to_be_bytes());
        c.extend_from_slice(kind);
        c.extend_from_slice(data);
        let crc = forge_asset_cook::png::crc32(&c[4..]);
        c.extend_from_slice(&crc.to_be_bytes());
        c
    }
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&h.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend_from_slice(&chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&chunk(
        b"IDAT",
        &[
            0x78, 0x01, 0x01, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01,
        ],
    ));
    out.extend_from_slice(&chunk(b"IEND", &[]));
    out
}

impl IoClient for FakeProc {
    type Request = RasterProcRequest;
    type Response = RasterProcResponse;
    type Error = CookError;

    fn execute(&self, req: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if req.program.contains("gdk-pixbuf-thumbnailer") {
            let svg = String::from_utf8(self.fs.get(Path::new(&req.args[2])).unwrap()).unwrap();
            let w = attr(&svg, "width").unwrap().parse::<u32>().unwrap();
            let h = attr(&svg, "height").unwrap().parse::<u32>().unwrap();
            self.fs.put(&req.args[3], fake_png_dims(w, h));
        } else {
            let idx = req.args.iter().position(|a| a == "-resize").unwrap();
            let (ws, hs) = req.args[idx + 1]
                .trim_end_matches('!')
                .split_once('x')
                .unwrap();
            let w = ws.parse::<u32>().unwrap();
            let h = hs.parse::<u32>().unwrap();
            let out = req.args.last().unwrap();
            let p = out.strip_prefix("PNG32:").unwrap_or(out);
            self.fs.put(p, fake_png_dims(w, h));
        }
        Ok(RasterProcResponse {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    }
}

fn attr<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let k = format!("{key}=\"");
    let st = s.find(&k)? + k.len();
    let en = s[st..].find('"')?;
    Some(&s[st..st + en])
}

#[derive(Default)]
struct World {
    fs: MemFs,
    proc: FakeProc,
    last_err: Option<CookError>,
    sprite_out: Option<SpriteExport>,
    cook_second: Option<CookReport>,
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given("the asset cook registrar can validate startup settings", |w, _| {
            w.proc = FakeProc {
                fs: w.fs.clone(),
                calls: Arc::new(AtomicUsize::new(0)),
            };
            Ok(())
        })
        .when("a scale of 9 is staged for registration", |w, _| {
            w.last_err = register_asset_cook_with(
                AssetCookConfig {
                    repo_root: PathBuf::from("/repo"),
                    default_scale: 9,
                },
                w.fs.clone(),
                w.proc.clone(),
            )
            .err();
            Ok(())
        })
        .then("registration fails and zero ports are called", |w, _| {
            ensure(w.last_err.is_some(), "expected config error")?;
            ensure(w.fs.calls() == 0, "expected 0 fs calls")?;
            ensure(w.proc.calls() == 0, "expected 0 proc calls")
        })
        .given("the asset cook engine can validate authored sprite recipes", |_, _| Ok(()))
        .when("a recipe containing a part parent cycle is parsed", |w, _| {
            let cyclic = r##"{
              "version": 1,
              "canvas": {"width": 16, "height": 16, "pivot": [8, 15]},
              "palette": {"ink": "#112233"},
              "parts": {
                "a": {"offset": [0, 0], "parent": "b"},
                "b": {"offset": [0, 0], "parent": "a"}
              },
              "layers": [{"name": "body", "stage": "greybox", "part": "a", "draw": [{"op": "pixel", "color": "ink", "at": [0, 0]}]}],
              "clips": {"idle": [{"duration_ms": 100}]}
            }"##;
            w.last_err = parse_recipe_json(cyclic).err();
            Ok(())
        })
        .then("recipe validation fails with a cycle diagnostic", |w, _| {
            let msg = w.last_err.as_ref().map(|e| e.to_string()).unwrap_or_default();
            ensure(msg.contains("cycle"), "expected cycle diagnostic")
        })
        .given("the asset cook engine can rasterize pixel recipes in memory", |_, _| Ok(()))
        .when("a sprite sheet is exported for the final stage", |w, _| {
            let raw = r##"{
              "version": 1,
              "canvas": {"width": 16, "height": 16, "pivot": [8, 15]},
              "palette": {"ink": "#112233", "hl": "#ddeeff"},
              "parts": {"root": {"offset": [8, 8]}, "arm": {"offset": [2, 0], "parent": "root"}},
              "layers": [
                {"name": "base", "stage": "flat", "part": "root", "draw": [{"op": "rect", "color": "ink", "at": [-2, -2], "size": [4, 4]}]},
                {"name": "arm_hi", "stage": "finish", "part": "arm", "draw": [{"op": "line", "color": "hl", "from": [0, 0], "to": [3, 0]}]}
              ],
              "clips": {"idle": [
                {"duration_ms": 120, "rotations": {"arm": 30}},
                {"duration_ms": 120, "flip_x": true, "rotations": {"arm": -30}}
              ]}
            }"##;
            let recipe = parse_recipe_json(raw).unwrap();
            w.sprite_out = Some(export_sprites(&recipe, "final", None).unwrap());
            Ok(())
        })
        .then("a valid RGBA PNG sheet and version-1 manifest are produced", |w, _| {
            let out = w.sprite_out.as_ref().unwrap();
            let dims = parse_png_dimensions(&out.png).unwrap();
            ensure(dims == (32, 16), "expected 2x1 16x16 atlas")?;
            ensure(out.manifest["version"] == 1, "expected version 1")
        })
        .given("the asset cook engine can validate authored v1 levels", |_, _| Ok(()))
        .when("a level places a wall inside a guard patrol range", |w, _| {
            let bad = r######"{
              "version": 1, "id": "room-one", "mode": "tile", "width": 5, "height": 3,
              "tiles": ["#####", "#.#.#", "#####"],
              "atlas": "scout-atlas", "surface": "stone",
              "surfaces": [{"id": "stone", "friction_q16": 65536, "restitution_q16": 0}],
              "spawns": [
                {"id": 1, "kind": "player", "x": 1, "y": 1},
                {"id": 2, "kind": "key", "x": 3, "y": 1},
                {"id": 3, "kind": "exit", "x": 1, "y": 1},
                {"id": 4, "kind": "guard", "x": 1, "y": 1, "patrol": {"first_x": 1, "last_x": 3, "period_ticks": 10}}
              ]
            }"######;
            w.last_err = parse_level_json(bad, "room-one.json", "room-one").err();
            Ok(())
        })
        .then("level validation rejects the blocked patrol segment", |w, _| {
            ensure(w.last_err.is_some(), "expected level rejection")
        })
        .given(
            "the asset cook service can cook levels and illustrated atlases over memory doubles",
            |w, _| {
                w.proc = FakeProc {
                    fs: w.fs.clone(),
                    calls: Arc::new(AtomicUsize::new(0)),
                };
                w.fs.put_exe("gdk-pixbuf-thumbnailer", "/usr/bin/gdk-pixbuf-thumbnailer");
                w.fs.put_exe("convert", "/usr/bin/convert");
                let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap();
                let ex = root.join("src/python/pixel-art/examples");
                for f in [
                    "room-one-scout.json",
                    "room-one-scout-illustrated.json",
                    "room-one-scout-illustrated-idle.svg",
                    "room-one-scout-illustrated-front.svg",
                    "room-one-scout-illustrated-back.svg",
                    "room-one-scout-illustrated-ladder.svg",
                ] {
                    w.fs.put(format!("/src/{f}"), std::fs::read(ex.join(f)).unwrap());
                }
                let lv = root.join("src/python/game-assets/examples/levels/room-one.json");
                w.fs.put("/levels/room-one.json", std::fs::read(lv).unwrap());
                Ok(())
            },
        )
        .when("cooking runs twice without clean on unchanged sources", |w, _| {
            let frozen = Registry::new()
                .register(
                    register_asset_cook_with(
                        AssetCookConfig::default(),
                        w.fs.clone(),
                        w.proc.clone(),
                    )
                    .unwrap(),
                )
                .unwrap()
                .freeze()
                .unwrap();
            let ((), f) = frozen.into_factories();
            let svc = f.service.create().unwrap();
            let opts = CookOptions {
                out_dir: PathBuf::from("/out/cooked"),
                levels_dir: PathBuf::from("/levels"),
                recipe_path: PathBuf::from("/src/room-one-scout.json"),
                skin_path: PathBuf::from("/src/room-one-scout-illustrated.json"),
                archive_dir: None,
                clean: false,
            };
            let _ = svc.cook(&opts).unwrap();
            w.cook_second = Some(svc.cook(&opts).unwrap());
            Ok(())
        })
        .then(
            "the second cook reuses the cached atlas and publishes a valid manifest",
            |w, _| {
                let r = w.cook_second.as_ref().unwrap();
                ensure(r.reused_atlas, "expected atlas reuse on second cook")?;
                ensure(
                    w.fs.symlinks.lock().unwrap().contains_key(Path::new("/out/cooked")),
                    "expected output symlink",
                )
            },
        )
}

#[test]
fn bdd_forge_asset_cook() {
    let report = verify(
        include_str!("../../authoring/forge-scene/features/forge_asset_cook.feature"),
        &steps(),
    )
    .expect("forge_asset_cook.feature must pass");
    assert_eq!(report.scenarios, 5);
}
