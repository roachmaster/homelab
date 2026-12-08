//! Optional native asset generation. Applications author typed components and
//! YAML tokens; these audited reusable emitters own web-language syntax.

mod assets;
mod component;
mod css;
pub mod html;
mod javascript;
mod theme;
mod transport;

#[cfg(test)]
mod tests;

pub use assets::{
    register_assets, register_mounted_assets, render_mounted_shell, AssetBundle, AssetConfig,
    AssetError, AssetFactory, MountOptions,
};
pub use component::{
    ButtonEmphasis, Component, Document, ListDetailNavigation, PanePosition, SiteRoute, TextStyle,
};
pub use html::emit as emit_html;
pub use theme::Theme;
pub use transport::{
    HeaderBinding, RequestBinding, RequestPolicy, TimerBinding, Transport, WorkspaceCheckpoint,
};
