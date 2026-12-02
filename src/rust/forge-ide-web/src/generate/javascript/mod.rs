//! Audited reusable browser-control and transport emitters. These primitives
//! never know IDE node names, report algorithms or application state transitions.
//! Typed application declarations configure controls and HTTP field projection.

mod main_dom;
mod main_runtime;
mod worker;

pub(crate) use worker::WORKER;

pub(crate) fn main_js() -> String {
    let mut out = String::with_capacity(main_dom::PART.len() + main_runtime::PART.len());
    out.push_str(main_dom::PART);
    out.push_str(main_runtime::PART);
    out
}
