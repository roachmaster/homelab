//! Tests for native filesystem client strategies.

#[cfg(all(unix, feature = "managed-writes"))]
mod managed_write;
