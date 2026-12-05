//! Named inputs and observable state of the in-memory release observation port.
use super::FakeStore;
use serde_json::Value;

impl FakeStore {
    pub(crate) fn seed_observed_head(&self, alias: &str, head: Value) {
        self.state
            .lock()
            .unwrap()
            .project_heads
            .insert(alias.to_owned(), head);
    }
    pub(crate) fn release_candidate(&self, verification: uuid::Uuid) -> Option<Value> {
        self.state
            .lock()
            .unwrap()
            .release_candidates
            .get(&verification)
            .cloned()
    }

    pub(crate) fn promoted_builds(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap()
            .promoted_builds
            .values()
            .cloned()
            .collect()
    }
}
