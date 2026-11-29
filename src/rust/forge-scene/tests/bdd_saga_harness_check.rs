//! Compile check for the shared saga harness: the factory
//! must satisfy WorkflowTxFactory so the WorkflowStoreFactory
//! can consume it. Behavior bindings live in bdd_saga_*.rs.

#[path = "saga_harness.rs"]
mod saga_harness;

use forge_work::workflow_tx::WorkflowTxFactory;
use saga_harness::{shared_db, SagaTxFactory};

#[test]
fn saga_factory_satisfies_the_tx_factory_port() {
    let factory = SagaTxFactory { db: shared_db() };
    let value = factory
        .run(true, &mut |_tx| Ok(serde_json::json!({"ok": true})))
        .expect("run over the in-memory store");
    assert_eq!(value["ok"], serde_json::json!(true));
}

#[test]
fn saga_external_factory_satisfies_the_tx_factory_port() {
    use forge_work::external_tx::ExternalTxFactory;
    use saga_harness::ExternalSagaTxFactory;
    let factory = ExternalSagaTxFactory { db: shared_db() };
    let value = factory
        .run(true, &mut |_tx| Ok(serde_json::json!({"ok": true})))
        .expect("run over the in-memory store");
    assert_eq!(value["ok"], serde_json::json!(true));
}
