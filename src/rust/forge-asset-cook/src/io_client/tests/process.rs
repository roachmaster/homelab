use crate::io_client::ports::RasterProcRequest;
use crate::io_client::strategies::process::execute_with;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{EnvPolicy, TimeoutPolicy};
use std::collections::BTreeMap;

#[test]
fn translates_raster_process_request_over_memory_client() {
    let double = MemoryProcessClient::allowing_unbounded();
    double.push_exit(0, b"png-ok", b"");

    let req = RasterProcRequest {
        program: "rsvg-convert".into(),
        args: vec!["-w".into(), "64".into()],
        env_overrides: BTreeMap::new(),
    };
    let resp = execute_with(&double, req).unwrap();
    assert_eq!(resp.exit_code, 0);
    assert_eq!(resp.stdout, "png-ok");

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].argv, vec!["rsvg-convert", "-w", "64"]);
    assert_eq!(recorded[0].env, EnvPolicy::Inherit);
    assert_eq!(recorded[0].timeout, TimeoutPolicy::Unbounded);
}
