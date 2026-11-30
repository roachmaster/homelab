//! Bounded `python3` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `python` client is enabled in `FacadeConfig`.
pub const PYTHON_BINDING: &str = "forge.clients.python";
/// Registry group identifier for standalone `python::register`.
pub const PYTHON_GROUP_ID: &str = "forge.clients.python";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_python, MemoryPythonClient};
pub use modules::boot::{register, register_with, spy_python, PythonFactory, PythonSpyClient};
pub use modules::client::{
    PythonClient, PythonModuleOptions, PythonPolicy, PythonScriptOptions, DEFAULT_PYTHON_PROGRAM,
};
pub use modules::ops::{BoxedPythonClient, PythonOps};
