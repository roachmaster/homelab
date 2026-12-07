//! Deliberately narrow HTTP/1.1 adapter. No chunking, upgrades, keepalive or CORS.

mod adapter;
mod pool;

#[cfg(test)]
mod tests;

pub use adapter::ServeOutcome;
pub(crate) use adapter::serve_next;
pub(crate) use pool::serve;
