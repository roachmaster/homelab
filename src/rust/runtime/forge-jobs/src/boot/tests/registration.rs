//! Register zero-I/O conformance tests for `forge-jobs::boot`.

use super::super::*;
use forge_core::bootstrap::Registry;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("", 10);
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new("/nonexistent/forge-jobs-boot-test", 16);
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    assert!(matches!(
        factories.store.create(),
        Err(BootError::Construction(_))
    ));
}
