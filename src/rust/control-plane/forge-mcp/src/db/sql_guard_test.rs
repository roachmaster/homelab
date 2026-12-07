use super::*;

#[test]
fn accepts_read_only() {
    assert_eq!(check_read_only(Some(" SELECT 1 ")).unwrap(), "SELECT 1");
    assert!(check_read_only(Some("WITH x AS (SELECT 1) SELECT * FROM x")).is_ok());
    assert!(check_read_only(Some("EXPLAIN SELECT 1")).is_ok());
    assert!(check_read_only(Some("SHOW server_version")).is_ok());
    assert!(check_read_only(Some("VALUES (1)")).is_ok());
    assert!(check_read_only(Some("TABLE t")).is_ok());
    assert!(check_read_only(Some("SELECT 'a;insert'")).is_ok());
    assert!(check_read_only(Some("SELECT $$x;y$$")).is_ok());
    assert!(check_read_only(Some("SELECT E'it\\'s'")).is_ok());
    assert!(check_read_only(Some("SELECT 1;")).is_ok());
}

#[test]
fn rejects_writes_and_misuse() {
    assert_eq!(check_read_only(None).unwrap_err().0, "query is empty");
    assert_eq!(check_read_only(Some("  ")).unwrap_err().0, "query is empty");
    assert!(check_read_only(Some("SELECT 1; SELECT 2"))
        .unwrap_err()
        .0
        .contains("only one statement"));
    assert!(check_read_only(Some("DELETE FROM t"))
        .unwrap_err()
        .0
        .contains("only SELECT"));
    assert!(
        check_read_only(Some("WITH x AS (DELETE FROM t RETURNING *) SELECT 1"))
            .unwrap_err()
            .0
            .contains("DELETE")
    );
    assert!(check_read_only(Some("SELECT * INTO t FROM u"))
        .unwrap_err()
        .0
        .contains("INTO"));
    assert!(check_read_only(Some("EXPLAIN ANALYZE SELECT 1"))
        .unwrap_err()
        .0
        .contains("ANALYZE"));
    // "update" is itself a denied word, so FOR UPDATE reports
    // the keyword error before the locking check (Python's
    // order, verified against sql_guard.py).
    assert!(check_read_only(Some("SELECT * FROM t FOR UPDATE"))
        .unwrap_err()
        .0
        .contains("disallowed keyword: UPDATE"));
    assert!(check_read_only(Some("SELECT * FROM t FOR NO KEY UPDATE"))
        .unwrap_err()
        .0
        .contains("disallowed keyword: UPDATE"));
    assert!(check_read_only(Some("SELECT * FROM t FOR SHARE"))
        .unwrap_err()
        .0
        .contains("row-locking"));
    assert!(check_read_only(Some("SELECT * FROM t FOR KEY SHARE"))
        .unwrap_err()
        .0
        .contains("row-locking"));
    assert!(check_read_only(Some("SELECT pg_sleep(1)"))
        .unwrap_err()
        .0
        .contains("pg_sleep"));
    assert!(check_read_only(Some("SELECT 'unterminated"))
        .unwrap_err()
        .0
        .contains("unterminated"));
    assert!(check_read_only(Some("SELECT /* unterminated"))
        .unwrap_err()
        .0
        .contains("unterminated block"));
}
