//! Port for a read whose transaction must survive the call.

use tokio_postgres::types::ToSql;

pub(crate) struct HeldQuery<'a> {
    pub sql: &'static str,
    pub parameters: &'a [&'a (dyn ToSql + Sync)],
}

pub(crate) struct HeldObservation {
    pub value: String,
    pub guard: Box<dyn Send>,
}

pub(crate) trait HeldReadClient: Send + Sync {
    fn acquire(&self, query: HeldQuery<'_>) -> Result<Option<HeldObservation>, String>;
}
