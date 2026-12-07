use std::collections::BTreeMap;

/// Explicit structural schema. There is no inference, coercion or JSON-Schema API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Schema {
    Null,
    Bool,
    Int,
    Float,
    Text,
    List(Box<Schema>),
    Object {
        fields: BTreeMap<String, Field>,
        allow_unknown: bool,
    },
}

/// Optional means absent is permitted; it does not make a value nullable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub schema: Schema,
    pub required: bool,
}
