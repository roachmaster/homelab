//! Selectable backend transport implementations.

mod postgres;

#[cfg(test)]
mod tests;

pub(crate) use postgres::NativeQueryClient;
