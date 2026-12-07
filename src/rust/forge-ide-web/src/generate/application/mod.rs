//! The IDE's authored UI: typed components, Portal routes, and a separate YAML theme.
//! No application HTML, CSS, JS, raw-code field or string template lives here.

mod cicd;
mod delivery;
mod document;
mod external_agents;
mod theme;
mod transport;

/// Same-origin Portal routes resolved by the Portal `component!` shim.
pub const PORTAL_ROUTE_HOME: &str = "/home";
pub const PORTAL_ROUTE_DESIGN: &str = "/design";
pub const PORTAL_ROUTE_AUTONOMOUS_AGENTS: &str = "/design/autonomous-agents";

pub use document::ide_document;
pub use theme::IDE_THEME;
pub use transport::ide_transport;
