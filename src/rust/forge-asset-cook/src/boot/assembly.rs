//! Effect-free S2 bootstrap registrar and typed factories for `forge-asset-cook`.

use crate::cook::{
    build_character_showcase, cook_assets, CharacterShowcaseOptions, CharacterShowcaseReport,
    CookOptions, CookReport,
};
use crate::error::CookError;
use crate::illustrated::{export_illustrated, IllustratedManifest};
use crate::ports::{
    AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse, SystemAssetFs,
};
use crate::process::SystemRasterProcess;
use crate::raster::{export_sprites, export_steps, SpriteExport, StepsExport};
use crate::recipe::{parse_recipe_json, Recipe};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, Singleton, Transient};
use std::path::{Path, PathBuf};

pub const ASSET_COOK_GROUP: &str = "forge.asset_cook.runtime";
pub const ASSET_COOK_BINDING: &str = "forge.asset_cook.runtime.factory";

/// Validated startup configuration for `forge-asset-cook`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetCookConfig {
    pub repo_root: PathBuf,
    pub default_scale: u32,
}

impl Default for AssetCookConfig {
    fn default() -> Self {
        Self {
            repo_root: PathBuf::from("."),
            default_scale: 4,
        }
    }
}

impl AssetCookConfig {
    pub fn validate(&self) -> Result<(), CookError> {
        if self.repo_root.as_os_str().is_empty() {
            return Err(CookError::Config("repo_root must not be empty".into()));
        }
        if !(1..=8).contains(&self.default_scale) {
            return Err(CookError::Config(
                "default_scale must be between 1 and 8".into(),
            ));
        }
        Ok(())
    }
}

/// Asset cooking and sprite export service wired over `IoClient` ports.
#[derive(Clone, Debug)]
pub struct AssetCookService<F, P> {
    config: AssetCookConfig,
    fs: F,
    process: P,
}

impl<F, P> AssetCookService<F, P>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    pub fn new(config: AssetCookConfig, fs: F, process: P) -> Self {
        Self {
            config,
            fs,
            process,
        }
    }

    pub fn config(&self) -> &AssetCookConfig {
        &self.config
    }

    pub fn read_recipe(&self, path: &Path) -> Result<Recipe, CookError> {
        let bytes = match self
            .fs
            .execute(AssetFsRequest::ReadBytes(path.to_path_buf()))?
        {
            AssetFsResponse::Bytes(b) => b,
            _ => return Err(CookError::Io("unexpected ReadBytes response".into())),
        };
        let raw = std::str::from_utf8(&bytes)
            .map_err(|_| CookError::Recipe("recipe must be valid UTF-8".into()))?;
        parse_recipe_json(raw)
    }

    pub fn export_sprites_to_dir(
        &self,
        recipe: &Recipe,
        stage: &str,
        skin: Option<&str>,
        out_dir: &Path,
    ) -> Result<SpriteExport, CookError> {
        let exported = export_sprites(recipe, stage, skin)?;
        self.write_atlas_outputs(
            out_dir,
            "sheet.png",
            "manifest.json",
            &exported.png,
            &exported.manifest,
        )?;
        Ok(exported)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn export_steps_to_dir(
        &self,
        recipe: &Recipe,
        stage: &str,
        skin: Option<&str>,
        clip: &str,
        frame: usize,
        layer: Option<&str>,
        out_dir: &Path,
    ) -> Result<StepsExport, CookError> {
        let exported = export_steps(recipe, stage, skin, clip, frame, layer)?;
        self.write_atlas_outputs(
            out_dir,
            "steps.png",
            "steps.json",
            &exported.png,
            &exported.manifest,
        )?;
        Ok(exported)
    }

    pub fn export_illustrated_to_dir(
        &self,
        recipe: &Recipe,
        skin_path: &Path,
        scale: Option<u32>,
        out_dir: &Path,
    ) -> Result<IllustratedManifest, CookError> {
        export_illustrated(
            &self.fs,
            &self.process,
            recipe,
            skin_path,
            scale.unwrap_or(self.config.default_scale),
            out_dir,
        )
    }

    pub fn cook(&self, opts: &CookOptions) -> Result<CookReport, CookError> {
        cook_assets(&self.fs, &self.process, opts)
    }

    pub fn build_character_showcase(
        &self,
        opts: &CharacterShowcaseOptions,
    ) -> Result<CharacterShowcaseReport, CookError> {
        build_character_showcase(&self.fs, &self.process, opts)
    }

    fn write_atlas_outputs(
        &self,
        out_dir: &Path,
        image_file: &str,
        index_file: &str,
        png_bytes: &[u8],
        metadata: &serde_json::Value,
    ) -> Result<(), CookError> {
        self.fs
            .execute(AssetFsRequest::CreateDirAll(out_dir.to_path_buf()))?;
        for name in [image_file, index_file] {
            let p = out_dir.join(name);
            if matches!(
                self.fs.execute(AssetFsRequest::IsDir(p.clone()))?,
                AssetFsResponse::Bool(true)
            ) {
                return Err(CookError::Recipe(format!(
                    "output path is a directory: {}",
                    p.display()
                )));
            }
        }
        let temp = match self.fs.execute(AssetFsRequest::CreateTempDir {
            parent: out_dir.to_path_buf(),
            prefix: ".export-".into(),
        })? {
            AssetFsResponse::Path(p) => p,
            _ => return Err(CookError::Io("unexpected CreateTempDir response".into())),
        };
        let res = (|| -> Result<(), CookError> {
            let mut json_str = serde_json::to_string_pretty(metadata)
                .map_err(|e| CookError::Recipe(e.to_string()))?;
            json_str.push('\n');
            self.fs.execute(AssetFsRequest::WriteBytes {
                path: temp.join(image_file),
                bytes: png_bytes.to_vec(),
            })?;
            self.fs.execute(AssetFsRequest::WriteBytes {
                path: temp.join(index_file),
                bytes: json_str.into_bytes(),
            })?;
            self.fs.execute(AssetFsRequest::Rename {
                from: temp.join(image_file),
                to: out_dir.join(image_file),
            })?;
            self.fs.execute(AssetFsRequest::Rename {
                from: temp.join(index_file),
                to: out_dir.join(index_file),
            })?;
            Ok(())
        })();
        let _ = self.fs.execute(AssetFsRequest::RemoveDirAll(temp));
        res
    }
}

/// Factory building `AssetCookService<F, P>` after registry freeze.
#[derive(Clone, Debug)]
pub struct AssetCookFactory<F, P> {
    config: AssetCookConfig,
    fs: F,
    process: P,
}

impl<F, P> AssetCookFactory<F, P>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError> + Clone,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>
        + Clone,
{
    pub fn new(config: AssetCookConfig, fs: F, process: P) -> Self {
        Self {
            config,
            fs,
            process,
        }
    }

    pub fn into_singleton(self) -> Result<Singleton<AssetCookService<F, P>>, CookError> {
        Ok(Singleton::new(self.create()?))
    }

    pub fn into_transient(self) -> Transient<Self> {
        Transient::new(self)
    }
}

impl<F, P> Factory<AssetCookService<F, P>> for AssetCookFactory<F, P>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError> + Clone,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>
        + Clone,
{
    type Error = CookError;

    fn create(&self) -> Result<AssetCookService<F, P>, Self::Error> {
        Ok(AssetCookService::new(
            self.config.clone(),
            self.fs.clone(),
            self.process.clone(),
        ))
    }
}

/// Generic factory group returned from `Frozen::into_factories()`.
#[derive(Clone, Debug)]
pub struct GenericAssetCookFactories<F, P> {
    pub service: AssetCookFactory<F, P>,
}

/// Production factory group backed by `SystemAssetFs` and `SystemRasterProcess`.
pub type AssetCookFactories = GenericAssetCookFactories<SystemAssetFs, SystemRasterProcess>;

/// Stage custom `IoClient`-backed `forge-asset-cook` factories (effect-free).
pub fn register_asset_cook_with<F, P>(
    config: AssetCookConfig,
    fs: F,
    process: P,
) -> Result<PreparedGroup<GenericAssetCookFactories<F, P>>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError> + Clone,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        ASSET_COOK_GROUP,
        &[ASSET_COOK_BINDING],
        &[],
        GenericAssetCookFactories {
            service: AssetCookFactory::new(config, fs, process),
        },
    )
    .map_err(|e: RegistrationError| CookError::Config(e.to_string()))
}

/// Stage the production `forge-asset-cook` group (effect-free).
pub fn register_asset_cook(
    config: AssetCookConfig,
) -> Result<PreparedGroup<AssetCookFactories>, CookError> {
    register_asset_cook_with(config, SystemAssetFs, SystemRasterProcess)
}
