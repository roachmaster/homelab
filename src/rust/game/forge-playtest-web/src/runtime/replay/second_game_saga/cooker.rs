//! The real asset cooker publishes a title-specific generation over memory ports.
use super::super::super::PlaytestGame;
use super::cook_memory::{FakeRasterProc, MemAssetFs};
use super::title::{Game, CLIP, LEVEL, TITLE};
use forge_asset_pipeline::{
    register_asset_cook_with, AssetCookConfig, AssetFsRequest, AssetFsResponse, AtlasSpec,
    CookError, CookOptions, CookPlan, CookProfile,
};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

struct Meadow;
impl CookProfile for Meadow {
    fn read_level(&self, raw: &str, _: &str, _: &str) -> Result<Map<String, Value>, CookError> {
        serde_json::from_str(raw).map_err(|e| CookError::Level(e.to_string()))
    }
    fn atlas_fields(&self, atlas: &Value) -> Result<Map<String, Value>, CookError> {
        let durations: Vec<_> = atlas["clips"][CLIP]
            .as_array()
            .ok_or_else(|| CookError::Recipe("missing pulse clip".into()))?
            .iter()
            .map(|frame| frame["duration_ms"].clone())
            .collect();
        Ok(Map::from_iter([(
            "durations".into(),
            Value::Array(durations),
        )]))
    }
}

pub struct Cooked {
    pub files: BTreeMap<String, Vec<u8>>,
    pub manifest: Value,
    pub raster: FakeRasterProc,
}

impl Cooked {
    pub fn cook() -> Self {
        let fs = MemAssetFs::default();
        fs.insert_exe(
            "gdk-pixbuf-thumbnailer",
            "/tools/thumbnailer/gdk-pixbuf-thumbnailer",
        );
        fs.insert_exe("magick", "/tools/magick");
        let raster = FakeRasterProc::new(fs.clone());
        fs.insert_file("/art/levels/meadow.json",json!({"id":LEVEL,"atlas":"lumen-atlas","entity":TITLE,"clip":CLIP,"start":7,"movement":3,"goal":350}).to_string());
        fs.insert_file("/art/moth.json", json!({
            "version":1,"canvas":{"width":8,"height":8,"pivot":[1,1]},"palette":{"gold":"#FFE090"},
            "parts":{"wing":{"offset":[0,0]}},"layers":[{"name":"wing","part":"wing","stage":"flat","draw":[{"op":"pixel","at":[0,0],"color":"gold"}]}],
            "clips":{(CLIP):[{"duration_ms":30},{"duration_ms":60},{"duration_ms":70}]}
        }).to_string());
        fs.insert_file(
            "/art/skin.json",
            br#"{"version":1,"views":{"side":"wing.svg"}}"#.to_vec(),
        );
        fs.insert_file(
            "/art/wing.svg",
            br#"<svg viewBox="0 0 8 8"><g><g id="wing"><rect width="4" height="3"/></g></g></svg>"#
                .to_vec(),
        );
        let frozen = Registry::new()
            .register(
                register_asset_cook_with(AssetCookConfig::default(), fs.clone(), raster.clone())
                    .unwrap(),
            )
            .unwrap()
            .freeze()
            .unwrap();
        let ((), factories) = frozen.into_factories();
        let service = factories.service.create().unwrap();
        let plan = CookPlan {
            atlas: AtlasSpec {
                id: "lumen-atlas",
                image_id: "lumen-image",
                scale: 1,
            },
            format_version: "lumen-v1",
            profile: &Meadow,
        };
        let options = CookOptions {
            out_dir: "/published".into(),
            levels_dir: "/art/levels".into(),
            recipe_path: "/art/moth.json".into(),
            skin_path: "/art/skin.json".into(),
            clean: false,
            archive_dir: None,
        };
        let first = service.cook(&plan, &options).unwrap();
        assert!(!first.reused_atlas);
        let second = service.cook(&plan, &options).unwrap();
        assert!(second.reused_atlas);
        assert_eq!(first.generation_id, second.generation_id);
        let files: BTreeMap<_, _> = Game::ASSETS
            .iter()
            .map(|entry| {
                let file = PathBuf::from("/published").join(entry.path);
                let AssetFsResponse::Bytes(bytes) =
                    fs.execute(AssetFsRequest::ReadBytes(file)).unwrap()
                else {
                    panic!("expected cooked bytes")
                };
                (entry.name.to_owned(), bytes)
            })
            .collect();
        Self {
            manifest: serde_json::from_slice(&files["manifest"]).unwrap(),
            files,
            raster,
        }
    }
}
