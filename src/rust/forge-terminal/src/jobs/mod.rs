//! Finite adapter codecs and presentation, not a job engine or scheduler.

mod codec;
mod identity;

#[cfg(test)]
mod tests;

pub(crate) use codec::{decode, format_output, is_job};
pub(crate) use identity::fresh_base;
