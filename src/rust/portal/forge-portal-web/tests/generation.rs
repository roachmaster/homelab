#![cfg(feature = "build-assets")]
use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_portal_web::{
    component,
    generate::{
        application::{ide_document, ide_transport, IDE_THEME},
        register_assets, AssetBundle, AssetConfig, Document, HeaderBinding, RequestBinding,
        RequestPolicy, Theme, Transport,
    },
};
use sha2::{Digest, Sha256};
fn config() -> AssetConfig {
    AssetConfig {
        document: ide_document(),
        theme_yaml: IDE_THEME.into(),
        transport: ide_transport(),
        wasm: vec![0, 97, 115, 109, 1, 0, 0, 0],
    }
}
// Mutate the named token through YAML, not a stale copy of its current value.
fn theme_with(key: &str, value: &str) -> String {
    let mut theme: serde_yaml_ng::Value = serde_yaml_ng::from_str(IDE_THEME).unwrap();
    assert!(Theme::parse(IDE_THEME).is_ok());
    assert!(theme.get(key).is_some(), "missing fixture token {key}");
    let previous = theme[key].clone();
    theme[key] = serde_yaml_ng::from_str(value).unwrap();
    assert_ne!(theme[key], previous, "fixture must mutate token {key}");
    serde_yaml_ng::to_string(&theme).unwrap()
}
fn build(c: AssetConfig) -> AssetBundle {
    let group = register_assets("assets", c).unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factory) = frozen.into_factories();
    let provider = Singleton::new(factory.create().unwrap());
    provider.acquire().unwrap().clone()
}
include!("generation/asset_generation.rs");
include!("generation/presentation_and_validation.rs");
