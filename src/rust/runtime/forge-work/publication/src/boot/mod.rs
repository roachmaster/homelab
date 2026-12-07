//! Standard `boot` module for `forge_work::publication`.
//!
//! Serves as the workspace template for Forge capability bootstrap:
//! - Fixed `GROUP_ID` and `*_BINDING` constants
//! - Pure `Config` with side-effect-free `Config::validate()`
//! - Typed `BootError` preserving configuration, registration, and construction failures
//! - 2-stage `Recipe::bind(...)` -> `Factory<T>` wiring for upstream `IoClient` and store ports
//! - Cohesive `Factories` and `GenericFactories` bundles where every factory implements `Factory<T>`
//! - Effect-free `register(config)` and `register_with(...)` returning `PreparedGroup`
//! - In-memory doubles under `boot::memory` (`#[cfg(any(test, feature = "test-doubles"))]`)

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    facade_command_executor, fs, register, register_native_pass_proof,
    register_native_pass_proof_with, register_with, register_with_facade, AstPortFactory,
    BootError, Config, DeliveryFactory, DeliveryHandle, DeliveryRecipe, Factories, FsFactory,
    GenericFactories, InjectedClientFactory, IoClientCommandExecutor, MergeFactory, MergeHandle,
    MergeRecipe, NativePostfixPassFactory, ObserverExecFactory, ObserverExecRecipe,
    PublicationFsError, PublicationFsRequest, PublicationFsResponse, SystemPublicationFs,
    AST_PORT_BINDING, DELIVERY_BINDING, FS_BINDING, GROUP_ID, JENKINS_CLIENT_BINDING,
    MERGE_BINDING, NATIVE_PASS_PROOF_BINDING, NATIVE_PASS_PROOF_GROUP_ID, OBSERVER_EXEC_BINDING,
    STORE_BINDING,
};
