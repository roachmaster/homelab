//! Native filesystem execution strategies.

#[cfg(all(unix, feature = "managed-writes"))]
pub mod managed_write;
mod native;
#[cfg(test)]
mod tests;

pub use native::NativeFiles;
