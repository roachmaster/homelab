//! Bind the selected verifier port and start the daemon's service runtime.

use forge_ci::service::boot::{BootError, CiServiceRecipe, RunningCiService};
use forge_ci::verifier::Stage1EvidenceRecorder;
use forge_ci_common::stage1_evidence::Stage1EvidenceAppend;
use forge_clients::boot::FacadeProvider;
use forge_core::provider::Factory;
use std::sync::Arc;

pub fn create(
    recipe: CiServiceRecipe,
    facade: FacadeProvider,
    append: Option<Arc<dyn Stage1EvidenceAppend>>,
) -> Result<RunningCiService, BootError> {
    let factory = recipe.bind(facade);
    match append {
        Some(append) => factory
            .with_stage1_evidence(Stage1EvidenceRecorder::new(append))
            .create(),
        None => factory.create(),
    }
}
