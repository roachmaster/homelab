//! Bounded `cargo` and version-only `cargo::rustc` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `cargo` client is enabled in `FacadeConfig`.
pub const CARGO_BINDING: &str = "forge.clients.cargo";
/// Registry group identifier for standalone `cargo::register`.
pub const CARGO_GROUP_ID: &str = "forge.clients.cargo";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_cargo, MemoryCargoClient};
pub use modules::boot::{register, register_with, spy_cargo, CargoFactory, CargoSpyClient};
pub use modules::client::{
    CargoClient, CargoFeatures, CargoFmtMode, CargoFmtOptions, CargoMetadataOptions, CargoOptions,
    CargoPackageSelection, CargoPolicy, DEFAULT_CARGO_PROGRAM, DEFAULT_RUSTC_PROGRAM,
};
pub use modules::ops::{BoxedCargoClient, CargoOps};

pub mod rustc {
    //! Narrow `rustc` surface strictly limited to version queries (`--version`, `-Vv`).

    #[cfg(any(test, feature = "test-doubles"))]
    pub use super::modules::rustc::{memory_rustc, MemoryRustcVersionClient};
    pub use super::modules::rustc::{
        spy_rustc, BoxedRustcVersionClient, RustcSpyClient, RustcVersionClient, RustcVersionOps,
    };
}
