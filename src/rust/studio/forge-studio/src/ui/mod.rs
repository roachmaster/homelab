//! Declarative Forge Studio browser UI built on `forge-ui` and `forge-ui-web`.
//!
//! - [`contract`]: typed Studio projects, builds, actions, effects, checkpoints,
//!   and the `ViewModel<Action, Effect, Checkpoint>` output contract.
//! - [`model`]: pure, runtime-free [`StudioModel`] implementing
//!   [`forge_ui::RenderView`] and [`forge_ui::WasmModel`].
//! - [`worker`]: safe [`StudioWorkerCell`] adapter over `forge_ui_web::WasmWorkerCell`.
//! - [`page`] (`build-assets` feature): declarative `forge-ui-web` component tree,
//!   YAML theme tokens, typed transport/timer bindings, and asset bundle registrar.

pub mod contract;
pub mod model;
pub mod worker;

#[cfg(feature = "build-assets")]
pub mod page;

#[cfg(test)]
mod tests;

pub use contract::{
    ProjectKey, StudioAction, StudioArtifact, StudioBuild, StudioBuildEvent, StudioCheckpoint,
    StudioEffect, StudioEvent, StudioInputAction, StudioPresentation, StudioProject, SubmitIntent,
    SubmitTarget, ViewModel,
};
pub use model::StudioModel;
pub use worker::{worker_cell, StudioWorkerCell};

#[cfg(feature = "build-assets")]
pub use page::{
    build_studio_bundle, register_studio_assets, render_studio_assets, studio_document,
    studio_mount, studio_transport, STUDIO_ASSET_PREFIX, STUDIO_CHECKPOINT_KEY, STUDIO_THEME,
};
