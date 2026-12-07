//! The IDE's authored UI: typed components plus a separate YAML theme.
//! No application HTML, CSS, JS, raw-code field or string template lives here.

mod cicd;
mod delivery;
mod document;
mod external_agents;
mod theme;
mod transport;

pub use document::ide_document;
pub use theme::IDE_THEME;
pub use transport::ide_transport;
