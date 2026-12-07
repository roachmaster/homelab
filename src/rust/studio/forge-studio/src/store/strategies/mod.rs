//! Selectable store transport implementations.

mod postgres;

pub(crate) use postgres::session_factory;
