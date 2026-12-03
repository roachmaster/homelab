//! Transaction-bound state shared by the workflow DAO operations.

use crate::tx::Tx;

pub(super) struct WorkflowTxImpl<'x, 't, 'c, 'o> {
    pub(super) tx: &'x mut Tx<'t, 'c>,
    pub(super) owner: &'o str,
    pub(super) allowed_projects: &'o [String],
    pub(super) transition_store: Option<&'o crate::work_store::PgWorkStore>,
    pub(super) scope: u64,
}
