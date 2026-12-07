//! One connection per transaction, blocked on a current-thread runtime.

use tokio_postgres::{Client, IsolationLevel, Transaction};

use super::error::{StoreError, StoreResult};

pub(super) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
        .block_on(future)
}

pub(super) async fn begin_tx(client: &mut Client, read_only: bool) -> StoreResult<Transaction<'_>> {
    let builder = client.build_transaction();
    let builder = if read_only {
        builder
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
    } else {
        builder
    };
    builder
        .start()
        .await
        .map_err(|error| StoreError::Db(error.to_string()))
}

pub(super) async fn finish_tx<T>(tx: Transaction<'_>, result: StoreResult<T>) -> StoreResult<T> {
    match result {
        Ok(value) => {
            tx.commit()
                .await
                .map_err(|error| StoreError::Db(error.to_string()))?;
            Ok(value)
        }
        Err(error) => {
            let _ = tx.rollback().await;
            Err(error)
        }
    }
}
