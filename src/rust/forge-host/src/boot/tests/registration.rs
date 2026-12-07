//! Register zero-I/O conformance tests for `forge-host::boot`.

use super::super::*;
use crate::boot::memory::sample_config;
use std::path::PathBuf;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let mut bad = sample_config("leonardo");
    bad.owner = "   ".into();
    assert!(matches!(register(&bad), Err(BootError::Configuration(_))));

    let mut cfg = sample_config("leonardo");
    cfg.worker.workspace_root = PathBuf::from("/nonexistent/forge-host-workspace");
    assert!(register(&cfg).is_ok());
    assert!(matches!(
        assemble_gpu_worker(cfg),
        Err(BootError::Construction(_))
    ));
}
