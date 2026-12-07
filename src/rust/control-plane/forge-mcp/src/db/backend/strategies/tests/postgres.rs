//! A read must finish cleanup even when its statement failed.
use super::super::postgres::finish_read;
use crate::db::backend::ToolError;

#[test]
fn only_acknowledged_cleanup_can_release_rows_and_statement_errors_keep_precedence() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for (read, rollback, expected) in [
        (Ok(7), Ok(()), Ok(7)),
        (
            Ok(7),
            Err("connection closed during rollback"),
            Err("connection closed during rollback"),
        ),
        (Err("statement rejected"), Ok(()), Err("statement rejected")),
        (
            Err("statement rejected"),
            Err("connection closed during rollback"),
            Err("statement rejected"),
        ),
    ] {
        let mut acknowledgments = 0;
        let read = read.map_err(|message: &str| ToolError(message.into()));
        let result = runtime.block_on(finish_read(read, async {
            acknowledgments += 1;
            rollback.map_err(|message| ToolError(message.into()))
        }));
        assert_eq!(
            result.as_ref().map_err(|error| error.0.as_str()),
            expected.as_ref().map_err(|value| *value)
        );
        assert_eq!(acknowledgments, 1);
    }
}
