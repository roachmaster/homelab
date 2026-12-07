//! Static UI, cooked game, replay-archive, and compile-time character assets.

mod bundle;
mod character;

#[cfg(test)]
mod tests;

pub(crate) use bundle::{AssetFactory, Assets};
