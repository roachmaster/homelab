//! Core template value, schema, limit, error, and structural validation contracts.

mod error;
mod limits;
mod schema;
mod validation;
mod value;

pub use error::TemplateError;
pub use limits::Limits;
pub use schema::{Field, Schema};
pub(crate) use validation::{validate, validate_schema, validate_value};
pub use value::Value;
