mod client;
mod protocol;
mod server;

pub use client::HttpsClient;
pub use server::HttpsServer;
pub(crate) use protocol::check_completed_deadline;

#[cfg(test)]
#[path = "transport_test.rs"]
mod tests;
