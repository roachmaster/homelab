//! Natural-language scenarios over a deterministic backend.
//!
//! Prose is written by hand in `.feature` files and parsed into a typed AST:
//!
//! | Keyword | AST node | Meaning |
//! | --- | --- | --- |
//! | `Given` | [`Capability`] | what the subject *can* have or needs |
//! | `When` | [`State`] | the state or binding it is in |
//! | `Then` | [`Behavior`] | what you can observe as a result |
//!
//! `And`/`But` continue the previous keyword. The AST's JSON shape is
//! `schemas/feature.schema.json`. A [`Steps`] registry binds each phrase to one
//! fixed function; outcomes come from the code under test, so a scenario can
//! observe behaviour but never invent it. An unbound phrase is an error.

mod ast;
mod execution;
mod grammar;
mod steps;
mod voice;
#[cfg(test)]
mod tests;

pub use ast::{Behavior, Capability, Feature, Scenario, State, Step, FEATURE_SCHEMA};
pub use execution::{verify, verify_scenarios};
pub use grammar::{parse, ParseError};
pub use steps::{ensure, Report, StepError, Steps};
pub use voice::{check_voice, VoiceError};
