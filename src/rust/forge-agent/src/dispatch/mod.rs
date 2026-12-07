//! Application-owned sum and policy. Transport supplies verified context; no
//! arbitrary subject constructor is exposed by this application.

mod command;
mod service;

pub(crate) use command::{AgentCommand, AgentReply, AgentRequest, Kind};
pub(crate) use service::{Codec, Service};

#[cfg(test)]
mod tests;
