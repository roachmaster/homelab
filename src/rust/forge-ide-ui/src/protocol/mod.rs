//! Portable browser conversation. Serialization belongs to the WASM/host codecs.
//! IDs address a bounded view, never a native path or executable name.

mod contracts;
mod legacy;
mod usage;
mod work;

#[cfg(test)]
mod tests;

pub use contracts::*;
pub use legacy::*;
pub use usage::*;
pub use work::*;
