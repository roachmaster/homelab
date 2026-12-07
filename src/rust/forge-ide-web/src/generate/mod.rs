//! Optional native asset generation. Applications author typed components and
//! YAML tokens; these audited reusable emitters own web-language syntax.
pub mod application;
mod assets;
mod component;
mod css;
mod html;
mod javascript;
mod theme;
mod transport;

#[cfg(test)]
mod tests;

pub use assets::{register_assets, AssetBundle, AssetConfig, AssetError, AssetFactory};
pub use component::{
    ButtonEmphasis, Component, Document, ListDetailNavigation, PanePosition, PortalDocument,
    TextStyle,
};
pub use theme::Theme;
pub use transport::{HeaderBinding, RequestBinding, RequestPolicy, TimerBinding, Transport};
