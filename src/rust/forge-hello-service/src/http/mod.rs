//! Bounded synchronous HTTP/1.1 server exposing `/hello`, `/healthz`, and `/readyz`.

mod connection;
mod server;

pub use server::HelloServer;
