//! Optional native asset generation for the Portal IDE.
//!
//! Reusable declarative emitters, theme tokens, transport declarations, and
//! asset assembly live in `forge_ui_web::generate` and are re-exported here so
//! existing Portal paths remain unchanged. Portal-specific routes, hooks, and
//! document/transport declarations live in [`application`].

pub mod application;

#[cfg(test)]
mod tests;

pub use forge_ui_web::generate::{
    emit_html, html, register_assets, AssetBundle, AssetConfig, AssetError, AssetFactory,
    ButtonEmphasis, Component, Document, HeaderBinding, ListDetailNavigation, PanePosition,
    RequestBinding, RequestPolicy, SiteRoute, TextStyle, Theme, TimerBinding, Transport,
    WorkspaceCheckpoint,
};

/// Backwards-compatible alias for [`SiteRoute`]. Portal-specific route paths
/// (`PORTAL_ROUTE_HOME`, `PORTAL_ROUTE_DESIGN`, `PORTAL_ROUTE_AUTONOMOUS_AGENTS`)
/// live in [`application`].
pub type PortalDocument = SiteRoute;

/// Portal component macro shim: maps Portal route names (`Home`, `Design`,
/// `AutonomousAgents`) onto [`SiteRoute`] values and delegates all generic
/// component declarations to [`forge_ui_web::component!`].
#[macro_export]
macro_rules! component {
    (brand_link $id:expr, $label:expr, Home) => {
        $crate::__forge_ui_web::component!(
            brand_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_HOME
        )
    };
    (brand_link $id:expr, $label:expr, Design) => {
        $crate::__forge_ui_web::component!(
            brand_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_DESIGN
        )
    };
    (brand_link $id:expr, $label:expr, AutonomousAgents) => {
        $crate::__forge_ui_web::component!(
            brand_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_AUTONOMOUS_AGENTS
        )
    };
    (document_link $id:expr, $label:expr, Home) => {
        $crate::__forge_ui_web::component!(
            document_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_HOME
        )
    };
    (document_link $id:expr, $label:expr, Design) => {
        $crate::__forge_ui_web::component!(
            document_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_DESIGN
        )
    };
    (document_link $id:expr, $label:expr, AutonomousAgents) => {
        $crate::__forge_ui_web::component!(
            document_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_AUTONOMOUS_AGENTS
        )
    };
    (navigation_link $id:expr, $label:expr, Home) => {
        $crate::__forge_ui_web::component!(
            navigation_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_HOME
        )
    };
    (navigation_link $id:expr, $label:expr, Design) => {
        $crate::__forge_ui_web::component!(
            navigation_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_DESIGN
        )
    };
    (navigation_link $id:expr, $label:expr, AutonomousAgents) => {
        $crate::__forge_ui_web::component!(
            navigation_link $id,
            $label,
            $crate::generate::application::PORTAL_ROUTE_AUTONOMOUS_AGENTS
        )
    };
    ($($tt:tt)*) => {
        $crate::__forge_ui_web::component!($($tt)*)
    };
}
