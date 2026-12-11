//! Standard `boot` module for `forge_work::worker`.
//!
//! Consolidates `process_exec.rs` and `registrar.rs` into the standard boot
//! surface: fixed `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` ports for process exec, workspace FS, GPU HTTP, and
//! Grok transport, 2-stage recipes, effect-free `register` / `register_with`,
//! and `boot::memory` in-memory doubles.

mod registration;
mod workspace_sync;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_with, BootError, Config, Factories, GenericFactories, GpuHttpRequest,
    GpuHttpResponse, GrokTransportRequest, GrokTransportResponse, InjectedFactory,
    ProcessExecFactory, RuntimeFactory, RuntimeRecipe, SystemWorkspaceFs, WorkerHandle,
    WorkerHandleFactory, WorkerRecipe, WorkerRuntime, WorkerStoreRequest, WorkerStoreResponse,
    WorkspaceFsFactory, WorkspaceFsRequest, WorkspaceFsResponse, GPU_HTTP_BINDING,
    GROK_TRANSPORT_BINDING, GROUP_ID, PROCESS_EXEC_BINDING, RUNTIME_BINDING, STORE_BINDING,
    USAGE_COLLECTOR_BINDING, WORKER_BINDING, WORKSPACE_FS_BINDING,
};

pub use workspace_sync::{
    register_workspace_proxy, register_workspace_proxy_with_publish,
    register_workspace_proxy_with_publish_and_verifier, register_workspace_publish_handoff,
    WorkspaceProxyFactory, WorkspaceProxyRecipe, WorkspacePublishHandoffFactory,
    WorkspacePublishHandoffRecipe, WORKSPACE_STORE_BINDING,
};
