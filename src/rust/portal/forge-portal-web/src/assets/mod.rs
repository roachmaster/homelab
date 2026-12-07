//! Static UI (backed by `forge-web-host::assets` via `NativeFiles`), cooked game,
//! replay-archive, and compile-time character assets.

mod bundle;
mod character;
mod native;
#[cfg(feature = "playtest-mount")]
mod scout_mount;

#[cfg(test)]
mod tests;

pub(crate) use bundle::{AssetFactory, Assets};
