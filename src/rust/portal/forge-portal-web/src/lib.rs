//! Portal IDE web application crate: `/app.wasm` worker entrypoint plus an
//! opt-in native asset generator built on top of `forge-ui-web`.
//!
//! Reusable declarative UI emitters and worker ABI export plumbing live in
//! `forge-ui-web`; this crate owns Portal routes, `PortalDocument`, Portal
//! editor and leave-confirmation hooks, workspace checkpoint bindings, and the
//! Portal `UiModel` WASM worker entry.

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(feature = "build-assets")]
#[doc(hidden)]
pub use forge_ui_web as __forge_ui_web;

pub use forge_ui_web::{export_wasm_worker, WasmWorkerCell};

#[cfg(feature = "build-assets")]
pub mod generate;

mod error;
pub mod model;
pub mod protocol;
pub mod shape;
mod validate;
pub use error::UiError;
pub use forge_ui::{
    markdown, render_markdown, render_markdown_file, BoundedFrameWriter, FrameError, InputFrame,
    OutputFrame, RenderView, WasmModel,
};
pub mod view;
pub use model::{name_label, Output, Phase, UiModel};
pub use validate::{validate_catalog, validate_report};

#[cfg(feature = "host")]
mod assets;
#[cfg(feature = "host")]
pub mod boot;
#[cfg(feature = "host")]
mod http;
#[cfg(feature = "host")]
mod relays;
#[cfg(feature = "host")]
mod service;
#[cfg(feature = "host")]
mod session;

#[cfg(feature = "host")]
pub use boot::{
    load_config, register_host, HostConfig, HostError, HostLimits, NodeConfig, SessionAuth,
};
#[cfg(feature = "host")]
pub use http::ServeOutcome;
#[cfg(feature = "host")]
pub use relays::{ChatConfig, McpPresenceConfig, UsageConfig, WorkConfig, WorkMode};
#[cfg(feature = "host")]
pub use service::{project_report, Host, HostFactory, InspectionPort};

#[cfg(feature = "studio-mount")]
pub use relays::StudioConfig;
