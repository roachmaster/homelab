//! Application-owned sum and policy. Transport supplies verified context; no
//! arbitrary subject constructor is exposed by this application.

mod service;

pub(crate) use service::{AgentCommand, AgentReply, AgentRequest, Codec, Kind, Service};

#[cfg(test)]
mod tests;
