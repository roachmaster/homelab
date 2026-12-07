//! Audited reusable browser-control and transport emitters. These primitives
//! never know IDE node names, report algorithms or application state transitions.
//! Typed application declarations configure controls and HTTP field projection.

mod main_dom;
mod main_runtime;
mod main_script;
mod worker;

pub(crate) use main_script::main_js;
pub(crate) use worker::WORKER;
