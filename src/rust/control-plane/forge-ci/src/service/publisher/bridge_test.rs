use super::*;
use crate::service::config::ServiceConfig;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::MemoryFsClient;
use forge_clients::process::MemoryProcessSession;
use forge_core::bootstrap::Registry;
use forge_core::bridge::DispatchError;
use forge_core::ingress::Envelope;
use forge_core::provider::Factory;

fn test_engine() -> Arc<SupervisorEngine> {
    let mem_fs = MemoryFsClient::new();
    let mem_proc = MemoryProcessSession::new();
    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Memory(mem_fs))
        .with_process_session(CoreMode::Memory(mem_proc));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), facade_factory) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let cfg = ServiceConfig::default_for_state_dir(
        "/var/lib/forge-ci-service",
        "token-secret-0123456789",
    );
    SupervisorEngine::start(cfg, facade).unwrap()
}

#[test]
fn rejects_denied_admission_unknown_route_and_payload_variant_mismatch_with_zero_effects() {
    let engine = test_engine();
    let bridge = build_bridge(Arc::clone(&engine)).unwrap();

    // Denied admission reaches zero handlers.
    let submit_header = Header::new(
        RouteKey::new(ROUTE_SUBMIT, CONTRACT_VERSION).unwrap(),
        "req-1",
    )
    .unwrap();
    let denied = bridge.dispatch(
        Envelope::new(
            submit_header.clone(),
            CiServicePayload::Submit(SubmitArgs {
                action_id: "00000000-0000-4000-8000-000000000001".into(),
                branch_scope: "main".into(),
                verification_profile: NATIVE_PROFILE.into(),
                gate_manifest_sha256: None,
            }),
        ),
        &VerifiedCallerContext::unauthenticated(),
    );
    assert!(matches!(denied, Err(DispatchError::Admission(_))));
    assert_eq!(engine.stats().next_run_number, 1);

    // Header says submit, payload is history -> PayloadMismatch with zero handler effects.
    let mismatch = bridge.dispatch(
        Envelope::new(
            submit_header,
            CiServicePayload::History(HistoryQueryArgs::default()),
        ),
        &VerifiedCallerContext::authenticated(),
    );
    assert!(matches!(mismatch, Err(DispatchError::PayloadMismatch(_))));
    assert_eq!(engine.stats().next_run_number, 1);

    // Unknown route rejected.
    let unknown_header =
        Header::new(RouteKey::new("ci.verifier.unknown", 1).unwrap(), "req-2").unwrap();
    let unknown = bridge.dispatch(
        Envelope::new(
            unknown_header,
            CiServicePayload::History(HistoryQueryArgs::default()),
        ),
        &VerifiedCallerContext::authenticated(),
    );
    assert!(matches!(unknown, Err(DispatchError::UnknownRoute(_))));
    engine.stop();
}
