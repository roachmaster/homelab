//! Bounded PostgreSQL CLI (`psql`, `initdb`, `pg_ctl`) client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `pg` client is enabled in `FacadeConfig`.
pub const PG_BINDING: &str = "forge.clients.pg";
/// Registry group identifier for standalone `pg::register`.
pub const PG_GROUP_ID: &str = "forge.clients.pg";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_pg, MemoryPgClient};
pub use modules::boot::{register, register_with, spy_pg, PgFactory, PgSpyClient};
pub use modules::client::{
    InitDbOptions, PgClient, PgConnection, PgCtlStartOptions, PgCtlStatusOptions, PgCtlStopMode,
    PgCtlStopOptions, PgPolicy, PsqlInput, PsqlOptions, DEFAULT_INITDB_PROGRAM,
    DEFAULT_PG_CTL_PROGRAM, DEFAULT_PSQL_PROGRAM,
};
pub use modules::ops::{BoxedPgClient, PgOps};
