use super::*;
use crate::boot::memory::MemoryRepoFs;

#[test]
fn reports_native_dials_and_ignores_typed_forge_calls_and_sql_text() {
    let fs = MemoryRepoFs::new();
    let root = Path::new("/workspace/src/rust");
    fs.seed(
        root.join("forge-example/src/dao.rs"),
        r#"use tokio_postgres::{NoTls as Plain, connect as dial};
use tokio_postgres as pg;
fn f(config: pg::Config, client: ForgeClient) {
    config
        .connect(Plain);
    dial("dsn", pg::NoTls);
    pg::connect("dsn", Plain);
    client.execute(PreparedQuery::Health);
    let _ = "tokio_postgres::connect(string, NoTls)";
    PgSession::connect(configuration());
    client.connect(OtherProtocol);
}
"#
        .as_bytes()
        .to_vec(),
    );
    let sites = audit_postgres_connections(&fs, root).unwrap();
    assert_eq!(
        sites,
        [5, 6, 7].map(|line| PostgresConnectionSite {
            file: "forge-example/src/dao.rs".into(),
            line,
        })
    );
}

#[test]
fn an_empty_scan_fails() {
    let error = audit_postgres_connections(&MemoryRepoFs::new(), Path::new("/empty")).unwrap_err();
    assert!(error.to_string().contains("vacuous PostgreSQL audit"));
}
