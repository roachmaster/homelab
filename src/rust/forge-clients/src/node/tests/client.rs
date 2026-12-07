use crate::node::{register, NodeConfig};
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use std::time::Instant;

#[test]
fn uptime_origin_is_created_after_freeze_and_fresh_on_each_creation() {
    let group = register(NodeConfig::Local {
        id: "node-a".into(),
    })
    .unwrap();
    let ((), factories) = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let before_first = Instant::now();
    let first = factories.client.create().unwrap();
    let before_second = Instant::now();
    let second = factories.client.create().unwrap();
    assert!(first.started >= before_first);
    assert!(second.started >= before_second);
    assert!(second.started >= first.started);
    assert_eq!(first.id, second.id);
}
