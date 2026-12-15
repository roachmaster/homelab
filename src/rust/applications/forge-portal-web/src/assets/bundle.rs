use super::native::NativeAssetReader;
#[cfg(feature = "playtest-mount")]
use super::scout_mount;
use crate::HostError;
use forge_core::provider::Factory;
use forge_web_host::{
    assets::Assets as CoreAssets,
    http::{Request, Response},
};
use std::path::{Path, PathBuf};

forge_macros::render_template!(
    "applications/forge-portal-web/resources/embedded_assets.yaml",
    "applications/forge-portal-web/templates/embedded_assets.tmpl",
    "applications/forge-portal-web/resources/embedded_assets.schema.yaml",
);

pub(crate) struct Assets {
    inner: CoreAssets,
    #[cfg(feature = "studio-mount")]
    studio_enabled: bool,
    #[cfg(feature = "playtest-mount")]
    replay_archive: Option<NativeAssetReader>,
}

#[cfg(any(feature = "studio-mount", feature = "playtest-mount"))]
pub(super) fn verified_wasm(
    reader: &impl forge_web_host::assets::AssetReader,
    filename: &str,
) -> Option<Vec<u8>> {
    let expected = reader.read_file(&format!("{filename}.sha256"), 64).ok()??;
    let digest = std::str::from_utf8(&expected).ok()?;
    let bytes = reader.read_file(filename, 8 * 1024 * 1024).ok()??;
    (bytes.starts_with(b"\0asm\x01\0\0\0")
        && forge_web_host::assets::matches_digest(&bytes, digest))
    .then_some(bytes)
}

#[derive(Clone)]
pub(crate) struct AssetFactory {
    #[cfg(feature = "studio-mount")]
    pub studio_enabled: bool,
    pub root: PathBuf,
    pub alternate_cooked: Option<PathBuf>,
    pub replay_archive: Option<PathBuf>,
}

impl Factory<Assets> for AssetFactory {
    type Error = HostError;

    fn create(&self) -> Result<Assets, HostError> {
        let assets = Assets::load(&self.root, self.alternate_cooked.as_deref())?;
        #[cfg(feature = "studio-mount")]
        let assets = Assets {
            studio_enabled: self.studio_enabled,
            ..assets
        };
        assets.with_replay_archive(self.replay_archive.as_deref())
    }
}

impl Assets {
    pub fn load(root: &Path, alternate_cooked: Option<&Path>) -> Result<Self, HostError> {
        let reader = NativeAssetReader::open(root, "asset root")?;
        let inner = CoreAssets::load(&reader)?;
        #[cfg(feature = "playtest-mount")]
        let inner = {
            let mut inner = inner;
            scout_mount::mount(&mut inner, &reader, alternate_cooked);
            inner
        };
        #[cfg(feature = "studio-mount")]
        let inner = {
            let mut inner = inner;
            if let Some(module) =
                verified_wasm(&reader, "studio.wasm").filter(|bytes| bytes.len() > 8)
            {
                inner.insert("studio/app.wasm", "application/wasm", module);
            }
            inner
        };
        #[cfg(not(feature = "playtest-mount"))]
        let _ = alternate_cooked;
        Ok(Self {
            inner,
            #[cfg(feature = "studio-mount")]
            studio_enabled: false,
            #[cfg(feature = "playtest-mount")]
            replay_archive: None,
        })
    }

    #[cfg(test)]
    pub fn get(&self, path: &str) -> Option<(&'static str, &[u8])> {
        self.inner.get(path).or_else(|| embedded_asset(path))
    }

    pub fn serve_request(&self, request: &Request) -> Response {
        let path = request.path.split('?').next().unwrap_or_default();
        let studio = path == "/studio" || path.starts_with("/studio/");
        #[cfg(feature = "studio-mount")]
        if studio && !self.studio_enabled {
            return Response::error(404, "not_found");
        }
        let response = self.inner.serve_request_with(request, |path| {
            let embedded = embedded_asset(path).map(|(mime, body)| (mime, body.to_vec()));
            #[cfg(feature = "playtest-mount")]
            let embedded = embedded.or_else(|| {
                self.archived_level(path)
                    .map(|data| (scout_mount::JSON_MIME, data))
            });
            embedded
        });
        // A missing optional mount is an unavailable resource, including for
        // browser navigations which normally redirect unknown paths to '/'.
        if response.location.is_some()
            && (path == "/playtest" || path.starts_with("/playtest/") || studio)
        {
            return Response::error(404, "not_found");
        }
        response
    }

    pub fn with_replay_archive(self, root: Option<&Path>) -> Result<Self, HostError> {
        #[cfg(feature = "playtest-mount")]
        {
            let replay_archive = root
                .map(|path| NativeAssetReader::open(path, "cooked replay archive root"))
                .transpose()?;
            Ok(Self {
                replay_archive,
                ..self
            })
        }
        #[cfg(not(feature = "playtest-mount"))]
        {
            let _ = root;
            Ok(self)
        }
    }

    #[cfg(feature = "playtest-mount")]
    pub fn archived_level(&self, path: &str) -> Option<Vec<u8>> {
        scout_mount::archived_level(&self.inner, self.replay_archive.as_ref(), path)
    }
}
