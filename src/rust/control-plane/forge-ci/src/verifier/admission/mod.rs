//! Closed request admission and fixed launcher selection. No host destination,
//! command, UID or environment can be supplied in a Jenkins build parameter.
//!
//! [`admit`] owns launcher identity, the fixed pipeline configuration, and
//! validation of a candidate action request. Candidate data never selects a
//! command, account, configuration pathname, or installed helper.

mod admit;

pub(crate) use admit::{canonical_uuid, hex};
pub use admit::{ActionRequest, Config, Launcher};
