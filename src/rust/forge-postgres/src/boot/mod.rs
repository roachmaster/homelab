//! Standard `boot` module for `forge-postgres`.
//!
//! Unifies `registrar.rs` and `proxy/store.rs`, provides all upstream store
//! bindings owned by `forge-work`, `forge-work-worker`, `forge-work-publication`,
//! `forge-usage`, and `forge-jenkins`, exposes `Factory` impls for every store
//! adapter, wraps proof/candidate filesystem reads behind `ProofFsRequest`
//! `IoClient`, and exports in-memory doubles under `boot::memory`.

mod admin;
mod connection;
mod crud;
mod registration;
#[cfg(test)]
mod tests;
mod work_store;
mod workflow_transactions;

#[cfg(any(test, feature = "test-doubles"))]
pub use crate::io_client::{AdminQuery, CrudParameter, CrudQuery};
#[cfg(any(test, feature = "test-doubles"))]
pub use admin::register_admin_with;
pub use admin::{register_admin, AdminConfig, AdminFactory, AdminGrant};
#[cfg(any(test, feature = "test-doubles"))]
pub use crud::register_crud_with;
pub use crud::{register_crud, CrudConfig, CrudFactory, CrudGrant};

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_with, register_with_facade, BootError, Config, DeliveryStoreFactory,
    Factories, GenericFactories, GpuStoreFactory, InjectedFactory, JenkinsStoreFactory,
    ProofFsFactory, ProofFsRequest, ProofFsResponse, ProxyBootFactory, PublicationStoreFactory,
    ReviewStoreFactory, SessionFactory, SystemProofFs, UsageStoreFactory, WorkStoreFactory,
    FS_BINDING, GROUP_ID, JENKINS_STORE_BINDING, PROXY_BINDING, PUBLICATION_STORE_BINDING,
    RECONCILER_SESSION_BINDING, USAGE_STORE_BINDING, WORKER_SESSION_BINDING, WORKER_STORE_BINDING,
    WORK_EXTERNAL_BINDING, WORK_STORE_BINDING,
};

pub(crate) use workflow_transactions::{native_statements, native_transactions};

pub(crate) use work_store::pg_work_store;
