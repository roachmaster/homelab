use forge_template::{Field, Schema, Value};

pub(super) fn diagram_schema() -> Schema {
    let row = object([
        ("y", Schema::Int),
        ("label", Schema::Text),
        ("detail", Schema::Text),
        ("name", Schema::Text),
        ("tone", Schema::Text),
    ]);
    let namespace = object([
        ("x", Schema::Int),
        ("y", Schema::Int),
        ("height", Schema::Int),
        ("name", Schema::Text),
        ("pod_counts", Schema::Text),
        ("rows", Schema::List(Box::new(row))),
    ]);
    object([
        ("height", Schema::Int),
        ("footer_y", Schema::Int),
        ("captured", Schema::Text),
        ("summary", Schema::Text),
        ("namespaces", Schema::List(Box::new(namespace))),
    ])
}

pub(super) fn object<const N: usize>(fields: [(&str, Schema); N]) -> Schema {
    Schema::Object {
        fields: fields
            .into_iter()
            .map(|(name, schema)| {
                (
                    name.into(),
                    Field {
                        schema,
                        required: true,
                    },
                )
            })
            .collect(),
        allow_unknown: false,
    }
}

pub(super) fn values<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    )
}
