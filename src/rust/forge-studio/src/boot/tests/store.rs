//! Verifies the store selected by the Studio API and worker boot path.

use crate::boot::{assemble_store, BootError, StudioStoreRequest};
use crate::store::StoreError;
use forge_core::io_client::IoClient;

#[test]
fn studio_boot_constructs_the_store_before_opening_any_session() {
    assert!(matches!(
        assemble_store("   ".into()),
        Err(BootError::Configuration(_))
    ));
    let store = assemble_store("invalid database syntax".into()).unwrap();
    assert!(matches!(
        store.execute(StudioStoreRequest::Claim),
        Err(StoreError::Db(_))
    ));
}
