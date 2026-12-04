use super::*;

fn headers(destination: &str) -> Vec<(String, String)> {
    [
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", destination),
        ("Forge-Request-Id", "test"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

fn principal(subject: &str) -> Principal {
    Principal {
        token_id: "fixture".into(),
        name: "test".into(),
        subject: Some(subject.into()),
        scopes: ["read".into()].into(),
    }
}

#[test]
fn exact_grants_and_header_variant_mismatch_precede_database_access() {
    let subject = "static:aaaaaaaaaaaa";
    // The socket does not exist. Rejections must precede an attempted connection.
    let config = Config::load(&json!({
        "dsn": "host=/not-a-postgres-directory user=admin dbname=fixture",
        "grants": [{
            "subject": subject,
            "target": {"schema": "app", "table": "messages"},
            "destinations": ["postgres.row.delete", "postgres.column.add"]
        }]
    }))
    .unwrap();
    let body = br#"{"payload":{"target":{"schema":"app","table":"messages"},"key":{"id":1}}}"#;
    let delete = headers("postgres.row.delete");
    let no_grant = principal("static:bbbbbbbbbbbb");
    let admin = config.assemble_admin().unwrap();
    let tasks = || Tasks {
        admin: Some(&admin),
        rows: None,
    };
    assert_eq!(
        dispatch(tasks(), &no_grant, "POST", None, &delete, body).status,
        403
    );
    let allowed = principal(subject);
    let wrong_table = br#"{"payload":{"target":{"schema":"app","table":"other"},"key":{"id":1}}}"#;
    assert_eq!(
        dispatch(tasks(), &allowed, "POST", None, &delete, wrong_table).status,
        403
    );
    let mut wrong = envelope("POST", None, &delete, body).unwrap();
    wrong.header = Header::new(Kind::AddColumn.route(), "mismatched").unwrap();
    let ctx = Context {
        tasks: tasks(),
        principal: &allowed,
    };
    assert!(matches!(
        bridge().dispatch(wrong, &ctx),
        Err(DispatchError::PayloadMismatch(_))
    ));
}

#[test]
fn reject_positional_columns_duplicate_keys_and_unknown_metadata() {
    let create = headers("postgres.table.create");
    assert!(envelope("POST", None, &create, br#"{"payload":{"target":{"schema":"app","table":"messages"},"columns":[["id","integer",false,false]]}}"#).is_err());
    let mut delete = headers("postgres.row.delete");
    let duplicate =
        br#"{"payload":{"target":{"schema":"app","table":"messages"},"key":{"id":1,"id":2}}}"#;
    assert!(envelope("POST", None, &delete, duplicate).is_err());
    delete.push(("Forge-Subject".into(), "static:aaaaaaaaaaaa".into()));
    let valid = br#"{"payload":{"target":{"schema":"app","table":"messages"},"key":{"id":1}}}"#;
    assert!(envelope("POST", None, &delete, valid).is_err());
}
