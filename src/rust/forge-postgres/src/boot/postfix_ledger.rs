//! Composes the evidence ledger with the native held-read client.

use crate::config::PgConfig;
use crate::dao::PostfixLedgerDao;
use crate::io_client::NativeHeldRead;
use crate::manager::PgPostfixLedger;

pub(crate) fn compose_postfix_ledger(config: PgConfig) -> PgPostfixLedger {
    let reader = Box::new(NativeHeldRead::new(config));
    PgPostfixLedger::with_dao(PostfixLedgerDao::new(reader))
}
