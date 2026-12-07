//! Host composition. The serving process and the one-shot local client are
//! separate modules; callers still use `host::serve`, `host::client`, and
//! `host::help`.

mod local;
mod server;

pub(crate) use local::{client, help};
pub(crate) use server::serve;
