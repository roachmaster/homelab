//! Selectable backend transport implementations.

mod postgres;

pub(crate) use postgres::NativeQueryClient;
