//! Backwards-compatible re-export shim for Portal asset generation.
//!
//! Portal-specific declarations (`application`, `PortalDocument`, Portal routes,
//! editor/leave-dialog hooks, and workspace checkpoint transport) live in
//! `forge_portal_web::generate`.

pub use forge_portal_web::generate::{
    application, emit_html, html, register_assets, AssetBundle, AssetConfig, AssetError,
    AssetFactory, ButtonEmphasis, Component, Document, HeaderBinding, ListDetailNavigation,
    PanePosition, PortalDocument, RequestBinding, RequestPolicy, SiteRoute, TextStyle, Theme,
    TimerBinding, Transport, WorkspaceCheckpoint,
};
