//! Standard `boot` module for `forge-ci-common`.
//!
//! Unifies `client.rs` and `http.rs` registration, exposes typed `IoClient`
//! boundaries for loopback event dispatch (`emitter.rs`) and configuration
//! filesystem reads (`config.rs` / `emit_tool.rs` / `provisioning.rs`), owns
//! the `forge.jenkins.store` binding constant, and provides in-memory test
//! doubles under `boot::memory`.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

#[cfg(feature = "http")]
pub use registration::{build_http_client, register_http_client};

#[cfg(feature = "provisioning")]
pub use registration::register_provisioning_with_facade;

pub use registration::{
    register, register_client, register_with, BootError, ClientRecipe, ComponentFactories, Config,
    DispatchIoRequest, DispatchIoResponse, EmitterFactory, Factories, InjectedFactory,
    InjectedTransportFactory, JenkinsFsRequest, JenkinsFsResponse, ProvisioningFsFactory,
    SystemJenkinsFs, TcpDispatchIoClient, CLIENT_BINDING, EMITTER_BINDING, GROUP_ID, HTTP_BINDING,
    PROVISIONING_BINDING, STORE_BINDING,
};
