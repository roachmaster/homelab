mod client;
mod protocol;
mod server;

pub use client::HttpsClient;
pub(crate) use protocol::check_completed_deadline;
pub use server::HttpsServer;

#[cfg(test)]
#[path = "transport_test.rs"]
mod tests;
