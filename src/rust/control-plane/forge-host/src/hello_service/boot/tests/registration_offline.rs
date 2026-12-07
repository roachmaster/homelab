//! Listener registration stays deferred until factory creation.

use crate::hello_service::boot;
use crate::hello_service::HelloConfig;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use std::net::TcpListener;

#[test]
fn boot_defers_the_listener_until_creation() {
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let cfg = HelloConfig {
        bind_addr: occupied.local_addr().unwrap(),
        ..HelloConfig::default()
    };
    let frozen = Registry::new()
        .register(boot::register(cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factory) = frozen.into_factories();
    assert!(matches!(factory.create(), Err(error) if error.starts_with("bind ")));
    let addr = occupied.local_addr().unwrap();
    drop(occupied);
    let server = factory.create().unwrap();
    assert_eq!(server.addr(), addr);
}
